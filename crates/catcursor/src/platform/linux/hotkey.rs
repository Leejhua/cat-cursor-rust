//! Global pause hotkey on KDE Plasma 6 (Wayland) via the KGlobalAccel D-Bus service.
//!
//! On Wayland this is *the* supported way to get a global shortcut: KWin routes key events to
//! `kglobalacceld`, which matches registered shortcuts and emits D-Bus signals (see
//! docs/research-linux-wayland.md §6). The flow implemented here, exactly per the research doc:
//!
//! 1. `org.kde.kglobalaccel` `/kglobalaccel` `org.kde.KGlobalAccel`.`getComponent("org.catcursor.App")`
//!    → returns the component object path (`/component/org.catcursor.App`).
//! 2. `setShortcutKeys(["org.catcursor.App", "pause"], {"Ctrl+Alt+P"}, 0)` — register the binding.
//! 3. `doRegister(["org.catcursor.App", "pause"])` — activate the registration.
//! 4. Subscribe to the component object's (`org.kde.kglobalaccel.Component`) `pressed` signal and
//!    emit [`InputEvent::TogglePauseHotkey`] when our shortcut fires.
//!
//! The shortcut is user-rebindable in *System Settings → Shortcuts*; KDE's conflict dialog
//! resolves clashes with other apps.
//!
//! **zbus 6 is async-only.** `zbus::blocking` was removed in zbus 6.0, so this uses the async
//! API driven by [`zbus::block_on`] on a dedicated thread (zbus's default async-io runtime runs
//! its reactor on its own global thread, so `block_on` works on a plain `std::thread`).
//!
//! **[UNVERIFIED]** The exact D-Bus marshalling of `QSet<QKeySequence>` in `setShortcutKeys`.
//! We pass the keys as `Vec<String>` (D-Bus signature `(as, as, u)`, i.e. each `QKeySequence` as
//! its portable text like `"Ctrl+Alt+P"`). If a given Plasma version expects a different
//! marshalling, `setShortcutKeys` returns an error and [`GlobalHotkey::spawn`] surfaces it as
//! `Err` — the app still works via the tray menu. Verify on the target with
//! `qdbus org.kde.kglobalaccel /kglobalaccel org.kde.KGlobalAccel.setShortcutKeys` introspection.
//! The exact string delivered in the `pressed` signal's `actionId` argument is also
//! [UNVERIFIED]; because this component registers only the single `pause` shortcut, any
//! `pressed` signal whose id mentions `pause` is treated as ours.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::app::InputEvent;

/// D-Bus identity of our KGlobalAccel component (must match the app's own bus name, which the
/// KWin bridge also uses).
const COMPONENT: &str = "org.catcursor.App";
/// Unique name of the pause shortcut within the component.
const SHORTCUT: &str = "pause";
/// Default key binding (user-rebindable in System Settings).
const DEFAULT_KEYS: &str = "Ctrl+Alt+P";
/// Upper bound for the whole registration handshake.
const REGISTER_TIMEOUT: Duration = Duration::from_secs(10);

/// A running global-hotkey registration. Drains via [`GlobalHotkey::drain`].
pub struct GlobalHotkey {
    /// `TogglePauseHotkey` events produced by the listener thread.
    queue: Arc<Mutex<Vec<InputEvent>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl GlobalHotkey {
    /// Registers the global pause shortcut with KGlobalAccel and spawns the signal listener.
    ///
    /// Returns `Err` with a clear message if the session bus / kglobalacceld is unreachable or
    /// registration fails — the caller should degrade gracefully (the tray menu still works).
    pub fn spawn() -> Result<GlobalHotkey, String> {
        let queue = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (result_tx, result_rx) = mpsc::channel::<Result<(), String>>();

        let thread = {
            let queue = Arc::clone(&queue);
            let stop = Arc::clone(&stop);
            thread::Builder::new()
                .name("catcursor-hotkey".into())
                .spawn(move || zbus::block_on(run_hotkey_thread(queue, stop, result_tx)))
                .map_err(|e| format!("failed to spawn hotkey thread: {e}"))?
        };

        match result_rx.recv_timeout(REGISTER_TIMEOUT) {
            Ok(Ok(())) => Ok(GlobalHotkey { queue, stop, thread: Some(thread) }),
            Ok(Err(e)) => {
                stop.store(true, Ordering::Release);
                drop(thread); // detach; the thread exits on its own once the bus call fails
                Err(e)
            }
            Err(_) => {
                stop.store(true, Ordering::Release);
                drop(thread);
                Err("timed out registering the global hotkey with KGlobalAccel".to_string())
            }
        }
    }

    /// Drains pending `TogglePauseHotkey` events into `out` (called once per frame).
    pub fn drain(&mut self, out: &mut Vec<InputEvent>) {
        if let Ok(mut q) = self.queue.lock() {
            out.append(&mut q);
        }
    }
}

impl Drop for GlobalHotkey {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Do NOT join: the listener thread is parked on `stream.next().await` and only wakes
        // when a signal arrives or the bus connection drops, so joining could block indefinitely.
        // Detaching is fine — the process tears the connection down on exit.
        drop(self.thread.take());
    }
}

