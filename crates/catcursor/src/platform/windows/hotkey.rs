//! Global pause hotkey (Ctrl+Alt+P) via `RegisterHotKey` — `docs/research-windows.md` §5.
//!
//! **Integrator contract (main loop):** registration happens on the *calling* thread
//! with a `None` hwnd, so `WM_HOTKEY` (786) is posted to that thread's message queue.
//! The main loop must map it to an input event like this:
//!
//! ```rust,ignore
//! if msg.message == WM_HOTKEY && msg.wParam.0 == PAUSE_HOTKEY_ID as usize {
//!     app.handle_input(InputEvent::TogglePauseHotkey);
//! }
//! ```
//!
//! Call [`register_pause_hotkey`] on the main thread **before** entering the message
//! loop, after the thread owns a message queue (creating the overlay hwnd — or any
//! window — guarantees this; a single `PeekMessageW` call also forces queue creation).
//! Call [`unregister_pause_hotkey`] on the same thread before the loop exits.

use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, VK_P,
};

/// Hotkey id for the pause toggle. Arrives as `WM_HOTKEY`'s `wParam`. Chosen well away
/// from the 0x0000–0xBFFF range Microsoft reserves for system-wide hotkeys shared
/// between applications (e.g. `GlobalAddAtom` users).
pub const PAUSE_HOTKEY_ID: i32 = 0xC47;

/// Registers Ctrl+Alt+P as a system-wide hotkey on the **calling** thread (§5.2/§5.3).
///
/// `MOD_NOREPEAT` (Win7+) suppresses auto-repeat, so holding the combination produces a
/// single `WM_HOTKEY`. Fails when another application already registered the same
/// combination — the integrator should surface that (e.g. via the tray tooltip) rather
/// than retry blindly.
pub fn register_pause_hotkey() -> Result<(), String> {
    unsafe {
        RegisterHotKey(
            None,
            PAUSE_HOTKEY_ID,
            MOD_ALT | MOD_CONTROL | MOD_NOREPEAT,
            VK_P.0 as u32,
        )
    }
    .map_err(|e| {
        format!("RegisterHotKey(Ctrl+Alt+P) failed — another app may own the combination: {e}")
    })
}

/// Unregisters the pause hotkey. Must be called on the same thread that registered it.
/// Errors (e.g. already unregistered) are ignored — teardown must not fail.
pub fn unregister_pause_hotkey() {
    let _ = unsafe { UnregisterHotKey(None, PAUSE_HOTKEY_ID) };
}
