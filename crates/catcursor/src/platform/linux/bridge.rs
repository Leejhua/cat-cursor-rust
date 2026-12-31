//! KWin D-Bus bridge client — receives global cursor position and output geometry pushed by
//! the bundled KWin script `kwin/catcursor-bridge.js` (see docs/research-linux-wayland.md §2.1
//! and kwin/README.md).
//!
//! ## Protocol (must match kwin/catcursor-bridge.js exactly)
//!
//! The app owns the session-bus name `org.catcursor.App` and serves the interface
//! `org.catcursor.App` at the object path `/org/catcursor/App` with two methods:
//!
//! | D-Bus member (case-sensitive!) | Rust method | Payload |
//! |---|---|---|
//! | `setCursorPos` | `set_cursor_pos` | `(x: i32, y: i32)` — KWin global **logical** px, Y-down |
//! | `setOutputGeometry` | `set_output_geometry` | `(name: s, output_rect: s, work_area_rect: s, dpr: s)` — rects are `"x,y,w,h"` strings |
//!
//! The member names are lowerCamelCase **on purpose**: D-Bus member names are case-sensitive and
//! the KWin script calls `callDBus(..., "setCursorPos", ...)` / `"setOutputGeometry"`. The zbus
//! interface macro would otherwise PascalCase them (`SetCursorPos`), which KWin would not match,
//! so every method carries an explicit `#[zbus(name = "...")]` rename.
//!
//! After serving, the app calls `org.kde.KWin` / `Scripting` / `org.kde.kwin.Scripting`
//! `loadScript(absolute_path, "catcursor-bridge")`; the script then pushes values fire-and-forget
//! via async `callDBus`. On drop the app calls `unloadScript("catcursor-bridge")`.
//!
//! ## Threading model (zbus 6.11.1 — verified against the crate sources)
//!
//! zbus 6 has **no blocking API** (`zbus::blocking` was removed in the 6.x rewrite); it is
//! async-only. `zbus::block_on(future)` runs a future to completion on the calling thread
//! *together with that thread's own runtime* (zbus src/utils.rs → runtime/zruntime.rs →
//! `zruntime::block_on`): while the thread is parked inside `block_on`, it also runs the
//! connection's socket reader and the object-server dispatch of our interface methods.
//!
//! Therefore [`KWinBridge::connect`] spawns one dedicated thread that:
//! 1. builds the connection (`connection::Builder::session().name(...).serve_at(...).build()`),
//! 2. calls `loadScript` through a proxy on the same connection,
//! 3. reports the result to the calling thread over an mpsc channel,
//! 4. parks on `connection.closed().await` — serving pushes until [`Drop`] closes the
//!    connection (via a clone) and joins the thread.
//!
//! The interface methods themselves only store into atomics / an `RwLock`, so they are O(1) and
//! safe under the object server's concurrent dispatch.
//!
//! ## Degradation
//!
//! If the script cannot be loaded (scripting disabled, non-KDE session), [`KWinBridge::connect`]
//! returns a clear `Err`; the integrator should degrade gracefully (cat idles at its last known
//! position) — there is no alternative cursor source on Wayland (research §2.4).
//!
//! ## Known limitations
//!
//! - The script only *pushes* outputs; it never tells us when an output disappears, so a
//!   hot-unplugged output can linger in [`KWinBridge::outputs`] until restart. The overlay
//!   treats bridge data as a hint and cross-checks with its own wl_output list.
//! - `loadScript` returning a negative id is treated as failure; the exact negative-return
//!   semantics of KWin are **[UNVERIFIED]** (the common failure modes — scripting disabled,
//!   missing file — surface as D-Bus errors, which we do handle).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::JoinHandle;
use std::time::Duration;

/// Name the app owns on the session bus (must match the script's `DBUS_SERVICE`).
pub const DBUS_SERVICE: &str = "org.catcursor.App";
/// Object path the interface is served at (must match the script's `DBUS_PATH`).
pub const DBUS_PATH: &str = "/org/catcursor/App";
/// Interface name (must match the script's `DBUS_INTERFACE`).
#[allow(dead_code)] // documented contract constant (interface name used by the interface macro)
pub const DBUS_INTERFACE: &str = "org.catcursor.App";
/// Plugin name the script is loaded under (must match the script / kwin/README.md).
pub const SCRIPT_NAME: &str = "catcursor-bridge";
/// KWin's scripting service (research §2.1: service `org.kde.KWin`, path `/Scripting`,
/// interface `org.kde.kwin.Scripting`).
const KWIN_SERVICE: &str = "org.kde.KWin";
const KWIN_PATH: &str = "/Scripting";
const KWIN_INTERFACE: &str = "org.kde.kwin.Scripting";

