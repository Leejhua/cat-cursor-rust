//! Global input via low-level Windows hooks (`WH_MOUSE_LL` + `WH_KEYBOARD_LL`) on a
//! dedicated thread, plus cursor-position polling — `docs/research-windows.md` §2.
//!
//! **Threading model (required by Win32):** low-level hook callbacks are invoked on the
//! thread that installed them, inside that thread's message loop. [`InputHooks::spawn`]
//! therefore starts a dedicated thread that installs both hooks and then blocks in
//! `GetMessageW`. The callbacks do the absolute minimum (decode + `try_send` +
//! `CallNextHookEx`) so we never exceed `LowLevelHooksTimeout` (which would silently
//! remove the hook, §2.5).
//!
//! **Cursor following** does NOT come from the mouse hook: the main thread polls
//! [`cursor_pos_logical`] (`GetCursorPos`) at frame rate — cheap and always fresh. The
//! hook only reports clicks, drags, wheel and keys.
//!
//! Injected (synthetic) events are intentionally **not** filtered: the cat should react
//! to all input the user sees, including accessibility-tool and remote-desktop input.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;

use catcore::geom::Point;
use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_CAPITAL, VK_CONTROL, VK_ESCAPE, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU,
    VK_NUMLOCK, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SCROLL, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetCursorPos, GetMessageW, PostThreadMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, HHOOK, HC_ACTION, KBDLLHOOKSTRUCT, MSLLHOOKSTRUCT, MSG,
    WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NULL, WM_RBUTTONDOWN, WM_SYSKEYDOWN,
};

use super::coords;
use crate::app::InputEvent;

/// Bounded channel capacity between the hook thread and the main thread (§2.4).
/// Generous enough that bursts (wheel spins, drag moves) are never dropped in practice;
/// if it ever fills, `try_send` drops the incoming event rather than blocking the hook
/// callback past `LowLevelHooksTimeout`.
const CHANNEL_BOUND: usize = 1024;

