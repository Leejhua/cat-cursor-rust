# Linux (KDE Plasma 6 / Wayland) Platform Layer — Research Document

**Project:** cat-cursor (Rust port of the macOS Swift desktop pet)
**Target platform:** Linux, KDE Plasma 6, Wayland session (KWin compositor)
**Research date:** 2026-12-31. All crate versions below were verified directly against the crates.io API on that date; all KWin/KGlobalAccel/portal claims were verified against primary sources (KDE GitLab source code, merge requests, release tags, and the official KWin scripting API documentation), not secondary blog posts. Anything that could not be verified is marked **[UNVERIFIED]**.

---

## 1. Overlay window (transparent, click-through, always-on-top, per monitor)

### 1.1 Does KWin support wlr-layer-shell?

**Yes.** KWin implements `zwlr_layer_shell_v1` (wlr-layer-shell-unstable-v1):

- The implementation file `src/wayland/layershell_v1_interface.cpp` **exists at release tag `v5.25.0` and returns 404 at `v5.24.0`** (verified via the KDE GitLab API), so **KWin has shipped layer-shell support since Plasma 5.25** (June 2022). The original commit ("Implement layer-shell v1 protocol", 2020-09-03) was first contained in tag `v5.24.90`. Secondary sources often say "Plasma 5.27" — that is when the `layer-shell-qt` client library and wider adoption arrived; the compositor-side protocol support is older. **All Plasma 6.x versions support it.**
- Current KWin master (`src/wayland/layershell_v1.cpp`) declares `static const int s_version = 5;` — i.e. KWin implements **protocol version 5** of `zwlr_layer_shell_v1`, including `set_layer` (with `layer_overlay` accepted), `set_exclusive_zone`, `set_margin`, `set_keyboard_interactivity`, and `get_popup` (all verified in source).

This gives us everything the overlay needs: the `overlay` layer (always on top, above fullscreen windows), per-output surfaces, anchoring, and keyboard-interactivity control.

### 1.2 Rust implementation: smithay-client-toolkit

Verified latest versions (crates.io, 2026-12-31):

| Crate | Version | Notes |
|---|---|---|
| `smithay-client-toolkit` | **0.21.1** (2026-07-23) | layer-shell module: `smithay_client_toolkit::shell::wlr_layer` |
| `wayland-client` | **0.31.15** | SCTK 0.21.1 depends on `wayland-client 0.31.14` — cargo unifies to 0.31.15 |
| `wayland-protocols` | **0.32.13** | SCTK 0.21.1 wants 0.32.9, features `client, staging, unstable` |
| `wayland-protocols-wlr` | **0.3.12** | provides `zwlr_layer_shell_v1` bindings; SCTK 0.21.1 wants 0.3.1 |
| `calloop` | **0.14.5** | optional; SCTK default features include `calloop` + `xkbcommon` |

**API (verified against SCTK v0.21.1 source, `src/shell/wlr_layer/mod.rs` and `examples/simple_layer.rs`):**