/// Per-output geometry as pushed by the KWin script.
///
/// All values are in **KWin global logical space** (Y-down, origin = top-left of the outputs
/// bounding box) — the same space as `workspace.cursorPos`. Rects are `(x, y, w, h)`.
#[derive(Clone, Debug)]
pub struct OutputInfo {
    /// KWin output name (e.g. `"HDMI-A-1"`); matches the wl_output/xdg-output name.
    pub name: String,
    /// Full output geometry `(x, y, w, h)` in KWin global logical px.
    pub output_rect: (f64, f64, f64, f64),
    /// Work area `(x, y, w, h)` = output minus panel/struts exclusive zones
    /// (`workspace.clientArea(WorkArea, ...)`, research §8).
    pub work_area: (f64, f64, f64, f64),
    /// `output.devicePixelRatio` (exact qreal, e.g. 1.5 under fractional scaling).
    pub dpr: f64,
}

/// State written by the D-Bus interface methods (on the bridge thread) and read by the run
/// loop thread. Cursor x/y are packed into one atomic so a read never tears between two pushes.
struct SharedState {
    /// High 32 bits = x bit pattern, low 32 bits = y bit pattern (KWin space).
    cursor: AtomicU64,
    /// Latest output geometries, upserted by output name.
    outputs: RwLock<Vec<OutputInfo>>,
}

impl SharedState {
    fn new() -> SharedState {
        SharedState { cursor: AtomicU64::new(0), outputs: RwLock::new(Vec::new()) }
    }

    fn set_cursor(&self, x: i32, y: i32) {
        let packed = ((x as u32 as u64) << 32) | (y as u32 as u64);
        self.cursor.store(packed, Ordering::Release);
    }

    fn cursor(&self) -> (i32, i32) {
        let packed = self.cursor.load(Ordering::Acquire);
        ((packed >> 32) as u32 as i32, (packed & 0xFFFF_FFFF) as u32 as i32)
    }
}

/// The D-Bus interface served at [`DBUS_PATH`]. See the module docs for why the method renames
/// are required.
struct CatCursorInterface {
    state: Arc<SharedState>,
}

#[zbus::interface(name = "org.catcursor.App")]
impl CatCursorInterface {
    /// `setCursorPos(x: i32, y: i32)` — called on every `cursorPosChanged` (event-driven).
    #[zbus(name = "setCursorPos")]
    fn set_cursor_pos(&self, x: i32, y: i32) {
        self.state.set_cursor(x, y);
    }

    /// `setOutputGeometry(name, output_rect, work_area_rect, dpr)` — all strings, called on
    /// load / screensChanged / geometryChanged / scaleChanged. Rects are `"x,y,w,h"`.
    #[zbus(name = "setOutputGeometry")]
    fn set_output_geometry(&self, name: &str, output_rect: &str, work_area_rect: &str, dpr: &str) {
        let (Some(out), Some(wa), Some(d)) =
            (parse_rect(output_rect), parse_rect(work_area_rect), parse_dpr(dpr))
        else {
            // Geometry pushes are rare (not per-cursor-move), so a one-line diagnostic is cheap.
            eprintln!(
                "catcursor: ignoring malformed setOutputGeometry push \
                 (name={name:?}, output_rect={output_rect:?}, work_area_rect={work_area_rect:?}, dpr={dpr:?})"
            );
            return;
        };
        let info = OutputInfo {
            name: name.to_string(),
            output_rect: out,
            work_area: wa,
            dpr: d,
        };
        let mut outputs = self
            .state
            .outputs
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match outputs.iter_mut().find(|o| o.name == name) {
            Some(existing) => *existing = info,
            None => outputs.push(info),
        }
    }
}

/// A live connection to the KWin script bridge. Dropping it unloads the script and stops the
/// bridge thread.
///
/// **Threading note:** [`Drop`] drives short `zbus::block_on` calls on the dropping thread;
/// per zbus 6 semantics that panics if called from inside a zbus runtime task. Drop this from
/// the plain run-loop thread (the intended usage), not from a D-Bus handler.
pub struct KWinBridge {
    state: Arc<SharedState>,
    /// Clone of the serving connection; closing it makes the bridge thread's
    /// `connection.closed().await` resolve so the thread can be joined.
    connection: zbus::Connection,
    thread: Option<JoinHandle<()>>,
}

