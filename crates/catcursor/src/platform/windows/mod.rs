//! Windows platform module. Leaf modules are implemented against the contracts documented
//! in each file; `run()` is the main-loop wiring (thread layout per
//! `docs/research-windows.md` "Recommended architecture"):
//!
//! ```text
//! main thread:  DPI awareness → overlay hwnds → hotkey → tray → 60 Hz frame loop
//!               (PeekMessage pump → drain input/tray → App::step_frame → present)
//! hook thread:  WH_MOUSE_LL + WH_KEYBOARD_LL → mpsc → drained on main thread
//! volume thread: COM Core Audio polling @4 Hz → mpsc → drained on main thread
//! ```

pub mod coords;
pub mod hotkey;
pub mod input;
pub mod overlay;
pub mod tray;
pub mod volume;

use std::time::{Duration, Instant};

use catcore::localization::AppStrings;
use windows::Win32::UI::WindowsAndMessaging::MSG;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, PeekMessageW, TranslateMessage, PM_REMOVE, WM_HOTKEY, WM_QUIT,
};

use crate::actions::apply_tray_action;
use crate::app::{App, InputEvent};
use crate::platform::TrayAction;
use crate::settings_store;

const FRAME_DURATION: Duration = Duration::from_micros(16_667); // ~60 Hz
const CORNER_ENV_REFRESH_FRAMES: u32 = 30;
const SETTINGS_SAVE_INTERVAL: Duration = Duration::from_secs(2);

/// Main entry point (called from `main.rs` on the main thread).
pub fn run() -> Result<(), String> {
    // 1. Process-wide setup — must happen before any HWND/DPI query.
    unsafe {
        // Tolerate already-set awareness (e.g. embedded contexts).
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // STA for tray-icon / shell interactions on the main thread.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    // 2. Settings + strings.
    let settings = settings_store::load();
    let strings = AppStrings::new(settings.language);

    // 3. Overlay windows (also forces creation of this thread's message queue, which
    //    RegisterHotKey and the PeekMessage pump rely on).
    let mut overlay = overlay::OverlayWindow::new()?;
    let _scale = overlay.scale_factor();   // queried live per frame below

    // 4. Global pause hotkey on this thread (WM_HOTKEY arrives in its queue).
    hotkey::register_pause_hotkey()?;

    // 5. Tray icon + menu (must be created on the message-loop thread).
    let mut tray = tray::Tray::new(&strings)?;
    tray.sync_checks(&settings);

    // 6. Background services.
    let mut hooks = input::InputHooks::spawn()?;
    let mut volume = volume::VolumePoller::spawn();

    // 7. App state.
    let initial_pointer = input::cursor_pos_logical();
    let work_area = coords::primary_work_area_logical();
    let corner_env = overlay.corner_environment();
    let mut app = App::new(settings, initial_pointer, work_area, corner_env);

    let mut last_saved_generation = app.settings.generation;
    let mut last_save_time = Instant::now();
    let mut quit = false;
    let mut frame_counter: u32 = 0;
    let mut last_frame = Instant::now();
    let mut next_frame = Instant::now();

    // 8. Frame loop.
    while !quit {
        next_frame += FRAME_DURATION;

        // --- OS message pump (non-blocking) ---
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    quit = true;
                } else if msg.message == WM_HOTKEY && msg.wParam.0 == hotkey::PAUSE_HOTKEY_ID as usize {
                    app.handle_input(InputEvent::TogglePauseHotkey);
                } else {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }

        // --- input events ---
        let mut events: Vec<InputEvent> = Vec::with_capacity(16);
        hooks.drain(&mut events);
        volume.drain(&mut events);
        for ev in events {
            app.handle_input(ev);
        }

        // --- tray actions ---
        let mut actions: Vec<TrayAction> = Vec::with_capacity(8);
        tray.drain(&mut actions);
        let work_area_now = coords::primary_work_area_logical();
        for action in actions {
            if apply_tray_action(&mut app, action, work_area_now) {
                quit = true;
            }
        }
        tray.sync_checks(&app.settings);

        // --- corner environment refresh (taskbar moves / auto-hide) ---
        frame_counter = frame_counter.wrapping_add(1);
        if frame_counter % CORNER_ENV_REFRESH_FRAMES == 0
            && app.settings.follow_mode == catcore::types::CursorFollowMode::CornerRest
        {
            app.state_machine
                .update_corner_environment(overlay.corner_environment());
        }

        // --- simulation + render ---
        let now = Instant::now();
        let dt = now.duration_since(last_frame).as_secs_f64().clamp(0.0, 0.1);
        last_frame = now;

        let pointer = input::cursor_pos_logical();
        let output = app.step_frame(dt, pointer, work_area_now, overlay.scale_factor());

        match &output.cat {
            Some(frame) => overlay.present_cat(frame),
            None => overlay.hide_cat(),
        }
        match &output.dot {
            Some(frame) => overlay.present_dot(frame),
            None => overlay.hide_dot(),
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
            next_frame = now; // fell behind; don't accumulate debt
        }
    }

    // 9. Shutdown.
    let _ = settings_store::save(&app.settings);
    hotkey::unregister_pause_hotkey();
    drop(tray);
    drop(hooks);
    drop(volume);
    drop(overlay);
    Ok(())
}
