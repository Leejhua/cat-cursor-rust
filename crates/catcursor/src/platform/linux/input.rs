//! Global input events (mouse buttons, scroll wheel, key presses) on Linux/KDE Wayland.
//!
//! Wayland deliberately does not let regular applications observe global input, and the
//! libei / RemoteDesktop portal is injection-only (see docs/research-linux-wayland.md §3).
//! The practical, passive answer is to read the kernel evdev device nodes directly:
//! evdev sits *below* the compositor, so reading `/dev/input/event*` delivers mouse buttons,
//! `REL_WHEEL`/`REL_HWHEEL` scroll and all key press/release events globally, regardless of
//! which window has focus.
//!
//! **Permission model.** Reading `/dev/input/event*` requires the user to be in the `input`
//! group (or an equivalent udev rule / `setfacl` grant) — the same approach input-remapper
//! uses. [`EvdevInput::spawn`] checks readability up front and returns a clear `Err` with a
//! setup hint when access is missing, so the app can degrade gracefully (the cat still
//! follows the cursor via the KWin bridge and can be paused via hotkey/tray; it just can't
//! see clicks/scroll/keys).
//!
//! **No grabbing.** Devices are opened read-only and never `grab()`ed, so normal desktop
//! input is unaffected. Absolute pointer position is *not* available from evdev (relative
//! only); it always comes from the KWin script bridge, never from here.
//!
//! **Threading.** One dedicated thread polls every mouse/keyboard device (set `O_NONBLOCK`)
//! and pushes mapped [`InputEvent`]s into a shared queue that [`EvdevInput::drain`] empties
//! each frame. Devices are opened on the *calling* thread inside [`EvdevInput::spawn`] so
//! that permission failures are reported synchronously as `Err`.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use evdev::{Device, EventSummary, InputEvent as EvdevEvent, KeyCode, RelativeAxisCode};

use crate::app::InputEvent;

/// Scroll magnitude emitted per wheel notch.
///
/// Integrator decision: **one notch = 3.0** (not 1.0). evdev reports `REL_WHEEL` in units of
/// detents (±1 per notch), so we scale by this constant. This matches the macOS
/// `scrollingDeltaY` design center and the Windows port's `raw_delta / 40.0` (120/40 = 3.0).
/// Rationale: `CatStateMachine::handle_scroll` computes the non-precise roll impulse as
/// `clamp(mag * 3.4, 6.8, 12.5)`, whose design center is mag ≈ 2–3.7; mag = 3.0 → impulse 10.2
/// (mid-range), whereas mag = 1.0 would clamp to the 6.8 minimum.
const SCROLL_PER_NOTCH: f64 = 3.0;

/// evdev key-event values (linux/input-event-codes.h).
const KEY_RELEASE: i32 = 0;
const KEY_PRESS: i32 = 1;
// const KEY_REPEAT: i32 = 2; // auto-repeat; intentionally ignored (see map_key)

/// First evdev code that is a *button* rather than a keyboard key (`BTN_MISC`/`BTN_0` = 0x100).
/// Mouse/joystick/gamepad buttons all live at or above this; real typing keys are below it.
const BTN_CODE_MIN: u16 = 0x100;

/// A running evdev input source. Drains via [`EvdevInput::drain`]; query the left-button state
/// via [`EvdevInput::left_button_held`].
pub struct EvdevInput {
    /// Mapped events produced by the reader thread, drained by the run loop each frame.
    queue: Arc<Mutex<Vec<InputEvent>>>,
    /// Shared "left mouse button is currently held" flag. The integrator's run loop reads this
    /// each frame and synthesizes `InputEvent::LeftDrag(cursor)` while it is set (evdev only
    /// reports relative motion, so drag positions come from the KWin cursor position).
    left_held: Arc<AtomicBool>,
    /// Set to ask the reader thread to exit (used in `Drop`).
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl EvdevInput {
    /// Scans `/dev/input/event*` for mouse + keyboard devices and spawns the reader thread.
    ///
    /// Returns `Err` with a setup hint when `/dev/input` is missing or not readable (e.g. the
    /// user is not in the `input` group) — the caller should treat this as "input monitoring
    /// unavailable" and degrade gracefully rather than abort.
    pub fn spawn() -> Result<EvdevInput, String> {
        // Open + classify devices on the calling thread so permission problems surface here.
        let devices = open_devices()?;

        let queue = Arc::new(Mutex::new(Vec::new()));
        let left_held = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));

        let thread = {
            let queue = Arc::clone(&queue);
            let left_held = Arc::clone(&left_held);
            let stop = Arc::clone(&stop);
            thread::Builder::new()
                .name("catcursor-evdev".into())
                .spawn(move || run_loop(devices, queue, left_held, stop))
                .map_err(|e| format!("failed to spawn evdev reader thread: {e}"))?
        };

