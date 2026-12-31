//! Linux (KDE Plasma 6 / Wayland) platform module.
//!
//! Threads / services:
//! - **KWin bridge** (`bridge`): owns the `org.catcursor.App` session-bus name and loads
//!   `kwin/catcursor-bridge.js` into KWin at runtime; receives global cursor position
//!   (`cursorPosChanged`, event-driven) and output/work-area geometry.
//! - **Overlay** (`overlay`): one fullscreen `wlr-layer-shell` surface per monitor on the
//!   overlay layer, click-through (empty input region), composited into `wl_shm` buffers.
//! - **evdev** (`input`): global clicks/scroll/keys from `/dev/input` (needs `input` group).
//! - **PulseAudio/PipeWire** (`volume`): default-sink volume polling.
//! - **KGlobalAccel** (`hotkey`): global pause shortcut via D-Bus.
//! - **SNI tray** (`tray`): StatusNotifierItem with the full menu.
//!
//! All optional services degrade gracefully (log a warning and continue) except the KWin
//! bridge, without which Wayland offers no global cursor source.

pub mod bridge;
pub mod hotkey;
pub mod input;
pub mod overlay;
pub mod tray;
pub mod volume;

use std::time::{Duration, Instant};

use catcore::localization::AppStrings;
use catcore::types::CursorFollowMode;

use crate::actions::apply_tray_action;
use crate::app::{App, InputEvent, PerfStats};
use crate::platform::TrayAction;
use crate::settings_store;

use bridge::KWinBridge;
use overlay::WaylandOverlay;

const FRAME_DURATION: Duration = Duration::from_micros(16_667); // ~60 Hz
const CORNER_ENV_REFRESH_FRAMES: u32 = 30;
const SETTINGS_SAVE_INTERVAL: Duration = Duration::from_secs(2);