- `LayerShell::bind(&globals, &qh)` — binds `zwlr_layer_shell_v1` versions `1..=4` (KWin's v5 is backward-compatible).
- `layer_shell.create_layer_surface(&qh, surface, Layer::Overlay, Some("cat-cursor"), output)` — signature: `create_layer_surface<State>(&self, qh, surface: impl Into<Surface>, layer: Layer, namespace: Option<impl Into<String>>, output: Option<&wl_output::WlOutput>) -> LayerSurface`. Pass `Some(&wl_output)` for **per-monitor** surfaces, `None` to let the compositor choose.
- `LayerSurface` methods: `set_size(w, h)`, `set_anchor(Anchor)` (bitflags: `TOP|BOTTOM|LEFT|RIGHT`), `set_margin(t, r, b, l)`, `set_exclusive_zone(i32)`, `set_keyboard_interactivity(KeyboardInteractivity)` (`None` / `OnDemand` / `Exclusive`), `set_layer(Layer)` (`Background`/`Bottom`/`Top`/`Overlay`), `get_popup(&XdgPopup)`, `commit()`, `wl_surface()`.
- `LayerShellHandler` trait: `closed(...)` and `configure(..., configure: LayerSurfaceConfigure, serial)` — `configure.new_size: (u32, u32)` tells you the size the compositor granted (for an anchored fullscreen surface this equals the output size).
- **Breaking changes in 0.21.0** (from CHANGELOG, verified): all `delegate_*!` macros except `delegate_registry!` were replaced by a single `smithay_client_toolkit::delegate_dispatch2!(State)`; `*DataExt` traits were removed (`*Data` types now wrap custom data). Code written for SCTK ≤ 0.20 will not compile against 0.21.

**Rendering into `wl_shm` (ARGB8888)** — verified pattern from the v0.21.1 `simple_layer.rs` example:

```rust
// setup
let shm = Shm::bind(&globals, &qh).expect("wl_shm");
let pool = SlotPool::new(width * height * 4, &shm)?;   // bytes

// per frame (inside CompositorHandler::frame or your own 60 Hz timer):
let (buffer, canvas) = pool
    .create_buffer(width as i32, height as i32, width as i32 * 4, wl_shm::Format::Argb8888)?;
// canvas: &mut [u8], ARGB8888 little-endian, premultiplied alpha.
// ... rasterize the cat into `canvas` (the catcore SDF/marching-squares
//     renderer is a CPU rasterizer — a perfect fit for wl_shm) ...

surface.damage_buffer(0, 0, width as i32, height as i32);      // damage
surface.frame(qh, FrameCallbackData(surface.clone()));          // vsync callback
buffer.attach_to(&surface)?;                                   // attach
layer_surface.commit();                                         // commit
```

Frame pacing: implement `CompositorHandler::frame()` (fired by the compositor, normally at display refresh rate) and redraw there — this gives vsync-aligned ~60 Hz (or 120/144 Hz) animation without a timer thread.

**Click-through (input transparency):** two mechanisms, both standard Wayland and honored by KWin:
1. `layer.set_keyboard_interactivity(KeyboardInteractivity::None)` — the surface never takes keyboard focus.
2. Set an **empty input region** on the `wl_surface` (`compositor.create_region()` with no rectangles added, then `surface.set_input_region(Some(&region))`) — the surface receives no pointer enter/motion/button events at all, so clicks pass through to windows below. (Core protocol semantics; KWin-specific behavior with empty regions on layer surfaces **[UNVERIFIED]** — test on target, but this is the standard mechanism all click-through overlays on wlroots use.)

**Minimal sketch (SCTK 0.21.1):**

```rust
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_registry,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    shell::wlr_layer::{Anchor, KeyboardInteractivity, Layer, LayerShell,
                       LayerShellHandler, LayerSurface, LayerSurfaceConfigure},
    shm::{slot::SlotPool, Shm, ShmHandler},
};
use wayland_client::{globals::registry_queue_init, protocol::{wl_output, wl_shm, wl_surface},
                     Connection, QueueHandle};

let conn = Connection::connect_to_env()?;
let (globals, mut event_queue) = registry_queue_init(&conn)?;
let qh = event_queue.handle();

let compositor = CompositorState::bind(&globals, &qh)?;
let layer_shell = LayerShell::bind(&globals, &qh)?;   // fails on non-layer-shell compositors
let shm = Shm::bind(&globals, &qh)?;
let output_state = OutputState::new(&globals, &qh);

// One surface per monitor:
for output in output_state.outputs() {
    let wl_output = output_state.output_id(output); // map to wl_output::WlOutput
    let surface = compositor.create_surface(&qh);
    let layer = layer_shell.create_layer_surface(
        &qh, surface, Layer::Overlay, Some("cat-cursor"), Some(&wl_output));
    layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    layer.set_exclusive_zone(-1);   // overlay layer: ignore for work-area purposes
    layer.set_size(0, 0);           // 0 + full anchor = compositor fills the output
    layer.commit();                 // initial commit -> compositor sends configure
    // ... store `layer` keyed by output; on LayerShellHandler::configure,
    //     allocate SlotPool for configure.new_size and start drawing.
}

// Empty input region => click-through:
let region = compositor.create_region(&qh);       // no add() calls => empty
layer.wl_surface().set_input_region(Some(&region));

delegate_registry!(App);
impl ProvidesRegistryState for App {
    fn registry(&mut self) -> &mut RegistryState { &mut self.registry_state }
    registry_handlers![OutputState, SeatState];
}
smithay_client_toolkit::delegate_dispatch2!(App);
```

### 1.3 Absolute positioning alternative?

**No.** Wayland has no absolute-positioning protocol, and KWin exposes none (verified: KWin's Wayland globals are layer-shell, xdg-shell, foreign-toplevel, input-method, virtual-keyboard, pointer-constraints, etc. — none allow a client to place itself at arbitrary screen coordinates; xdg-toplevel position is decided by the compositor). For layer surfaces the only positioning inputs are **anchor + margin + size**. This is fine for cat-cursor: make the surface fullscreen per monitor and **draw the cat at the cursor position inside the surface** — no window movement needed, which also eliminates per-frame configure round-trips.

---

## 2. Global cursor position on KDE Wayland

### 2.1 (a) KWin scripting — VERIFIED, recommended primary

Verified against https://develop.kde.org/docs/plasma/kwin/api/ (fetched 2026-12-31) and KWin master source:

- **`workspace.cursorPos`** — read-only `QPoint` property: *"The current position of the cursor."* Implementation (`src/scripting/workspace_wrapper.cpp:148`): `return Cursors::self()->mouse()->pos().toPoint();` — i.e. the **global compositor coordinate space, in logical (device-independent) pixels** — the same space as `workspace.virtualScreenGeometry` and `Output.geometry`. Behavior under fractional scaling (whether values are pre- or post-scale) **[UNVERIFIED]** — test on a fractional-scaling setup.
- **`workspace.cursorPosChanged()` signal** — *"emitted when the cursor position changes"*; source connects it directly to `Cursor::posChanged` (`workspace_wrapper.cpp:60`), so it fires on **every cursor move** (input-event rate, coalesced by KWin's per-frame input processing). This is event-driven — **no polling timer needed**.
- **Timers: NONE.** The scripting API (QJSEngine-based) exposes no `setTimeout`/`setInterval`/`Timer` (grep of the full API doc finds zero matches; claims that `Qt.callLater` works in KWin scripts could not be verified and are likely wrong). Workaround: you don't need one — `cursorPosChanged` is the timer. The Rust app runs its own 60 Hz animation loop and simply reads the latest pushed position.
- **`callDBus(service, path, interface, method, arg..., callback?)`** — async D-Bus call from JS; the callback is optional, so fire-and-forget pushes are possible.
- **`registerShortcut(title, text, keySequence, callback)`** — scripts can register global shortcuts (alternative to §6).
- **Runtime load/unload via D-Bus** (verified in `src/scripting/scripting.h:316-346` and `scripting.cpp:670`): service **`org.kde.KWin`**, path **`/Scripting`**, interface **`org.kde.kwin.Scripting`**:
  - `int loadScript(QString filePath, QString pluginName)` — loads a `.js` file, returns a script id
  - `int loadDeclarativeScript(QString filePath, QString pluginName)`
  - `bool unloadScript(QString pluginName)`
  - `bool isScriptLoaded(QString pluginName)`
  - `void start()`
  - Individual scripts are exported at `/Scripting/Script<N>` with interface `org.kde.kwin.Script` (`stop()`, `run()`).

**Concrete JS bridge sketch** (`kwin/catcursor-bridge.js`, loaded at runtime by the app):

```javascript
// Pushed into the Rust app's D-Bus service (zbus), fire-and-forget.
function pushCursor() {
    var p = workspace.cursorPos;              // QPoint, global logical compositor space
    callDBus("org.catcursor.App", "/org/catcursor/App", "org.catcursor.App",
             "setCursorPos", p.x, p.y);
}
workspace.cursorPosChanged.connect(pushCursor);
pushCursor();                                  // initial position

// Work areas (see §8) — push on start and whenever screens change:
function pushWorkAreas() {
    var areas = [];
    for (var i = 0; i < workspace.screens.length; i++) {
        var out = workspace.screens[i];
        var wa = workspace.clientArea(WorkspaceWrapper.ClientAreaOption.WorkArea,
                                      out, workspace.currentDesktop);
        var g = out.geometry;
        callDBus("org.catcursor.App", "/org/catcursor/App", "org.catcursor.App",
                 "setOutputGeometry", out.name, g.x, g.y, g.width, g.height,
                 wa.x, wa.y, wa.width, wa.height, out.devicePixelRatio);
    }
}
pushWorkAreas();
workspace.screensChanged.connect(pushWorkAreas);
```

Rust side: own the service name `org.catcursor.App` on the session bus (zbus), expose `set_cursor_pos(x: i32, y: i32)` / `set_output_geometry(...)` methods that write into `AtomicI32`/`RwLock` slots; the render loop reads them at 60 Hz. Load the script at startup with `loadScript("/path/to/catcursor-bridge.js", "catcursor-bridge")` and `unloadScript("catcursor-bridge")` on exit. D-Bus can comfortably absorb cursor-move rates (typically 60–250 Hz after KWin's per-frame coalescing); the handler just stores the latest value, so cost is O(1) per call.

### 2.2 (b) libei via the xdg-desktop-portal RemoteDesktop portal

Verified facts:

- **KWin side:** MR `plasma/kwin!5496` "Add a libeis backend" — **merged 2024-04-15** → available since **Plasma 6.1**. No public listening socket; clients must go through the RemoteDesktop portal; a separate EIS context is created per portal session, restricted to the approved device types.
- **Portal side:** MR `plasma/xdg-desktop-portal-kde!279` "Implement RemoteDesktop::ConnectToEIS" — **merged 2024-04-15** → `xdg-desktop-portal-kde` 6.1+. The portal dialog is `src/RemoteDesktopDialog.qml` — the user must approve a system dialog per session (ashpd exposes `PersistMode` for restore/reuse).
- **Rust crates:** `reis` **0.7.1** (2026-07-30, actively maintained) — "Pure Rust implementation of libei/libeis protocol" (github.com/ids1024/reis); API is explicitly unstable. Its own examples pair it with **`ashpd` 0.14.3** (2026-11-21) for the portal side: `ashpd::desktop::remote_desktop::{RemoteDesktop, SelectDevicesOptions, ConnectToEISOptions, DeviceType}` → `connect_to_eis()` returns a `UnixStream` fd → `reis::ei::Context` handshake over it (calloop integration via `reis::calloop`).
- **CRITICAL limitation:** libei/EIS is for **injecting emulated input INTO the compositor** (the reis examples are `type-text-ei.rs`, pointer/keyboard emulation). It does **not** deliver global pointer motion, buttons, or key events *to* the app — it cannot be used to *monitor* the cursor or input. The permission dialog buys you input *injection* (and screencast streams), not observation.

### 2.3 (c) KWin D-Bus method exposing cursor position directly

**None exists.** KWin's main D-Bus interfaces (`src/dbusinterface.h`) are `org.kde.KWin`, `org.kde.kwin.Compositing`, `org.kde.KWin.VirtualDesktopManager`, `org.kde.KWin.Plugins` — grep for `cursor` finds only a comment about the window-picker reticule. Cursor position is only reachable via **KWin scripting** (§2.1).

### 2.4 Recommendation + fallback chain

1. **Primary: KWin script bridge (§2.1)** — zero permissions, no user dialog, event-driven (`cursorPosChanged`), works on every Plasma 6.x. Ship the `.js` inside the app and load/unload it via `org.kde.kwin.Scripting` at runtime.
2. **Fallback if script loading fails** (e.g. scripting disabled by the user/distro): no equivalent exists — degrade gracefully: the cat idles at the last known position (or screen center) and the app shows a hint that the KWin bridge script could not be loaded. libei is **not** a fallback for position (injection-only, §2.2).
3. Do not build on libei/reis for this app's core loop; keep it (ashpd + reis) only if a future feature needs input *injection*.

---

## 3. Global input events (clicks, scroll, key presses) on Wayland

What is feasible, verified:

| Mechanism | Monitor (read) global input? | Notes |
|---|---|---|
| **libei / RemoteDesktop portal** | **No — injection only** | Sends emulated events to the compositor (§2.2). Useless for a passive pet. |
| **InputCapture portal** (`org.freedesktop.portal.InputCapture`) | Technically yes, but **exclusive capture** | Spec capabilities: `KEYBOARD=1`, `POINTER=2`, `TOUCHSCREEN=4`; sessions via `CreateSession2`, pointer **barriers** to release capture. **Implemented in xdg-desktop-portal-kde** — `src/inputcapture.cpp`, `src/inputcapturebarrier.cpp`, `src/inputcapturedialog.cpp`, `src/eiconnection.cpp` exist in the `Plasma/6.6`, `Plasma/6.7`, `Plasma/6.8` release branches (verified via GitLab API, 2026-12-31). **Unsuitable for cat-cursor**: while active it *steals* input from the whole desktop (designed for VMs/remote-desktop viewers), which would break normal use. |
| **KWin scripting** | **No** | The scripting API exposes no key/pointer event signals (only `registerShortcut`, screen edges, window signals). |
| **KWin D-Bus** | **No** | No input-monitoring interface (§2.3). |
| **evdev (`/dev/input/event*`)** | **Yes — the practical answer** | Reading evdev devices works on Wayland because it sits *below* the compositor. Delivers mouse buttons, `REL_WHEEL`/`REL_HWHEEL` scroll, and all key press/release events globally. Pointer motion is **relative only** (absolute position still comes from the KWin script, §2). Requires read permission: user in the `input` group, a udev rule, or `setfacl` on the devices (same approach as input-remapper). Crate: `evdev` **0.13.2** (2025-09-15). |
| **X11 session fallback** | Yes | If the user runs Plasma on X11, raw events via XRecord/XInput2 (`x11rb` **0.14.0**). Not applicable on Wayland. |

**What works / what degrades:**

- **Works out of the box on KDE Wayland:** cursor following (KWin script), tray, global pause hotkey (KGlobalAccel, §6), volume monitoring (§5), audio (§7), overlay rendering (§1).
- **Works with a one-time permission setup:** click/scroll/typing reactions via **evdev** (input group membership). Ship a post-install note or a small setup dialog that checks readability of `/dev/input/event*` and tells the user how to grant access.
- **Degrades without evdev permission:** the cat cannot see clicks/scroll/keys — it still follows the cursor, reacts to volume, and can be paused via hotkey/tray. Detect the permission failure at startup and switch to the degraded behavior set rather than crashing.
- **Impossible on Wayland (any compositor):** passive, permission-free global input monitoring. There is no portal for it; InputCapture is exclusive-capture by design.

---

## 4. Tray icon (StatusNotifierItem on KDE Plasma)

Verified versions: `tray-icon` **0.29.0** (2026-12-23), `ksni` **0.4.0** (2026-12-24), `muda` **0.22.3** (2026-12-17).

### 4.1 `tray-icon` (tauri-apps) — cross-platform, but check the Linux backend

From the v0.29.0 `Cargo.toml` (verified):

```toml
[features]
default = ["libappindicator"]                 # <-- GTK C library!
libappindicator = ["dep:dirs", "dep:libappindicator", "muda-gtk3"]
ksni = ["dep:ksni", "muda-snapshot"]           # <-- pure Rust
# ...
[target.'cfg(target_os = "linux")'.dependencies]
libappindicator = { version = "0.10", optional = true }   # links C libappindicator + GTK3
ksni = { version = "0.3.9", default-features = false,
         features = ["async-io", "blocking"], optional = true }
```

- **Default features on Linux pull in GTK** (via the `libappindicator` C library and `muda/gtk3`). For a lightweight always-on-top pet that is undesirable.
- **Pure-Rust mode exists:** `tray-icon = { version = "0.29", default-features = false, features = ["ksni"] }` — uses `ksni` (D-Bus StatusNotifierItem, no GTK) plus `muda`'s `snapshot` feature (menus without a GTK event loop). Note tray-icon pins `ksni 0.3.9` while crates.io latest is 0.4.0.
- Builder API (verified in `src/lib.rs`): `TrayIconBuilder::new().with_id(..).with_menu(Box<dyn ContextMenu>).with_icon(Icon).with_tooltip(..).with_menu_on_left_click(bool).build()?`; `TrayIcon` offers `set_icon`, `set_tooltip`, etc.; events arrive as `TrayIconEvent` (click/rect) via its channel.
- Advantage: **one API across Windows/macOS/Linux** — valuable because this repo ports to Windows too.

### 4.2 `ksni` — Linux-native, pure Rust

`ksni` 0.4.0 (github.com/iovxw/ksni): "A Rust implementation of the KDE/freedesktop StatusNotifierItem specification", built on zbus. You implement the `ksni::Tray` trait and call `spawn()` (verified from README):

```rust
use ksni::TrayMethods;

struct CatTray { paused: bool }

impl ksni::Tray for CatTray {
    fn id(&self) -> String { "org.catcursor.App".into() }
    fn icon_name(&self) -> String { "cat-cursor-symbolic".into() } // themed icon
    fn title(&self) -> String { "Cat Cursor".into() }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        vec![
            CheckmarkItem {
                label: "Paused".into(),
                checked: self.paused,
                select: Box::new(|this: &mut Self, _| { this.paused = !this.paused; }),
                ..Default::default()
            }.into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit".into(),
                select: Box::new(|_, _| std::process::exit(0)),
                ..Default::default()
            }.into(),
        ]
    }
}

fn main() {
    let tray = CatTray { paused: false };
    let handle = tray.spawn();   // blocking spawn (own thread); spawn_into() for async
    // ... run app; handle.update() after state changes to refresh the menu ...
}
```

Menus support `StandardItem`, `SubMenu`, `CheckmarkItem`, `RadioGroup`, `Separator` with closures — a good match for the Swift original's `NSMenu`-style tray menu. No GTK, no external event loop required for the blocking spawn.

### 4.3 Recommendation

**Use `tray-icon` 0.29 with `default-features = false, features = ["ksni"]`** — pure Rust on Linux (no GTK), identical API on the Windows port, menus via `muda` 0.22. If the Linux build ever diverges into a Linux-only binary, `ksni` 0.4 directly is the simpler, more idiomatic SNI API (native checkmarks/radio groups, `handle.update()` to refresh). Either way: **avoid tray-icon's default `libappindicator` feature on Linux** (GTK dependency).

---

## 5. Volume monitoring (default sink volume + mute)

Verified versions: `libpulse-binding` **2.30.1** (2025-04-19), `pipewire` **0.10.1** (2026-08-19).

| Option | Assessment |
|---|---|
| **`libpulse-binding` 2.30.1** | Safe Rust bindings over `libpulse` (`libpulse-sys`). On Plasma 6, PipeWire runs the `pipewire-pulse` compatibility daemon, so libpulse clients work unchanged — this is the standard, robust route. Event-driven: connect, `introspect()`, `subscribe()` to sink/server events, `get_server_info()` → default sink name, `get_sink_info_by_name()` → `volume` (`CVolume`) + `mute`. Uses its own threaded mainloop — no integration with the Wayland event loop needed. |
| **`pipewire` crate 0.10.1** | Official Rust bindings for the **native** PipeWire API (pipewire-rs/Smithay). Powerful but far more complex (registry, objects, properties, param events, session manager); overkill for reading one sink's volume. |
| **`pactl` subprocess polling** | `pactl get-sink-volume @DEFAULT_SINK@` / `pactl get-sink-mute @DEFAULT_SINK@` every 250–500 ms. Zero dependencies, works with both PulseAudio and PipeWire-pulse, trivially robust; costs ~2–8 short-lived processes per second and requires parsing human-readable output (locale-dependent — set `LC_ALL=C`). |

**Recommendation:** `libpulse-binding` with an event subscription as primary (clean, efficient, no polling), with **`pactl` polling at ~4 Hz as the zero-dependency fallback** if libpulse is unavailable at runtime. For the app's actual needs (~2–4 Hz updates of one value), even the fallback is perfectly adequate.

Sketch (libpulse-binding):

```rust
use libpulse_binding as pulse;
use pulse::context::Context;
use pulse::mainloop::threaded::Mainloop;

let mut ml = Mainloop::new().expect("mainloop");
let mut ctx = Context::new(&ml).expect("context");
ctx.connect(None, pulse::context::FlagSet::NOFLAGS, None)?;
ml.lock();
ml.start()?;
// wait for Ready, then:
let introspector = ctx.introspect();
let server_info = introspector.get_server_info(|info| {
    let default_sink = info.default_sink_name().map(str::to_owned);
    // store; then get_sink_info_by_name(default_sink, |sink| {
    //     let vol = sink.volume.0[0] as f32 / pulse::volume::NORMAL as f32;
    //     let muted = sink.mute;
    // }) and subscribe() to SinkInput/Sink/Server events for changes.
});
```

(Exact closure signatures per docs.rs `libpulse-binding 2.30.1` — the docs.rs page for this version is live; verify field names while implementing.)

---

## 6. Global hotkey on KDE Wayland (KGlobalAccel D-Bus)

Verified against the source of `plasma/kglobalacceld` (master, fetched 2026-12-31). On Wayland this is **the** supported way to get a global hotkey: KWin routes key events to `kglobalacceld`, which matches registered shortcuts and emits D-Bus signals.

**Service `org.kde.kglobalaccel`, path `/kglobalaccel`, interface `org.kde.KGlobalAccel`** (`src/kglobalacceld.h`):

- `QDBusObjectPath getComponent(QString componentUnique)` → returns `/component/<componentUnique>`
- `QSet<QKeySequence> setShortcutKeys(QStringList actionId, QSet<QKeySequence> keys, uint flags)` — register/update a shortcut (`actionId` = `[componentUnique, shortcutUnique]`)
- `void doRegister(QStringList actionId)` — activate registration; `void setInactive(QStringList actionId)` — deactivate on shutdown
- `bool isGlobalShortcutAvailable(int key, QString component)` / `bool globalShortcutAvailable(QKeySequence key, QString component)` — conflict pre-check
- `QSet<QKeySequence> shortcutKeys(QStringList actionId)` — read current binding
- (Deprecated since 5.90 but still present: `setShortcut(actionId, QList<int> keys, uint flags)` with raw Qt key codes.)

**Component object at `/component/<name>`, interface `org.kde.kglobalaccel.Component`** (`src/component.h`):

- Properties: `friendlyName`, `uniqueName`
- Methods: `shortcutNames(context)`, `allShortcutInfos(context)`, `invokeShortcut(name, context)`, `isActive()`, `cleanUp()`
- **Signals:** `pressed(QString actionId, QVariantMap options)`, `repeated(...)`, `released(...)`, and `globalShortcutPressed(QString componentUnique, QString shortcutUnique, qlonglong timestamp)` (+ `globalShortcutRepeated`/`globalShortcutReleased`).

**Sketch (zbus 6.11.1, blocking):**

```rust
let conn = zbus::blocking::Connection::session()?;
// 1. get/create our component
let kga = zbus::blocking::Proxy::new(&conn, "org.kde.kglobalaccel",
    "/kglobalaccel", "org.kde.KGlobalAccel")?;
let comp_path: zbus::zvariant::OwnedObjectPath =
    kga.call("getComponent", &("org.catcursor.App",))?;
// 2. register the pause shortcut (actionId = [component, shortcut])
let action = vec!["org.catcursor.App".to_string(), "pause".to_string()];
let keys = vec!["Meta+Shift+P".to_string()];   // QKeySequence as string [UNVERIFIED: exact D-Bus signature of QSet<QKeySequence> — introspect with `qdbus org.kde.kglobalaccel /kglobalaccel` on target]
kga.call::<_, _, ()>("setShortcutKeys", &(action.clone(), keys, 0u32))?;
kga.call::<_, _, ()>("doRegister", &(action,))?;
// 3. subscribe to the pressed signal on the component path
let comp = zbus::blocking::Proxy::new(&conn, "org.kde.kglobalaccel",
    comp_path.as_str(), "org.kde.kglobalaccel.Component")?;
let mut stream = comp.receive_signal("pressed")?;
for msg in stream {
    let (action_id, _options): (String, std::collections::HashMap<String, zbus::zvariant::Value>) = msg.body().deserialize()?;
    if action_id.ends_with("pause") { toggle_pause(); }
}
```

**Limitations (honest):**
- The user can see and **rebind** the shortcut in *System Settings → Shortcuts*; conflicts with other apps' shortcuts are resolved through KDE's conflict dialog (the user chooses which app keeps the key). Pre-check with `isGlobalShortcutAvailable`.
- The shortcut is only active while the app has registered it (`doRegister`) and `kglobalacceld` is running; call `setInactive`/`cleanUp` on exit.
- No per-app approval dialog is needed for your **own** component's shortcuts; `setForeignShortcut*` (changing *another* app's shortcuts) is the privileged path — don't use it.
- Historical caveat: some older versions expected the app to own a D-Bus service name matching `componentUnique` for delivery **[UNVERIFIED for current Plasma 6]** — owning `org.catcursor.App` on the session bus anyway (we already do for §2) satisfies this if it still applies.
- The exact D-Bus marshalling of `QSet<QKeySequence>` (string vs. int list) **[UNVERIFIED]** — introspect on the target system; the deprecated `setShortcut(..., QList<int>, ...)` with Qt key codes is the fallback.
- Alternative without any D-Bus: `workspace.registerShortcut(title, text, keySequence, callback)` inside the KWin bridge script (§2.1) — verified to exist in the scripting API.

---

## 7. Audio playback with per-play pitch shift and looping

Verified versions: `rodio` **0.23.0** (2026-10-11), `kira` **0.12.6** (2026-10-28), `symphonia` **0.6.1**, `minimp3` **0.6.1**.

### 7.1 rodio 0.23.0 — verified API

- **Features** (from v0.23.0 `Cargo.toml`): `default = ["playback", "recording", "flac", "mp3", "mp4", "vorbis", "wav", "dither"]`; `playback = ["dep:cpal"]`; `mp3 = ["symphonia-mp3"]` (mp3 decoding via **symphonia**; a `minimp3` backend also exists as an alternative feature). So **`rodio = "0.23"` plays mp3 out of the box**.
- **Pitch shift:** `Source::speed(self, ratio: f32) -> Speed<Self>` (`src/source/mod.rs:564`) — doc comment verified: *"Increasing the speed will increase the pitch by the same factor… If you set the speed to 2 the frequency will double raising the pitch."* This is resampling: pitch **and** duration scale together (fine for short cues; matches a classic "playback rate" pitch shift). There is no time-stretch/pitch-preserving mode in rodio.
- **Looping:** `Source::repeat_infinite(self) -> Repeat<Self>` (`:251`) — for the looping purr.
- **Playback API (new in 0.2x, verified in `src/player.rs` / `src/stream.rs` / `src/mixer.rs`):** `Player::new() -> (Player, SourcesQueueOutput)`, `Player::connect_new(&Mixer)`, `player.append(source)`, `player.set_speed(f32)` (**live** speed/pitch change on a playing sound), `set_volume`, `play/pause/stop/skip_one`, `sleep_until_end`, `try_seek`. Output side: `MixerDeviceSink::open_default_sink()?` → `.mixer()`, or `mixer::mixer(channels, sample_rate) -> (Mixer, MixerSource)`. Decoding: `Decoder::new(BufReader<File>)` (symphonia backend handles mp3).

```rust
// one-time setup
let sink = rodio::stream::MixerDeviceSink::open_default_sink()?;
let mixer = sink.mixer().clone();
let player = rodio::Player::connect_new(&mixer);

// decode each of the ~14 cues once, keep as SamplesBuffer for instant replay:
let purr: rodio::buffer::SamplesBuffer = {
    let file = std::fs::File::open("resources/purr.mp3")?;
    rodio::Decoder::new(std::io::BufReader::new(file))?
        .record()   // Source::record() -> SamplesBuffer
};

// per play, with per-coat pitch:
let pitch = 1.15f32;                       // e.g. scaled per coat
player.append(purr.clone().speed(pitch));   // one-shot cue, pitched
// looping purr:
player.append(purr.clone().speed(pitch).repeat_infinite());
// live pitch change while playing:
player.set_speed(0.9);
```

### 7.2 kira 0.12.6

Game-oriented, async (needs a runtime). Verified: `StaticSoundHandle::set_playback_rate(rate, tween)` accepts `f64`, `Semitones(-2.0)`, or `Value::FromModulator` — musical pitch control **with tweening** (nicer for smooth pitch glides than rodio's instant resample). Looping via sound settings. More machinery than this app needs.

### 7.3 Recommendation

**rodio 0.23.0.** Simplest sync API, mp3 in default features, per-play pitch via `.speed(coat_pitch)` at append time (or `Player::set_speed` live), looping via `.repeat_infinite()` for the purr, and `Decoder::record()` to pre-decode the ~14 short cues into `SamplesBuffer`s for gapless instant replay. Note the resampling caveat: pitch shifts also change cue duration (acceptable for short effects; if a pitch-preserving time-stretch is ever needed, that would require a different DSP crate — not rodio/kira).

---

## 8. Work area / panel geometry (for "corner rest" mode)

Verified via the KWin scripting API docs + source:

- **`workspace.clientArea(ClientAreaOption option, KWin::Output *output, KWin::VirtualDesktop *desktop) -> QRectF`** — doc: *"Returns the geometry a Client can use with the specified option. This method should be preferred over other methods providing screen sizes."* (There is also an overload taking a `KWin::Window`.)
- **`ClientAreaOption` enum:** `PlacementArea`, `MovementArea`, `MaximizeArea`, `MaximizeFullArea`, `FullScreenArea`, **`WorkArea`**, `FullArea`, `ScreenArea`. **`WorkArea` = the output geometry minus panel/struts exclusive zones** — exactly what "the screen area not covered by the taskbar" means.
- **`workspace.screens`** → `KWin::Output` objects with read-only properties **`geometry: QRect`, `devicePixelRatio: qreal`, `name`, `manufacturer`, `model`, `serialNumber`**, and signals `geometryChanged()`, `scaleChanged()`; `workspace.screensChanged()` when outputs are added/removed; `workspace.screenAt(QPointF)` maps a point to an output; `workspace.currentDesktop` for the desktop argument.
- **Panel rectangles themselves are not directly exposed**: plasmashell's D-Bus (`org.kde.PlasmaShell`) does not document panel geometry, and panels (layer-shell surfaces owned by plasmashell) are not guaranteed to appear in `workspace.windows` **[UNVERIFIED]**. You don't need them: the **difference between `Output.geometry` and `clientArea(WorkArea, ...)`** tells you which edge(s) the panel occupies and how thick it is — e.g. if `workArea.y > output.y`, there's a top panel of height `workArea.y - output.y`.

**Approach for corner-rest mode:** extend the KWin bridge script (§2.1) to push, per output: `name, output geometry, work-area rect, devicePixelRatio` via `callDBus` on startup and on `screensChanged`/`geometryChanged`. The Rust app computes the rest corner as the corner of the **work area** adjacent to the panel edge (e.g. bottom panel → cat sits at `(workArea.right - catWidth, workArea.bottom - catHeight)` in global logical coordinates), then draws the cat at that position inside the fullscreen overlay surface. All coordinates are in the same global logical space as `cursorPos`, so no conversion is needed (modulo the fractional-scaling caveat in §2.1).

---

## Recommended architecture

**Platform layer for `crates/catcursor` on Linux/KDE Plasma 6 (Wayland):**

1. **Overlay rendering** — `smithay-client-toolkit` 0.21.1 `shell::wlr_layer`: one `LayerSurface` per monitor on `Layer::Overlay`, full-output anchor, `KeyboardInteractivity::None`, empty input region (click-through), `wl_shm` ARGB8888 `SlotPool` double buffer, redraw driven by `CompositorHandler::frame` (vsync). The catcore CPU rasterizer draws the cat at the latest cursor position inside the fullscreen surface — no window movement, no absolute positioning needed. Fallback on non-KWin/no-layer-shell compositors: refuse to start with a clear error (layer-shell is required).
2. **Cursor position + work areas** — bundled KWin script (`kwin/catcursor-bridge.js`) loaded/unloaded at runtime via `org.kde.KWin` `/Scripting` `org.kde.kwin.Scripting.loadScript/unloadScript`; it pushes `workspace.cursorPos` on every `cursorPosChanged` and per-output `clientArea(WorkArea)` + `Output.geometry` via async `callDBus` into the app's own zbus service `org.catcursor.App` (methods write to atomics; the 60 Hz render loop reads them). No timers exist in KWin scripting — none are needed. Degraded mode if the script can't be loaded: cat idles at last known position.
3. **Global input events** — dedicated thread reading `/dev/input/event*` via `evdev` 0.13.2 (mouse buttons, wheel, keys) for click/scroll/typing reactions; requires `input` group membership (check at startup, show setup hint if missing, degrade gracefully). Absolute cursor position always comes from the KWin script, never from evdev (relative only). libei/reis is **not** used (injection-only); the InputCapture portal is **not** used (exclusive capture would break the desktop).
4. **Tray** — `tray-icon` 0.29.0 with `default-features = false, features = ["ksni"]` (pure-Rust SNI on Linux, no GTK; same API as the Windows build) + `muda` 0.22.3 menus. Linux-only alternative: `ksni` 0.4.0 directly.
5. **Volume** — `libpulse-binding` 2.30.1 event subscription on the default sink (works over PipeWire's `pipewire-pulse`); fallback: poll `pactl get-sink-volume/-mute @DEFAULT_SINK@` at ~4 Hz with `LC_ALL=C`.
6. **Global pause hotkey** — KGlobalAccel D-Bus via `zbus` 6.11.1: `getComponent("org.catcursor.App")` → `setShortcutKeys(["org.catcursor.App","pause"], {"Meta+Shift+P"}, 0)` → `doRegister` → subscribe to the component's `pressed` signal. User-rebindable in System Settings; handle conflicts via `isGlobalShortcutAvailable`.
7. **Audio** — `rodio` 0.23.0 (default features incl. mp3/symphonia + cpal playback): pre-decode the ~14 mp3 cues to `SamplesBuffer`s, per-play pitch via `.speed(coat_pitch)`, looping purr via `.repeat_infinite()`, live pitch via `Player::set_speed`.
8. **Process structure** — main thread runs the calloop/SCTK Wayland event loop + 60 Hz render; separate threads for evdev, libpulse mainloop, zbus blocking calls, and rodio's `MixerDeviceSink`; state shared via atomics/`RwLock`, mirroring the Windows platform layer's structure so `catcore` stays platform-agnostic.

**Cargo.toml dependency snippet (all versions verified on crates.io, 2026-12-31):**

```toml
[dependencies]
# --- Overlay window (KWin layer-shell) ---
smithay-client-toolkit = "0.21.1"            # shell::wlr_layer, shm SlotPool
wayland-client = "0.31.15"
wayland-protocols = { version = "0.32.13", features = ["client", "staging", "unstable"] }
wayland-protocols-wlr = { version = "0.3.12", features = ["client"] }
calloop = "0.14.5"                            # event loop (SCTK default feature)

# --- D-Bus: KWin script bridge, KGlobalAccel hotkey ---
zbus = "6.11.1"

# --- Tray icon (pure-Rust SNI backend on Linux, no GTK) ---
tray-icon = { version = "0.29.0", default-features = false, features = ["ksni"] }
muda = "0.22.3"
# Linux-only alternative instead of tray-icon: ksni = "0.4.0"

# --- Audio: mp3 cues, per-play pitch, looping ---
rodio = "0.23.0"                              # default features: playback (cpal) + mp3 (symphonia)

# --- Volume monitoring (PulseAudio / PipeWire-pulse) ---
libpulse-binding = "2.30.1"

# --- Global input events (clicks/scroll/keys) via evdev ---
evdev = "0.13.2"

# --- Optional, NOT used for monitoring (input injection only) ---
# ashpd = "0.14.3"                            # xdg-desktop-portal client (RemoteDesktop ConnectToEIS)
# reis = "0.7.1"                              # pure-Rust libei
# X11 session fallback only:
# x11rb = "0.14.0"
```

---

### Verification log (primary sources, all fetched 2026-12-31)

- crates.io API (`/api/v1/crates/<name>`) for every version listed above.
- KWin git (invent.kde.org/plasma/kwin): `src/wayland/layershell_v1.cpp` (`s_version = 5`), file-existence checks across tags `v5.20.0`–`v6.0.0` (layer-shell present from `v5.25.0`), tag-containment of commit `f8dd1c61` (first tag `v5.24.90`), `src/scripting/scripting.h/.cpp` (Scripting D-Bus API, `/Scripting` registration), `src/scripting/workspace_wrapper.cpp` (`cursorPos`, `cursorPosChanged`), `src/dbusinterface.h` (no cursor D-Bus method), MR `!5496` (libeis backend, merged 2024-04-15).
- KWin scripting API docs: https://develop.kde.org/docs/plasma/kwin/api/ (`cursorPos`, `cursorPosChanged`, `callDBus`, `registerShortcut`, `clientArea` + `ClientAreaOption`, `Output` properties, no timer API).
- xdg-desktop-portal-kde git: MR `!279` (ConnectToEIS, merged 2024-04-15), `src/inputcapture.cpp`/`src/eiconnection.cpp` presence in `Plasma/6.6`–`Plasma/6.8` branches; InputCapture spec at flatpak.github.io/xdg-desktop-portal.
- kglobalacceld git (invent.kde.org/plasma/kglobalacceld): `src/kglobalacceld.h`, `src/component.h`, `src/component.cpp` (D-Bus methods/signals quoted in §6).
- smithay-client-toolkit v0.21.1 tag: `Cargo.toml`, `CHANGELOG.md`, `src/shell/wlr_layer/mod.rs`, `examples/simple_layer.rs`.
- tray-icon dev branch (0.29.0) `Cargo.toml` + `src/lib.rs`; ksni master `README.md`; rodio v0.23.0 `Cargo.toml`, `src/source/mod.rs`, `src/player.rs`, `src/stream.rs`, `src/mixer.rs`; kira v0.12.6 `src/sound/static_sound/handle.rs`; reis master `README.md` + `examples/type-text-ei.rs`.
- docs.rs pages confirmed live (HTTP 200) for: libpulse-binding 2.30.1, zbus 6.11.1, tray-icon 0.29.0, ksni 0.4.0, reis 0.7.1, rodio 0.23.0, kira 0.12.6, smithay-client-toolkit 0.21.1, wayland-client 0.31.15, pipewire 0.10.1.

**Known [UNVERIFIED] items:** fractional-scaling semantics of `cursorPos`; KWin's handling of empty input regions on layer surfaces (standard semantics, expected to work); exact D-Bus marshalling of `QSet<QKeySequence>` in `setShortcutKeys`; whether current kglobalacceld requires the app to own a D-Bus name matching its component unique name; plasmashell D-Bus panel geometry exposure; libpulse-binding closure signatures (docs.rs page live, verify while implementing); tray-icon `ksni`-feature event-loop/threading details.