/// Dedicated-thread body (driven by `zbus::block_on`): register, report the result, then listen.
async fn run_hotkey_thread(
    queue: Arc<Mutex<Vec<InputEvent>>>,
    stop: Arc<AtomicBool>,
    result_tx: mpsc::Sender<Result<(), String>>,
) {
    use zbus::export::ordered_stream::OrderedStreamExt;

    // ---- setup handshake; every failure sends Err exactly once and returns ----"
    let conn = match zbus::Connection::session().await {
        Ok(c) => c,
        Err(e) => {
            let _ = result_tx.send(Err(format!("cannot connect to the D-Bus session bus: {e}")));
            return;
        }
    };
    let kga = match zbus::Proxy::new(
        &conn,
        "org.kde.kglobalaccel",
        "/kglobalaccel",
        "org.kde.KGlobalAccel",
    )
    .await
    {
        Ok(p) => p,
        Err(e) => {
            let _ = result_tx.send(Err(format!(
                "cannot reach org.kde.kglobalaccel (is kglobalacceld running?): {e}"
            )));
            return;
        }
    };

    let comp_path: zbus::OwnedObjectPath =
        match kga.call("getComponent", &(COMPONENT,)).await {
            Ok(p) => p,
            Err(e) => {
                let _ = result_tx.send(Err(format!("KGlobalAccel getComponent failed: {e}")));
                return;
            }
        };

    let action = vec![COMPONENT.to_string(), SHORTCUT.to_string()];
    let keys = vec![DEFAULT_KEYS.to_string()];
    // [UNVERIFIED] marshalling of QSet<QKeySequence> — see module docs.
    if let Err(e) = kga.call::<_, _, ()>("setShortcutKeys", &(action.clone(), keys, 0u32)).await {
        let _ = result_tx.send(Err(format!("KGlobalAccel setShortcutKeys failed: {e}")));
        return;
    }
    if let Err(e) = kga.call::<_, _, ()>("doRegister", &(action.clone(),)).await {
        let _ = result_tx.send(Err(format!("KGlobalAccel doRegister failed: {e}")));
        return;
    }

    let comp = match zbus::Proxy::new(
        &conn,
        "org.kde.kglobalaccel",
        comp_path.as_str(),
        "org.kde.kglobalaccel.Component",
    )
    .await
    {
        Ok(p) => p,
        Err(e) => {
            let _ = result_tx.send(Err(format!("cannot open KGlobalAccel component object: {e}")));
            return;
        }
    };
    let mut stream = match comp.receive_signal("pressed").await {
        Ok(s) => s,
        Err(e) => {
            let _ = result_tx.send(Err(format!("cannot subscribe to the KGlobalAccel pressed signal: {e}")));
            return;
        }
    };

    // Registration succeeded — report, then listen until stopped or the bus goes away.
    let _ = result_tx.send(Ok(()));

    while !stop.load(Ordering::Acquire) {
        let msg = match stream.next().await {
            Some(m) => m,
            None => break, // stream terminated (connection closed)
        };
        // `pressed(QString actionId, QVariantMap options)`.
        let body: Result<(String, HashMap<String, zbus::OwnedVariant>), _> =
            msg.body().deserialize();
        if let Ok((action_id, _options)) = body {
            // [UNVERIFIED] exact actionId format; we register only `pause`, so a lenient match.
            if action_id.contains(SHORTCUT) {
                if let Ok(mut q) = queue.lock() {
                    q.push(InputEvent::TogglePauseHotkey);
                }
            }
        }
    }
}