impl KWinBridge {
    /// Connects to the session bus, owns [`DBUS_SERVICE`], serves the interface, and loads the
    /// KWin script at `script_path` (which must exist — a clear error is returned otherwise).
    ///
    /// Blocks until the bridge thread has either finished loading the script (returns `Ok`) or
    /// failed (returns `Err` with the reason).
    pub fn connect(script_path: &Path) -> Result<KWinBridge, String> {
        if !script_path.is_file() {
            return Err(format!(
                "KWin bridge script not found at {} (expected kwin/catcursor-bridge.js; \
                 see kwin/README.md)",
                script_path.display()
            ));
        }
        let abs_path = script_path.canonicalize().map_err(|e| {
            format!("cannot resolve bridge script path {}: {e}", script_path.display())
        })?;

        let state = Arc::new(SharedState::new());
        let (tx, rx) = std::sync::mpsc::channel::<Result<zbus::Connection, String>>();
        let thread_state = Arc::clone(&state);
        let thread = std::thread::Builder::new()
            .name("catcursor-kwin-bridge".to_string())
            .spawn(move || bridge_thread_main(thread_state, abs_path, tx))
            .map_err(|e| format!("failed to spawn the KWin bridge thread: {e}"))?;

        match rx.recv() {
            Ok(Ok(connection)) => Ok(KWinBridge { state, connection, thread: Some(thread) }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                let _ = thread.join();
                Err("KWin bridge thread exited without reporting a result".to_string())
            }
        }
    }

    /// Latest pushed cursor position in KWin global logical space (Y-down). Returns `(0, 0)`
    /// until the script's first push arrives.
    pub fn cursor_pos_kwin(&self) -> (i32, i32) {
        self.state.cursor()
    }

