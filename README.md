# Cat Cursor — Windows & Linux (KDE Plasma Wayland) Edition

A Rust port of [wxwxOk/cat-cursor](https://github.com/wxwxOk/cat-cursor) — the procedural 3D
desktop cat companion originally written in pure Swift for macOS. A procedurally animated cat
(a real-time IK skeleton rendered through an SDF metaball + marching-squares "die-cut sticker"
pipeline — no sprite sheets) chases your mouse cursor across the desktop, reacts to clicks,
scrolling, typing and system volume, and meows.

- **Windows 10/11** — layered click-through window (`UpdateLayeredWindow`), global
  low-level hooks, tray icon, Core Audio volume polling, `Ctrl+Alt+P` pause hotkey.
- **Linux / KDE Plasma 6 (Wayland)** — fullscreen `wlr-layer-shell` overlay surfaces
  (supported by KWin since Plasma 5.25), a bundled **KWin script bridge** for global cursor
  position (event-driven `cursorPosChanged` → D-Bus), `evdev` for global clicks/keys,
  PipeWire/PulseAudio volume, KGlobalAccel hotkey, StatusNotifierItem tray.

> **Status: active development.** The entire core (~14k lines of Swift) is ported and
> unit-tested (111 core tests + platform tests). The Windows platform layer is complete and
> builds; the Linux/Wayland platform layer is being integrated. See `PORTING.md` for the
> module-by-module status.

## Project layout

```
crates/catcore     Platform-independent core (faithful 1:1 port of the Swift CatCursorCore):
                   pose/IK skeleton, 17 procedural animations, behavior state machine,
                   SDF renderer (tiny-skia), settings, localization, typing-avoidance,
                   corner-play geometry. ~11k lines, 111 unit tests.
crates/catcursor   The binary: app glue (60 Hz frame loop), sound engine (rodio, 14
                   embedded mp3 cues with per-coat pitch), settings persistence, and the
                   per-OS platform layers under src/platform/{windows,linux}/.
kwin/              catcursor-bridge.js — KWin script loaded at runtime by the Linux build
                   to push global cursor position + output geometry over D-Bus.
docs/              Platform research documents (verified crate versions + API sketches).
PORTING.md         Porting conventions, module map and progress tracker.
```

## Building

### Windows

```bash
cargo build --release -p catcursor
# binary: target/release/catcursor.exe
```

> Note for this specific workstation: the local MSVC Build Tools install is incomplete
> (missing desktop `msvcrt.lib`), so the project directory has a scoped rustup override to
> the `stable-x86_64-pc-windows-gnu` toolchain with `rust-lld` self-contained linking
> (`.cargo/config.toml`). On a normal machine with a complete MSVC install, remove the
> override (`rustup override unset`) and `.cargo/config.toml` to build with MSVC.

Run `catcursor.exe`. The cat appears immediately; a tray icon provides pause, coat
(5), follow mode, pointer dot style, sound toggles, clip triggering, corner activities and
quit. Settings persist to `%APPDATA%\catcursor\settings.json`.

### Linux (KDE Plasma 6, Wayland)

Prerequisites (Debian/Ubuntu names):

```bash
sudo apt install libwayland-dev libxkbcommon-dev libasound2-dev libpulse-dev pkg-config build-essential
# Global click/key reactions need read access to /dev/input:
sudo usermod -aG input $USER   # then re-login
```

```bash
cargo build --release -p catcursor
./target/release/catcursor
```

The app loads `kwin/catcursor-bridge.js` into KWin at runtime (via
`org.kde.KWin /Scripting loadScript`) and unloads it on exit — no manual installation.
If the script cannot be loaded, the cat idles at its last known position (Wayland offers
no other global cursor source). Settings persist to `~/.config/catcursor/settings.json`.

**Wayland limitations (protocol-level, not bugs):**
- Global cursor position comes from the KWin script bridge; without it there is no fallback.
- Global clicks/keys come from `evdev` (`/dev/input`, requires `input` group). libei is
  input-*injection* only and cannot be used for monitoring.
- The overlay is a fullscreen layer-shell surface per monitor (KWin has no
  absolute-positioning protocol); the cat is drawn at the cursor position inside it.

## Controls

| Input | Cat behavior |
|---|---|
| Move mouse | Walk / run after the cursor (with turn banking) |
| Left click | Paw swat / pounce |
| Left drag | Drag the cat around |
| Right / middle click | Purr & turn / spin |
| Scroll | 3-stage roll with inertia |
| System volume change | "MEOW!" (pitch by loudness) |
| Typing (where observable) | Typing avoidance — perches outside the input box |
| `Ctrl+Alt+P` (Win) / KGlobalAccel (Linux) | Pause / resume |
| Tray menu | Everything else: coats, modes, clips, sounds, corner play, quit |

## Development

```bash
cargo check --workspace     # both crates
cargo test -p catcore       # 111 core tests
cargo test -p catcursor     # platform unit tests (pure helpers only)
```

Conventions for porters live in `PORTING.md` (naming, type mappings, the Cocoa Y-up
logical coordinate policy, the caller-established Y-up rendering contract, etc.).