/// Guards against spawning two `InputHooks` at once: both hook threads would install
/// global hooks but only one static sender exists, so one instance would silently stop
/// receiving events. Held for the lifetime of the returned `InputHooks`.
static HOOKS_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Virtual-key codes that are not "typing": the classic modifiers (either side plus the
/// generic codes) and the lock keys. Everything else that goes down counts as typing.
const NON_TYPING_VKS: &[u32] = &[
    VK_SHIFT.0 as u32,
    VK_CONTROL.0 as u32,
    VK_MENU.0 as u32, // ALT
    VK_LSHIFT.0 as u32,
    VK_RSHIFT.0 as u32,
    VK_LCONTROL.0 as u32,
    VK_RCONTROL.0 as u32,
    VK_LMENU.0 as u32,
    VK_RMENU.0 as u32,
    VK_LWIN.0 as u32,
    VK_RWIN.0 as u32,
    VK_CAPITAL.0 as u32, // Caps Lock — a toggle, not typing
    VK_NUMLOCK.0 as u32, // Num Lock
    VK_SCROLL.0 as u32,  // Scroll Lock
];

/// The event sender installed for the hook callbacks. Hook procedures are plain
/// `extern "system" fn` pointers (no closures), so the channel endpoint lives in a
/// static. The mutex is only ever locked (a) on the hook thread to read the sender for
/// a single non-blocking `try_send`, and (b) during spawn/teardown — callbacks all run
/// serialized on the one hook thread, so the lock is effectively uncontended and never
/// held across a blocking call (§2.5 callback budget).
static EVENT_TX: Mutex<Option<mpsc::SyncSender<InputEvent>>> = Mutex::new(None);

/// Left-button state for drag detection. Written only by the mouse hook callback (which
/// always runs on the hook thread); an atomic keeps the callback lock-free.
static LEFT_BUTTON_DOWN: AtomicBool = AtomicBool::new(false);

/// Owns the global input hook thread. Dropping it uninstalls the hooks and joins the
/// thread. `Send` — the receiver, shutdown flag and join handle all are; the hooks
/// themselves live and die on the hook thread.
pub struct InputHooks {
    rx: mpsc::Receiver<InputEvent>,
    shutdown: Arc<AtomicBool>,
    hook_thread_id: u32,
    thread: Option<thread::JoinHandle<()>>,
}

impl InputHooks {
    /// Spawns the dedicated hook thread, installs `WH_MOUSE_LL` + `WH_KEYBOARD_LL` on it
    /// and blocks until installation succeeded (or failed). The thread then runs a
    /// blocking `GetMessageW` loop for as long as the returned value is alive.
    pub fn spawn() -> Result<InputHooks, String> {
        if HOOKS_ACTIVE.swap(true, Ordering::SeqCst) {
            return Err(
                "input hooks are already running (only one InputHooks allowed)".to_string()
            );
        }
        let result = spawn_inner();
        if result.is_err() {
            HOOKS_ACTIVE.store(false, Ordering::SeqCst);
        }
        result
    }

    /// Drains all pending input events into `out` (non-blocking). Call once per frame
    /// on the main thread.
    pub fn drain(&mut self, out: &mut Vec<InputEvent>) {
        while let Ok(ev) = self.rx.try_recv() {
            out.push(ev);
        }
    }
}

impl Drop for InputHooks {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        // Wake the blocking GetMessageW so the thread observes the shutdown flag.
        // Fails harmlessly if the thread already exited.
        unsafe {
            let _ = PostThreadMessageW(self.hook_thread_id, WM_NULL, WPARAM(0), LPARAM(0));
        }
        if let Ok(mut guard) = EVENT_TX.lock() {
            *guard = None;
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        HOOKS_ACTIVE.store(false, Ordering::SeqCst);
    }
}

/// The actual spawn work, split out so [`InputHooks::spawn`] can hold the
/// [`HOOKS_ACTIVE`] guard across it.
fn spawn_inner() -> Result<InputHooks, String> {
    let (tx, rx) = mpsc::sync_channel::<InputEvent>(CHANNEL_BOUND);
    let shutdown = Arc::new(AtomicBool::new(false));
    // Readiness handshake: the hook thread reports the installed state plus its thread
    // id (needed later to wake it via PostThreadMessageW) before entering the blocking
    // message loop.
    let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<u32, String>>(1);
    let thread = {
        let shutdown = Arc::clone(&shutdown);
        thread::Builder::new()
            .name("catcursor-input-hooks".to_string())
            .spawn(move || hook_thread_main(tx, shutdown, ready_tx))
            .map_err(|e| format!("failed to spawn input hook thread: {e}"))?
    };
    match ready_rx.recv() {
        Ok(Ok(thread_id)) => Ok(InputHooks {
            rx,
            shutdown,
            hook_thread_id: thread_id,
            thread: Some(thread),
        }),
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(e)
        }
        Err(_) => {
            let _ = thread.join();
            Err("input hook thread exited during startup".to_string())
        }
    }
}

/// Hook thread entry point: install both hooks, report readiness, run the message loop,
/// then uninstall. All Win32 calls here are the unavoidable FFI kind (§2.2).
fn hook_thread_main(
    tx: mpsc::SyncSender<InputEvent>,
    shutdown: Arc<AtomicBool>,
    ready: mpsc::SyncSender<Result<u32, String>>,
) {
    // Install the sender BEFORE the hooks so no callback can fire against a missing
    // channel (a callback between SetWindowsHookExW and this store would otherwise
    // silently drop its event).
    match EVENT_TX.lock() {
        Ok(mut guard) => *guard = Some(tx),
        Err(_) => {
            let _ = ready.send(Err("input hook event channel poisoned".to_string()));
            return;
        }
    }

    let installed = unsafe { install_hooks() };
    let (mouse_hook, keyboard_hook) = match installed {
        Ok(hooks) => hooks,
        Err(e) => {
            if let Ok(mut guard) = EVENT_TX.lock() {
                *guard = None;
            }
            let _ = ready.send(Err(e));
            return;
        }
    };

    let thread_id = unsafe { GetCurrentThreadId() };
    if ready.send(Ok(thread_id)).is_err() {
        // The spawning side is gone; shut down immediately.
        shutdown.store(true, Ordering::SeqCst);
    }

    // Blocking message loop — this is what invokes the hook callbacks on this thread.
    // No hwnd lives here, so TranslateMessage/DispatchMessageW are unnecessary (§2.2).
    let mut msg = MSG::default();
    loop {
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        // GetMessageW returns -1 on error, 0 on WM_QUIT, >0 otherwise; BOOL::as_bool
        // would treat -1 as "true", so compare the raw value.
        let result = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if result.0 <= 0 {
            break;
        }
    }

    if let Ok(mut guard) = EVENT_TX.lock() {
        *guard = None;
    }
    unsafe {
        let _ = UnhookWindowsHookEx(mouse_hook);
        let _ = UnhookWindowsHookEx(keyboard_hook);
    }
}