    /// Latest pushed output geometries (KWin global logical space). Empty until the script's
    /// first `setOutputGeometry` push arrives.
    pub fn outputs(&self) -> Vec<OutputInfo> {
        self.state
            .outputs
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl Drop for KWinBridge {
    fn drop(&mut self) {
        // 1. Best-effort script unload on a short-lived one-shot connection, driven to
        //    completion on this thread by `zbus::block_on` (zbus 6 is async-only). The method
        //    timeout bounds the exit path if KWin/the bus is wedged.
        let unload_result = zbus::block_on(async {
            let conn = zbus::connection::Builder::session()
                .method_timeout(Duration::from_secs(5))
                .build()
                .await?;
            let proxy =
                zbus::Proxy::new(&conn, KWIN_SERVICE, KWIN_PATH, KWIN_INTERFACE).await?;
            let unloaded: bool = proxy.call("unloadScript", &(SCRIPT_NAME,)).await?;
            Ok::<bool, zbus::Error>(unloaded)
        });
        match unload_result {
            Ok(true) => {}
            Ok(false) => {
                eprintln!("catcursor: KWin reported the bridge script was not loaded at exit")
            }
            Err(e) => {
                // Not fatal: the script dies with the session / next login anyway.
                eprintln!("catcursor: failed to unload the KWin bridge script: {e}");
            }
        }

        // 2. Close the serving connection (through a clone — `close` operates on the shared
        //    inner) so the bridge thread's `closed().await` resolves...
        let connection = self.connection.clone();
        let _ = zbus::block_on(async move { connection.close().await });

        // 3. ...then join the bridge thread.
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Body of the dedicated bridge thread. See the module docs for the threading model.
fn bridge_thread_main(
    state: Arc<SharedState>,
    script_path: PathBuf,
    tx: std::sync::mpsc::Sender<Result<zbus::Connection, String>>,
) {
    zbus::block_on(async move {
        match serve(&state, &script_path).await {
            Ok(connection) => {
                // If the caller is gone, exit (dropping the connection releases the name).
                if tx.send(Ok(connection.clone())).is_err() {
                    return;
                }
                // Park until KWinBridge::drop closes its clone of this connection. While
                // parked, this thread's runtime keeps running the socket reader and the
                // object-server dispatch of CatCursorInterface methods.
                connection.closed().await;
            }
            Err(e) => {
                let _ = tx.send(Err(e));
            }
        }
    });
}

/// Builds the serving connection and loads the KWin script. Runs on the bridge thread inside
/// `zbus::block_on`.
async fn serve(state: &Arc<SharedState>, script_path: &Path) -> Result<zbus::Connection, String> {
    let iface = CatCursorInterface { state: Arc::clone(state) };
    let connection = zbus::connection::Builder::session()
        .name(DBUS_SERVICE)
        .serve_at(DBUS_PATH, iface)
        // Bound the outgoing loadScript call: zbus has no default method timeout, and a wedged
        // KWin must not hang connect() forever.
        .method_timeout(Duration::from_secs(15))
        .build()
        .await
        .map_err(|e| {
            format!("failed to own {DBUS_SERVICE} on the session bus (is a D-Bus session \
                     running? another catcursor instance already owns the name?): {e}")
        })?;

    // Load the script through a proxy on the same connection. The name is already owned and
    // the interface already served at this point, so the script's initial fire-and-forget
    // pushes (it pushes once immediately on load) are dispatched even while this call is in
    // flight.
    let proxy = zbus::Proxy::new(&connection, KWIN_SERVICE, KWIN_PATH, KWIN_INTERFACE)
        .await
        .map_err(|e| {
            format!("cannot reach {KWIN_SERVICE} {KWIN_PATH} {KWIN_INTERFACE} \
                     (is this a KDE Plasma Wayland session?): {e}")
        })?;
    let script_path_str = script_path.to_string_lossy().into_owned();
    let script_id: i32 = proxy
        .call("loadScript", &(script_path_str, SCRIPT_NAME))
        .await
        .map_err(|e| format!("{KWIN_INTERFACE}.loadScript failed for {}: {e}", script_path.display()))?;
    if script_id < 0 {
        return Err(format!(
            "KWin refused to load {} (loadScript returned script id {script_id})",
            script_path.display()
        ));
    }
    Ok(connection)
}

/// Locates `kwin/catcursor-bridge.js`, in order:
/// 1. next to the current executable (`<exe>/catcursor-bridge.js`, then `<exe>/kwin/...`),
/// 2. `<exe>/../../kwin/catcursor-bridge.js`,
/// 3. the project `kwin/` directory via the compile-time `CARGO_MANIFEST_DIR`
///    (`<repo>/crates/catcursor` → `<repo>/kwin/catcursor-bridge.js`) as a last resort — this
///    only exists on a development checkout.
///
/// Returns `None` when no candidate exists; the integrator should then surface a clear error.
pub fn default_script_path() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("catcursor-bridge.js"));
            candidates.push(dir.join("kwin").join("catcursor-bridge.js"));
            candidates.push(dir.join("..").join("..").join("kwin").join("catcursor-bridge.js"));
        }
    }
    candidates.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("kwin")
            .join("catcursor-bridge.js"),
    );
    candidates.into_iter().find(|p| p.is_file())
}

/// Parses a `"x,y,w,h"` rect string (as sent by the KWin script) into `(x, y, w, h)`.
/// Tolerates surrounding whitespace per component; rejects wrong component counts, unparseable
/// numbers, and non-finite values (`NaN`, `inf` — Rust's f64 parser accepts those spellings).
fn parse_rect(s: &str) -> Option<(f64, f64, f64, f64)> {
    let mut parts = s.split(',');
    let x = parts.next()?.trim().parse::<f64>().ok()?;
    let y = parts.next()?.trim().parse::<f64>().ok()?;
    let w = parts.next()?.trim().parse::<f64>().ok()?;
    let h = parts.next()?.trim().parse::<f64>().ok()?;
    if parts.next().is_some() {
        return None; // exactly four components
    }
    if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() {
        return None;
    }
    Some((x, y, w, h))
}