        Ok(EvdevInput { queue, left_held, stop, thread: Some(thread) })
    }

    /// Drains pending input events into `out` (called once per frame by the run loop).
    pub fn drain(&mut self, out: &mut Vec<InputEvent>) {
        if let Ok(mut q) = self.queue.lock() {
            out.append(&mut q);
        }
    }

    /// True while the global left mouse button is held down.
    pub fn left_button_held(&self) -> bool {
        self.left_held.load(Ordering::Acquire)
    }
}

impl Drop for EvdevInput {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Opens every readable `/dev/input/event*` node and keeps the mouse/keyboard ones.
///
/// Done with `std::fs::read_dir` + `Device::open` (rather than `evdev::enumerate()`, which
/// silently skips unreadable nodes) so we can distinguish "no permission" from "no devices"
/// and produce an actionable error message.
fn open_devices() -> Result<Vec<Device>, String> {
    let dir = fs::read_dir("/dev/input").map_err(|e| {
        format!(
            "cannot read /dev/input: {e}. evdev input is unavailable; \
             the app will run without click/scroll/key reactions."
        )
    })?;

    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in dir.flatten() {
        if entry.file_name().to_string_lossy().starts_with("event") {
            paths.push(entry.path());
        }
    }
    if paths.is_empty() {
        return Err(
            "no /dev/input/event* devices found; evdev input is unavailable on this system"
                .to_string(),
        );
    }

    let mut devices: Vec<Device> = Vec::new();
    let mut permission_denied = 0usize;
    let mut other_errors = 0usize;
    for path in &paths {
        match Device::open(path) {
            Ok(dev) => {
                if is_mouse_or_keyboard(&dev) {
                    // Non-blocking so one thread can poll all devices without stalling.
                    let _ = dev.set_nonblocking(true);
                    devices.push(dev);
                }
            }
            Err(e) => {
                if e.kind() == io::ErrorKind::PermissionDenied {
                    permission_denied += 1;
                } else {
                    other_errors += 1;
                }
            }
        }
    }

    if devices.is_empty() {
        if permission_denied > 0 {
            return Err(format!(
                "permission denied reading {permission_denied} /dev/input/event* device(s). \
                 To enable global click/scroll/key reactions, add your user to the `input` group \
                 and log out/in: `sudo usermod -aG input $USER` (or grant read access with a udev \
                 rule / `setfacl -m u:$USER:r /dev/input/event*`). \
                 The app will run without click/scroll/key reactions until then."
            ));
        }
        return Err(format!(
            "no mouse/keyboard evdev devices could be opened under /dev/input \
             ({other_errors} device(s) failed for other reasons)"
        ));
    }
    Ok(devices)
}

/// Heuristic: is this evdev node a mouse or a keyboard we care about?
///
/// Mouse = exposes a mouse button or a relative axis (motion/wheel). Keyboard = exposes the
/// letter/enter/space keys (avoids matching power buttons, lid switches, TV remotes, etc.).
fn is_mouse_or_keyboard(dev: &Device) -> bool {
    let keys = dev.supported_keys();
    let is_mouse = keys.map_or(false, |k| {
        k.contains(KeyCode::BTN_LEFT) || k.contains(KeyCode::BTN_RIGHT) || k.contains(KeyCode::BTN_MIDDLE)
    }) || dev.supported_relative_axes().map_or(false, |a| {
        a.contains(RelativeAxisCode::REL_X)
            || a.contains(RelativeAxisCode::REL_Y)
            || a.contains(RelativeAxisCode::REL_WHEEL)
    });
    let is_keyboard = keys.map_or(false, |k| {
        k.contains(KeyCode::KEY_A)
            && k.contains(KeyCode::KEY_Z)
            && k.contains(KeyCode::KEY_ENTER)
            && k.contains(KeyCode::KEY_SPACE)
    });
    is_mouse || is_keyboard
}

/// Reader-thread main loop: poll every device, map events, publish them.
fn run_loop(
    mut devices: Vec<Device>,
    queue: Arc<Mutex<Vec<InputEvent>>>,
    left_held: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
) {
    let mut local: Vec<InputEvent> = Vec::new();
    while !stop.load(Ordering::Acquire) {
        let mut emitted = false;
        let mut dead: Vec<usize> = Vec::new();
        for (i, dev) in devices.iter_mut().enumerate() {
            match dev.fetch_events() {
                Ok(events) => {
                    for ev in events {
                        if map_event(ev, &mut local, &left_held) {
                            emitted = true;
                        }
                    }
                }
                // Non-blocking device with nothing pending — normal idle case.
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                // Device vanished (unplugged) or hit an unrecoverable error — drop it.
                Err(_) => dead.push(i),
            }
        }
        for &i in dead.iter().rev() {
            devices.swap_remove(i);
        }
        if !local.is_empty() {
            if let Ok(mut q) = queue.lock() {
                q.append(&mut local);
            }
        }
        // Sleep only when nothing actionable was emitted. Mouse *motion* (REL_X/REL_Y) is read
        // and discarded but not "emitted", so a moving mouse never causes a busy-spin.
        if !emitted {
            thread::sleep(Duration::from_millis(2));
        }
    }
}

/// Maps one raw evdev event to a platform [`InputEvent`], pushing it to `out`.
/// Returns `true` when an event was produced.
fn map_event(ev: EvdevEvent, out: &mut Vec<InputEvent>, left_held: &AtomicBool) -> bool {
    let mapped = match ev.destructure() {
        EventSummary::Key(_, code, value) => map_key(code, value, left_held),
        EventSummary::RelativeAxis(_, code, value) => map_axis(code, value),
        _ => None,
    };
    match mapped {
        Some(e) => {
            out.push(e);
            true
        }
        None => false,
    }
}

/// Maps an evdev key/button event. `value`: 1 = press, 0 = release, 2 = auto-repeat.
fn map_key(code: KeyCode, value: i32, left_held: &AtomicBool) -> Option<InputEvent> {
    match code {
        KeyCode::BTN_LEFT => {
            if value == KEY_PRESS {
                left_held.store(true, Ordering::Release);
                // None = "use current pointer"; the state machine resolves it from the latest
                // KWin-pushed cursor position.
                Some(InputEvent::LeftClick(None))
            } else if value == KEY_RELEASE {
                left_held.store(false, Ordering::Release);
                Some(InputEvent::LeftUp)
            } else {
                None // auto-repeat
            }
        }
        KeyCode::BTN_RIGHT => {
            if value == KEY_PRESS {
                Some(InputEvent::RightClick)
            } else {
                None
            }
        }
        KeyCode::BTN_MIDDLE => {
            if value == KEY_PRESS {
                Some(InputEvent::MiddleClick)
            } else {
                None
            }
        }
        KeyCode::KEY_ESC => {
            if value == KEY_PRESS {
                Some(InputEvent::EscapeKeyDown)
            } else {
                None
            }
        }
        _ => {
            // Typing detection: a real key *press* (not release/auto-repeat), excluding
            // modifier keys and the whole button range (>= BTN_MISC), which is handled above
            // or is not typing. Auto-repeat (value == 2) is ignored to avoid flooding the queue.
            if value == KEY_PRESS && !is_modifier(code) && code.0 < BTN_CODE_MIN {
                Some(InputEvent::TypingKeyDown)
            } else {
                None
            }
        }
    }
}

/// Maps an evdev relative-axis event. Only the scroll wheels are relevant; pointer motion
/// (REL_X/REL_Y) is intentionally ignored (absolute position comes from the KWin bridge).
fn map_axis(code: RelativeAxisCode, value: i32) -> Option<InputEvent> {
    // Note: REL_WHEEL/REL_HWHEEL report whole detents (±1 per notch). We deliberately do NOT
    // also handle REL_WHEEL_HI_RES/REL_HWHEEL_HI_RES: drivers emit both for the same physical
    // notch, so handling both would double-count. Sign convention: REL_WHEEL value > 0 = wheel
    // rotated up/away, which we map to positive delta_y (matching macOS scrollingDeltaY).
    match code {
        RelativeAxisCode::REL_WHEEL => Some(InputEvent::Scroll {
            delta_x: 0.0,
            delta_y: value as f64 * SCROLL_PER_NOTCH,
            is_precise: false,
            is_momentum: false,
        }),
        RelativeAxisCode::REL_HWHEEL => Some(InputEvent::Scroll {
            delta_x: value as f64 * SCROLL_PER_NOTCH,
            delta_y: 0.0,
            is_precise: false,
            is_momentum: false,
        }),
        _ => None,
    }
}

/// True for modifier keys, which should not count as "typing".
fn is_modifier(code: KeyCode) -> bool {
    matches!(
        code,
        KeyCode::KEY_LEFTSHIFT
            | KeyCode::KEY_RIGHTSHIFT
            | KeyCode::KEY_LEFTCTRL
            | KeyCode::KEY_RIGHTCTRL
            | KeyCode::KEY_LEFTALT
            | KeyCode::KEY_RIGHTALT
            | KeyCode::KEY_LEFTMETA
            | KeyCode::KEY_RIGHTMETA
            | KeyCode::KEY_CAPSLOCK
            | KeyCode::KEY_NUMLOCK
            | KeyCode::KEY_SCROLLLOCK
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use evdev::EventType;

    fn key_ev(code: KeyCode, value: i32) -> EvdevEvent {
        EvdevEvent::new(EventType::KEY.0, code.0, value)
    }

    fn rel_ev(code: RelativeAxisCode, value: i32) -> EvdevEvent {
        EvdevEvent::new(EventType::RELATIVE.0, code.0, value)
    }

    #[test]
    fn left_button_press_and_release() {
        let held = AtomicBool::new(false);
        let mut out = Vec::new();
        assert!(map_event(key_ev(KeyCode::BTN_LEFT, 1), &mut out, &held));
        assert!(held.load(Ordering::Acquire));
        assert!(matches!(out[0], InputEvent::LeftClick(None)));

        assert!(map_event(key_ev(KeyCode::BTN_LEFT, 0), &mut out, &held));
        assert!(!held.load(Ordering::Acquire));
        assert!(matches!(out[1], InputEvent::LeftUp));
    }

    #[test]
    fn right_and_middle_click_on_press_only() {
        let held = AtomicBool::new(false);
        let mut out = Vec::new();
        assert!(map_event(key_ev(KeyCode::BTN_RIGHT, 1), &mut out, &held));
        assert!(map_event(key_ev(KeyCode::BTN_MIDDLE, 1), &mut out, &held));
        // releases produce nothing
        assert!(!map_event(key_ev(KeyCode::BTN_RIGHT, 0), &mut out, &held));
        assert!(matches!(out[0], InputEvent::RightClick));
        assert!(matches!(out[1], InputEvent::MiddleClick));
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn wheel_notch_is_three_point_oh() {
        let held = AtomicBool::new(false);
        let mut out = Vec::new();
        assert!(map_event(rel_ev(RelativeAxisCode::REL_WHEEL, 1), &mut out, &held));
        assert!(map_event(rel_ev(RelativeAxisCode::REL_WHEEL, -1), &mut out, &held));
        assert!(map_event(rel_ev(RelativeAxisCode::REL_HWHEEL, 1), &mut out, &held));
        match out[0] {
            InputEvent::Scroll { delta_x, delta_y, is_precise, is_momentum } => {
                assert_eq!(delta_x, 0.0);
                assert_eq!(delta_y, 3.0);
                assert!(!is_precise && !is_momentum);
            }
            ref other => panic!("expected Scroll, got {:?}", other),
        }
        match out[1] {
            InputEvent::Scroll { delta_y, .. } => assert_eq!(delta_y, -3.0),
            ref other => panic!("expected Scroll, got {:?}", other),
        }
        match out[2] {
            InputEvent::Scroll { delta_x, delta_y, .. } => {
                assert_eq!(delta_x, 3.0);
                assert_eq!(delta_y, 0.0);
            }
            ref other => panic!("expected Scroll, got {:?}", other),
        }
    }

    #[test]
    fn typing_keys_modifiers_and_escape() {
        let held = AtomicBool::new(false);
        let mut out = Vec::new();
        // regular letter key press -> TypingKeyDown
        assert!(map_event(key_ev(KeyCode::KEY_A, 1), &mut out, &held));
        assert!(matches!(out[0], InputEvent::TypingKeyDown));
        // modifier press -> nothing
        assert!(!map_event(key_ev(KeyCode::KEY_LEFTSHIFT, 1), &mut out, &held));
        assert!(!map_event(key_ev(KeyCode::KEY_LEFTCTRL, 1), &mut out, &held));
        // escape -> EscapeKeyDown
        assert!(map_event(key_ev(KeyCode::KEY_ESC, 1), &mut out, &held));
        assert!(matches!(out[1], InputEvent::EscapeKeyDown));
        // auto-repeat (value 2) of a letter -> nothing (avoid flooding)
        assert!(!map_event(key_ev(KeyCode::KEY_A, 2), &mut out, &held));
        // a non-handled button (BTN_SIDE, >= BTN_MISC) -> nothing
        assert!(!map_event(key_ev(KeyCode::BTN_SIDE, 1), &mut out, &held));
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn pointer_motion_is_ignored() {
        let held = AtomicBool::new(false);
        let mut out = Vec::new();
        assert!(!map_event(rel_ev(RelativeAxisCode::REL_X, 5), &mut out, &held));
        assert!(!map_event(rel_ev(RelativeAxisCode::REL_Y, -3), &mut out, &held));
        assert!(out.is_empty());
    }
}