/// Installs both low-level hooks on the calling thread. On partial failure the already
/// installed hook is removed again before returning the error.
unsafe fn install_hooks() -> Result<(HHOOK, HHOOK), String> {
    // For WH_*_LL hooks the callback runs inside our own process, so the exe module
    // handle is the correct hMod (a DLL is not required) — §2.2.
    let hmod: HINSTANCE = unsafe { GetModuleHandleW(None) }
        .map_err(|e| format!("GetModuleHandleW failed: {e}"))?
        .into();
    let mouse_hook =
        unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_ll_proc), Some(hmod), 0) }
            .map_err(|e| format!("SetWindowsHookExW(WH_MOUSE_LL) failed: {e}"))?;
    let keyboard_hook = match unsafe {
        SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_ll_proc), Some(hmod), 0)
    } {
        Ok(hook) => hook,
        Err(e) => {
            let _ = unsafe { UnhookWindowsHookEx(mouse_hook) };
            return Err(format!("SetWindowsHookExW(WH_KEYBOARD_LL) failed: {e}"));
        }
    };
    Ok((mouse_hook, keyboard_hook))
}

/// Extracts the signed wheel delta from the high word of `MSLLHOOKSTRUCT.mouseData`
/// (§2.3). Positive = wheel rotated away from the user (vertical) / tilted right
/// (horizontal). Pure function — unit-tested below.
fn wheel_delta(mouse_data: u32) -> i16 {
    ((mouse_data >> 16) & 0xFFFF) as u16 as i16
}

/// Sends one decoded event to the main thread without ever blocking the hook callback.
fn try_emit(ev: InputEvent) {
    if let Ok(guard) = EVENT_TX.lock() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.try_send(ev);
        }
    }
}