/// Parses the device-pixel-ratio string; rejects non-numbers and non-positive/non-finite values.
fn parse_dpr(s: &str) -> Option<f64> {
    let d = s.trim().parse::<f64>().ok()?;
    if d.is_finite() && d > 0.0 {
        Some(d)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_rect_accepts_integers() {
        assert_eq!(parse_rect("1920,0,1920,1080"), Some((1920.0, 0.0, 1920.0, 1080.0)));
    }

    #[test]
    fn parse_rect_accepts_negative_and_fractional() {
        assert_eq!(parse_rect("-1920,0,1920,1080"), Some((-1920.0, 0.0, 1920.0, 1080.0)));
        assert_eq!(
            parse_rect("0.5,1.25,1279.5,1023.75"),
            Some((0.5, 1.25, 1279.5, 1023.75))
        );
    }

    #[test]
    fn parse_rect_tolerates_whitespace() {
        assert_eq!(parse_rect(" 1 , 2 , 3 , 4 "), Some((1.0, 2.0, 3.0, 4.0)));
    }

    #[test]
    fn parse_rect_rejects_malformed() {
        assert_eq!(parse_rect(""), None);
        assert_eq!(parse_rect("1,2,3"), None);
        assert_eq!(parse_rect("1,2,3,4,5"), None);
        assert_eq!(parse_rect("1,2,3,"), None);
        assert_eq!(parse_rect("a,b,c,d"), None);
        assert_eq!(parse_rect("1,,3,4"), None);
        // Rust's f64 parser accepts these spellings; the bridge must not.
        assert_eq!(parse_rect("NaN,0,1,1"), None);
        assert_eq!(parse_rect("inf,0,1,1"), None);
        assert_eq!(parse_rect("1,2,3,-inf"), None);
    }

    #[test]
    fn parse_dpr_accepts_positive_finite() {
        assert_eq!(parse_dpr("1"), Some(1.0));
        assert_eq!(parse_dpr("1.5"), Some(1.5));
        assert_eq!(parse_dpr(" 2.0 "), Some(2.0));
    }

    #[test]
    fn parse_dpr_rejects_bad_values() {
        assert_eq!(parse_dpr("0"), None);
        assert_eq!(parse_dpr("-1"), None);
        assert_eq!(parse_dpr("abc"), None);
        assert_eq!(parse_dpr(""), None);
        assert_eq!(parse_dpr("NaN"), None);
        assert_eq!(parse_dpr("inf"), None);
    }

    #[test]
    fn cursor_packing_roundtrips_without_tearing() {
        let state = SharedState::new();
        assert_eq!(state.cursor(), (0, 0));
        state.set_cursor(-1920, 1080);
        assert_eq!(state.cursor(), (-1920, 1080));
        state.set_cursor(i32::MIN, i32::MAX);
        assert_eq!(state.cursor(), (i32::MIN, i32::MAX));
        state.set_cursor(0, -1);
        assert_eq!(state.cursor(), (0, -1));
    }

    #[test]
    fn default_script_path_finds_project_copy() {
        // The compile-time CARGO_MANIFEST_DIR fallback must locate the repo's kwin/ dir when
        // running from a development checkout (this test's own build).
        let path = default_script_path().expect("project kwin/catcursor-bridge.js must exist");
        assert!(path.is_file());
        assert!(path.ends_with("kwin/catcursor-bridge.js") || path.to_string_lossy().contains("kwin"));
    }

    /// The D-Bus contract with kwin/catcursor-bridge.js is case-sensitive: the script calls
    /// `setCursorPos` / `setOutputGeometry` (lowerCamelCase), while the zbus interface macro
    /// would PascalCase the Rust method names by default. This asserts the introspected
    /// interface exposes exactly the member names and argument types the JS expects.
    #[test]
    fn introspection_matches_the_kwin_script_contract() {
        use zbus::object_server::Interface as _;
        let iface = CatCursorInterface { state: Arc::new(SharedState::new()) };
        let mut xml = String::new();
        iface.introspect_to_writer(&mut xml, 0);

        assert!(
            xml.contains(r#"<interface name="org.catcursor.App">"#),
            "interface name mismatch:\n{xml}"
        );
        assert!(
            xml.contains(r#"<method name="setCursorPos">"#),
            "setCursorPos member missing (case-sensitive contract):\n{xml}"
        );
        assert!(
            xml.contains(r#"<method name="setOutputGeometry">"#),
            "setOutputGeometry member missing (case-sensitive contract):\n{xml}"
        );
        // setCursorPos(x: i32, y: i32) and setOutputGeometry(name, output_rect,
        // work_area_rect, dpr) as four strings.
        assert!(xml.contains(r#"<arg name="x" type="i""#), "{xml}");
        assert!(xml.contains(r#"<arg name="y" type="i""#), "{xml}");
        assert!(xml.contains(r#"<arg name="name" type="s""#), "{xml}");
        assert!(xml.contains(r#"<arg name="dpr" type="s""#), "{xml}");
    }
}