/// Main entry point (called from `main.rs`).
pub fn run() -> Result<(), String> {
    let settings = settings_store::load();
    let strings = AppStrings::new(settings.language);

    // 1. KWin bridge — required: Wayland has no other global cursor source.
    let script_path = bridge::default_script_path().ok_or_else(|| {
        "kwin/catcursor-bridge.js not found (looked next to the executable and in the \
         project kwin/ directory). See kwin/README.md."
            .to_string()
    })?;
    let bridge = KWinBridge::connect(&script_path).map_err(|e| {
        format!(
            "KWin bridge failed: {e}\n  \
             Global cursor position on Wayland requires KWin scripting \
             (org.kde.KWin /Scripting loadScript). See kwin/README.md."
        )
    })?;

    // 2. Overlay (one layer-shell surface per output; needs KWin >= 5.25 layer-shell).
    let mut overlay = WaylandOverlay::new(&bridge)?;

    // 3. Optional services — degrade gracefully.
    let mut input = match input::EvdevInput::spawn() {
        Ok(i) => Some(i),
        Err(e) => {
            eprintln!("catcursor: evdev input unavailable ({e}) — clicks/scroll/typing reactions disabled. Add yourself to the 'input' group and re-login to enable them.");
            None
        }
    };
    let mut volume = match volume::PulseVolume::spawn() {
        Ok(v) => Some(v),
        Err(e) => {
            eprintln!("catcursor: volume monitoring unavailable ({e}) — volume reactions disabled.");
            None
        }
    };
    let mut hotkey = match hotkey::GlobalHotkey::spawn() {
        Ok(h) => Some(h),
        Err(e) => {
            eprintln!("catcursor: global hotkey unavailable ({e}) — use the tray menu to pause.");
            None
        }
    };
    let mut tray = match tray::Tray::new(&strings) {
        Ok(t) => Some(t),
        Err(e) => {
            eprintln!("catcursor: tray icon unavailable ({e}) — quitting via signal only.");
            None
        }
    };

    // 4. App state from live geometry.
    let initial_pointer = overlay.cursor_pos_logical(&bridge);
    let work_area = overlay.work_area_logical(&bridge);
    let corner_env = overlay.corner_environment(&bridge);
    let mut app = App::new(settings, initial_pointer, work_area, corner_env);

    let mut quit = false;
    let mut frame_counter: u32 = 0;
    let mut last_frame = Instant::now();
    let mut next_frame = Instant::now();
    let perf_enabled = PerfStats::enabled();
    let mut perf = PerfStats::default();
    let mut last_saved_generation = app.settings.generation;
    let mut last_save_time = Instant::now();

    // 5. Frame loop.
    while !quit {
        let frame_start = Instant::now();
        next_frame += FRAME_DURATION;

        // --- Wayland pump (configures, hotplug, frame callbacks) ---
        overlay.process_events();
        if overlay.is_closed() {
            break;
        }

        // --- input events ---
        let mut events: Vec<InputEvent> = Vec::with_capacity(16);
        if let Some(i) = input.as_mut() {
            i.drain(&mut events);
        }
        if let Some(v) = volume.as_mut() {
            v.drain(&mut events);
        }
        if let Some(h) = hotkey.as_mut() {
            h.drain(&mut events);
        }
        let pointer = overlay.cursor_pos_logical(&bridge);
        if let Some(i) = input.as_ref() {
            if i.left_button_held() {
                // Wayland gives no drag events; synthesize from the shared button state.
                events.push(InputEvent::LeftDrag(pointer));
            }
        }
        for ev in events {
            app.handle_input(ev);
        }

        // --- tray actions ---
        let work_area_now = overlay.work_area_logical(&bridge);
        if let Some(t) = tray.as_mut() {
            let mut actions: Vec<TrayAction> = Vec::with_capacity(8);
            t.drain(&mut actions);
            for action in actions {
                if apply_tray_action(&mut app, action, work_area_now) {
                    quit = true;
                }
            }
        }

        // --- corner environment refresh ---
        frame_counter = frame_counter.wrapping_add(1);
        if frame_counter % CORNER_ENV_REFRESH_FRAMES == 0
            && app.settings.follow_mode == CursorFollowMode::CornerRest
        {
            app.state_machine
                .update_corner_environment(overlay.corner_environment(&bridge));
        }

        // --- simulation + render ---
        let now = Instant::now();
        let dt = now.duration_since(last_frame).as_secs_f64().clamp(0.0, 0.1);
        last_frame = now;

        let sim_start = Instant::now();
        let output = app.step_frame(dt, pointer, work_area_now, overlay.scale_factor());
        let sim_ns = sim_start.elapsed().as_nanos();

        let present_start = Instant::now();
        match &output.cat {
            Some(frame) => overlay.present_cat(frame),
            None => overlay.hide_cat(),
        }
        match &output.dot {
            Some(frame) => overlay.present_dot(frame),
            None => overlay.hide_dot(),
        }
        overlay.end_frame();
        let present_ns = present_start.elapsed().as_nanos();

        if perf_enabled {
            if let Some(msg) = perf.record(frame_start.elapsed().as_nanos(), sim_ns, present_ns) {
                eprintln!("{msg}");
            }
        }

        // --- settings persistence (throttled) ---
        if app.settings.generation != last_saved_generation
            && now.duration_since(last_save_time) >= SETTINGS_SAVE_INTERVAL
        {
            let _ = settings_store::save(&app.settings);
            last_saved_generation = app.settings.generation;
            last_save_time = now;
        }

        // --- pace to ~60 Hz ---
        let now = Instant::now();
        if next_frame > now {
            std::thread::sleep(next_frame - now);
        } else {
            next_frame = now;
        }
    }

    // 6. Shutdown.
    let _ = settings_store::save(&app.settings);
    drop(tray);
    drop(input);
    drop(volume);
    drop(hotkey);
    drop(overlay);
    // Drop the bridge last, from this plain thread (its Drop runs zbus::block_on + unloadScript).
    drop(bridge);
    Ok(())
}
