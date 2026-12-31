# Cat Cursor — Windows & Linux (KDE Plasma Wayland) Edition

[![License: MITNC-1.1](https://img.shields.io/badge/License-MITNC--1.1-red.svg)](https://github.com/the-shop/mitnc/blob/v1.1/LICENSE)

A Rust port of [**wxwxOk/cat-cursor**](https://github.com/wxwxOk/cat-cursor) — the procedural 3D
desktop cat companion originally written in pure Swift for macOS. A procedurally animated cat
(a real-time IK skeleton rendered through an SDF metaball + marching-squares "die-cut sticker"
pipeline — no sprite sheets) chases your mouse cursor across the desktop, reacts to clicks,
scrolling, typing and system volume, and meows.

## 关于原版 / About the original

This project is **not** an original design. Everything it does is based on
[**cat-cursor**](https://github.com/wxwxOk/cat-cursor) by **wxwxOk** — a pure-Swift,
zero-dependency macOS app (~14,000 lines): the procedural 3D rig, the 17 animation clips,
the SDF/marching-squares sticker renderer, the behavior state machine (cursor pursuit,
perching, corner play, typing avoidance), the coat palettes and sound design are all the
upstream author's work. Huge thanks to wxwxOk.

What this repository adds is a **platform port**: a faithful 1:1 Rust translation of the
upstream core (`CatCursorCore` → `crates/catcore`) plus entirely new platform layers for
**Windows** and **Linux (KDE Plasma 6 / Wayland)**, where AppKit/CoreGraphics could not be
reused (layered windows / layer-shell surfaces, global input, tray, audio, settings).

- Upstream (Swift, macOS): <https://github.com/wxwxOk/cat-cursor> — **MIT License**
- This port (Rust, Windows/Linux): **MIT + No Capture (MITNC-1.1)** (see [License](#license))
- The upstream MIT notice is preserved verbatim in [`LICENSE-UPSTREAM`](LICENSE-UPSTREAM).

## Platform implementations

- **Windows 10/11** — layered click-through window (`UpdateLayeredWindow`), global
  low-level hooks, tray icon, Core Audio volume polling, `Ctrl+Alt+P` pause hotkey,
  precise 60 fps pacing (`timeBeginPeriod` + EcoQoS opt-out).
- **Linux / KDE Plasma 6 (Wayland)** — fullscreen `wlr-layer-shell` overlay surfaces
  (supported by KWin since Plasma 5.25), a bundled **KWin script bridge** for global cursor
  position (event-driven `cursorPosChanged` → D-Bus), `evdev` for global clicks/keys,
  PipeWire/PulseAudio volume, KGlobalAccel hotkey, StatusNotifierItem tray.

## Features

- **17 procedural animation clips** — idle, walk, run, sit, lie down, sleep, wake up,
  left/right/both paws, drag, spin & fall, purr & turn, stretch, meow, roll — driven by a
  real-time 3D IK skeleton and rendered as an SDF sticker outline (no sprite sheets).
- **5 coat palettes** — black, orange, tuxedo, snow, tabby — with coat-tuned sound pitch
  across 14 bundled cat mp3 recordings.
- **Desktop physics** — cursor pursuit with walk/run hysteresis and turn banking, click
  paw-swats, dragging, 3-stage scroll roll inertia, system-volume "MEOW!", idle naps with
  wake-up stretch, corner rest and taskbar/dock hopping.
- **Pointer dot** — off / classic dot / laser / **ball of yarn**: the yarn ball *rolls*
  with cursor travel (wound threads rotate) and its loose end is *dragged* behind the ball
  with a two-stage lag, sagging at rest. (Port extension building on the upstream's
  yarn-ball playground concept.)
- **Tray menu**, global pause hotkey (**Ctrl+Alt+P**), JSON settings persistence, and
  Chinese/English UI.

## Project layout

```
crates/catcore     Platform-independent core (faithful 1:1 port of the upstream Swift
                   CatCursorCore): pose/IK skeleton, 17 procedural animations, behavior
                   state machine, SDF renderer (tiny-skia), settings, localization,
                   typing avoidance, corner-play geometry. ~11k lines, 111 unit tests.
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

> Note for this workstation: the local MSVC Build Tools install is incomplete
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
| Tray menu | Everything else: coats, modes, pointer dot, clips, sounds, corner play, quit |

## Performance (Windows, release build)

Steady **60 fps** at ~2.65 ms of work per frame (≈16 % of the 16.7 ms budget):
simulation 2.27 ms + presentation 0.35 ms; ~0.5 % of one CPU core; 13–23 MB working set;
GDI object count stable (no leaks). Enable diagnostics with `CATCURSOR_PERF=1`
(frame/fps report every ~5 s) or `CATCURSOR_TRACE=1` (per-frame phase timings, Windows).

## Development

```bash
cargo check --workspace     # both crates
cargo test -p catcore       # 111 core tests
cargo test -p catcursor     # platform unit tests (pure helpers only)
```

Conventions for porters live in `PORTING.md` (naming, type mappings, the Cocoa Y-up
logical coordinate policy, the caller-established Y-up rendering contract, etc.).

## License

This port is released under the **MIT + No Capture License (`MITNC-1.1`)** —
a source-available, MIT-style permissive license. Commercial use, forks and resale are
**free and unrestricted**, with one conduct-based exclusion: entities that train
general-purpose AI models on public works **and** either (a) impose asymmetric research
restrictions on the public while keeping their own models unrestricted, or (b) VIP-gate
frontier models to select partners, lose the grant (and regain it 30 days after the
conduct stops). See [`LICENSE`](LICENSE) for the full, binding text —
canonical license home: <https://github.com/the-shop/mitnc>.

- `LICENSE` — MITNC-1.1 (c) 2026 Leejhua, covers this Rust port and its platform layers.
- `LICENSE-UPSTREAM` — the original **MIT** license of
  [cat-cursor](https://github.com/wxwxOk/cat-cursor) by **wxwxOk**, preserved verbatim as
  required; the upstream code remains available under its original MIT terms.

Source files carry the identifier `SPDX-License-Identifier: LicenseRef-MITNC-1.1`;
Cargo metadata uses `license-file = "../../LICENSE"` (crates.io does not accept
`LicenseRef-*` in the `license` field).