/// `WH_MOUSE_LL` callback. Runs on the hook thread inside its message loop; keeps to
/// decode + `try_send` + `CallNextHookEx` (§2.4/§2.5).
unsafe extern "system" fn mouse_ll_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let msg = wparam.0 as u32;
        // SAFETY: for HC_ACTION, lparam points to a valid MSLLHOOKSTRUCT for the
        // duration of this callback (Win32 contract, §2.3).
        let ms = unsafe { &*(lparam.0 as *const MSLLHOOKSTRUCT) };
        let event = match msg {
            WM_LBUTTONDOWN => {
                LEFT_BUTTON_DOWN.store(true, Ordering::Relaxed);
                Some(InputEvent::LeftClick(Some(coords::logical_from_physical(
                    ms.pt.x, ms.pt.y,
                ))))
            }
            WM_LBUTTONUP => {
                LEFT_BUTTON_DOWN.store(false, Ordering::Relaxed);
                Some(InputEvent::LeftUp)
            }
            // Drag = pointer moved while the left button is held (state tracked here on
            // the hook thread). Plain moves are NOT sent — the main thread polls
            // GetCursorPos for following (§2.3).
            WM_MOUSEMOVE if LEFT_BUTTON_DOWN.load(Ordering::Relaxed) => Some(
                InputEvent::LeftDrag(coords::logical_from_physical(ms.pt.x, ms.pt.y)),
            ),
            WM_RBUTTONDOWN => Some(InputEvent::RightClick),
            WM_MBUTTONDOWN => Some(InputEvent::MiddleClick),
            WM_MOUSEWHEEL => Some(InputEvent::Scroll {
                delta_x: 0.0,
                // Normalize one wheel notch (WHEEL_DELTA=120) to ~3.0 units: the state
                // machine's non-precise scroll impulse is clamp(mag*3.4, 6.8, 12.5), whose
                // design center is mag ≈ 2–3.7 (macOS scrollingDeltaY per notch).
                delta_y: wheel_delta(ms.mouseData) as f64 / 40.0,
                is_precise: false,
                is_momentum: false,
            }),
            WM_MOUSEHWHEEL => Some(InputEvent::Scroll {
                delta_x: wheel_delta(ms.mouseData) as f64 / 40.0,
                delta_y: 0.0,
                is_precise: false,
                is_momentum: false,
            }),
            _ => None,
        };
        if let Some(ev) = event {
            try_emit(ev);
        }
    }
    // Always call and always return its value — for `code < 0` too — so other hooks
    // (AV, accessibility) keep working (§2.5).
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// `WH_KEYBOARD_LL` callback. Key down (auto-repeat included — continuous typing should
/// keep the avoidance active) maps to `TypingKeyDown`, except modifiers/lock keys
/// (ignored) and Escape (`EscapeKeyDown`).
unsafe extern "system" fn keyboard_ll_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let msg = wparam.0 as u32;
        if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
            // SAFETY: for HC_ACTION, lparam points to a valid KBDLLHOOKSTRUCT for the
            // duration of this callback (Win32 contract, §2.3).
            let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let vk = kb.vkCode;
            let event = if vk == VK_ESCAPE.0 as u32 {
                Some(InputEvent::EscapeKeyDown)
            } else if NON_TYPING_VKS.contains(&vk) {
                None
            } else {
                Some(InputEvent::TypingKeyDown)
            };
            if let Some(ev) = event {
                try_emit(ev);
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Latest global cursor position in catcore logical coordinates (Y-up, origin at the
/// primary monitor's bottom-left). Callable from any thread; cheap enough to poll at
/// frame rate (§2.3). Falls back to the logical origin if `GetCursorPos` fails (which
/// effectively never happens while any display is attached).
pub fn cursor_pos_logical() -> Point {
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        coords::logical_from_physical(pt.x, pt.y)
    } else {
        Point::ZERO
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_delta_extracts_signed_high_word() {
        // One notch up/away: +120 in the high word.
        assert_eq!(wheel_delta(120u32 << 16), 120);
        // One notch down/toward: -120 = 0xFF88 as i16 in the high word.
        assert_eq!(wheel_delta(0xFF88_0000), -120);
        // Low word (e.g. button state) must not leak into the delta.
        assert_eq!(wheel_delta((120u32 << 16) | 0x0000_00FF), 120);
        assert_eq!(wheel_delta(0), 0);
        // High-resolution wheels report fractions of a notch.
        assert_eq!(wheel_delta(60u32 << 16), 60);
    }

    #[test]
    fn non_typing_vks_cover_modifiers_and_locks() {
        for vk in [
            VK_SHIFT, VK_CONTROL, VK_MENU, VK_LSHIFT, VK_RSHIFT, VK_LCONTROL, VK_RCONTROL,
            VK_LMENU, VK_RMENU, VK_LWIN, VK_RWIN, VK_CAPITAL, VK_NUMLOCK, VK_SCROLL,
        ] {
            assert!(NON_TYPING_VKS.contains(&(vk.0 as u32)), "vk {}", vk.0);
        }
        // Typing keys and Escape are not in the exclusion list.
        assert!(!NON_TYPING_VKS.contains(&(b'A' as u32)));
        assert!(!NON_TYPING_VKS.contains(&(VK_ESCAPE.0 as u32)));
        assert!(!NON_TYPING_VKS.contains(&13u32)); // Enter
        assert!(!NON_TYPING_VKS.contains(&8u32)); // Backspace
    }
}
