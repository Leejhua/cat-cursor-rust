# Cat Cursor — Windows Platform Layer Research

**Date:** 2026-12-31 · **Scope:** Windows platform layer of `crates/catcursor` (overlay window, global input, tray, volume, hotkey, audio, DPI/work-area, frame positioning)
**Companion docs:** `PORTING.md` (porting conventions, frozen core interfaces), `docs/research-linux-wayland.md` (planned)

## Verification methodology

Every crate version below was verified on **2026-12-31** against the crates.io REST API (`/api/v1/crates/<name>` → `max_version`), and every windows-rs API path/signature was verified by **downloading the actual crate sources** from `static.crates.io` and grepping the generated bindings (`windows-0.101.0`, `windows-core-0.101.0`, `windows-strings-0.101.0`, `windows-result-0.101.0`, `rodio-0.23.0`, `tray-icon-0.29.0`, `muda-0.22.3`, `kira-0.12.6`). Behavioral claims were cross-checked against Microsoft Learn docs. Anything not verified is marked **[UNVERIFIED]**.

### Verified crate versions (2026-12-31)

| Crate | Version | Verified via | Notes |
|---|---|---|---|
| `windows` / `windows-core` | **0.101.0** | crates.io API + source | `windows::core` = re-export of `windows_core` |
| `windows-strings` | 0.101.0 | source | hosts `w!`/`s!`/`h!` macros, re-exported via `windows::core` |
| `tray-icon` | **0.29.0** | crates.io API + source | re-exports `muda` as `tray_icon::menu` |
| `muda` | **0.22.3** | crates.io API + source | menus; used by tray-icon |
| `rodio` | **0.23.0** | crates.io API + source | rust-version 1.87; **new API** (see §6) |
| `kira` | **0.12.6** | crates.io API + source | alternative audio engine |
| `cpal` | 0.18.2 | crates.io API | rodio's backend |
| `tiny-skia` | 0.11.4 | repo `Cargo.lock` | already used by `catcore::canvas::CatCanvas` |

> **Correction to the task brief:** `UpdateLayeredWindow` is **not** in `Win32::Graphics::Gdi` — in windows 0.101.0 it lives in **`Win32::UI::WindowsAndMessaging`** (it is declared in `winuser.h`). The `Graphics/Gdi/fn.UpdateLayeredWindow.html` docs URL returns 404. `CreateDIBSection`, `CreateCompatibleDC`, `BLENDFUNCTION`, `GetDC`, `ReleaseDC`, `MonitorFromPoint`, `GetMonitorInfoW` **are** in `Win32::Graphics::Gdi`. Feature flags for both modules are required.

---

## 1. Overlay window — borderless, per-pixel-alpha, click-through, always-on-top

### 1.1 Verified API paths (windows 0.101.0)

| Item | Path | Verified signature (abridged) |
|---|---|---|
| `UpdateLayeredWindow` | `windows::Win32::UI::WindowsAndMessaging` | `unsafe fn(hwnd: HWND, hdcdst: Option<HDC>, pptdst: Option<*const POINT>, psize: Option<*const SIZE>, hdcsrc: Option<HDC>, pptsrc: Option<*const POINT>, crkey: COLORREF, pblend: Option<*const BLENDFUNCTION>, dwflags: UPDATE_LAYERED_WINDOW_FLAGS) -> Result<()>` |
| `CreateDIBSection` | `Win32::Graphics::Gdi` | `unsafe fn(hdc: Option<HDC>, pbmi: *const BITMAPINFO, usage: DIB_USAGE, ppvbits: *mut *mut c_void, hsection: Option<HANDLE>, offset: u32) -> Result<HBITMAP>` |
| `CreateCompatibleDC` | `Win32::Graphics::Gdi` | `unsafe fn(hdc: Option<HDC>) -> HDC` (returns `HDC` directly, not `Result`) |
| `GetDC` / `ReleaseDC` | `Win32::Graphics::Gdi` | `GetDC(Option<HWND>) -> HDC`; `ReleaseDC(Option<HWND>, HDC) -> i32` |
| `SelectObject` / `DeleteObject` / `DeleteDC` | `Win32::Graphics::Gdi` | `SelectObject(HDC, HGDIOBJ) -> HGDIOBJ`; `impl From<HBITMAP> for HGDIOBJ` exists → `hbm.into()` |
| `BLENDFUNCTION` | `Win32::Graphics::Gdi` | `{ BlendOp: u8, BlendFlags: u8, SourceConstantAlpha: u8, AlphaFormat: u8 }` |
| `AC_SRC_OVER` / `AC_SRC_ALPHA` | `Win32::Graphics::Gdi` | `pub const AC_SRC_OVER: u32 = 0; pub const AC_SRC_ALPHA: u32 = 1` — **u32 constants, cast to u8** for the struct fields |
| `ULW_ALPHA` etc. | `Win32::UI::WindowsAndMessaging` | `ULW_COLORKEY=1, ULW_ALPHA=2, ULW_OPAQUE=4, ULW_EX_NORESIZE=8` (`UPDATE_LAYERED_WINDOW_FLAGS`) |
| `BITMAPINFOHEADER` | `Win32::Graphics::Gdi` | `{ biSize: u32, biWidth: i32, biHeight: i32, biPlanes: u16, biBitCount: u16, biCompression: u32, … }`; `BI_RGB=0`, `DIB_RGB_COLORS=0` |
| `CreateWindowExW` | `Win32::UI::WindowsAndMessaging` | `(WINDOW_EX_STYLE, class: Param<PCWSTR>, name: Param<PCWSTR>, WINDOW_STYLE, x, y, w, h: i32, Option<HWND>, Option<HMENU>, Option<HINSTANCE>, Option<*const c_void>) -> Result<HWND>` |
| `RegisterClassW` / `WNDCLASSW` | `Win32::UI::WindowsAndMessaging` | `WNDCLASSW { style: WNDCLASS_STYLES, lpfnWndProc: WNDPROC, cbClsExtra, cbWndExtra, hInstance, hIcon, hCursor, hbrBackground: HBRUSH, lpszMenuName: PCWSTR, lpszClassName: PCWSTR }`; `CS_HREDRAW=2, CS_VREDRAW=1, CS_DBLCLKS=8` |
| `WNDPROC` | `Win32::UI::WindowsAndMessaging` | `Option<unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>` |
| `SetWindowPos` | `Win32::UI::WindowsAndMessaging` | `(HWND, Option<HWND>, x, y, cx, cy: i32, SET_WINDOW_POS_FLAGS) -> Result<()>`; `HWND_TOPMOST = HWND(-1)`, `SWP_NOSIZE=1, SWP_NOMOVE=2, SWP_NOZORDER=4, SWP_NOACTIVATE=16, SWP_SHOWWINDOW=64` |
| `ShowWindow` | `Win32::UI::WindowsAndMessaging` | `(HWND, SHOW_WINDOW_CMD) -> BOOL`; `SW_SHOWNOACTIVATE=4, SW_SHOWNA=8, SW_HIDE=0` |
| `GetModuleHandleW` | `Win32::System::LibraryLoader` | `GetModuleHandleW(Param<PCWSTR>) -> Result<HMODULE>`; `GetModuleHandleW(None)` pattern works |
| Wide strings | `windows::core::w!` | macro from `windows-strings` (re-exported through `windows_core`) |

All style/flag newtypes (`WINDOW_EX_STYLE`, `WINDOW_STYLE`, `SET_WINDOW_POS_FLAGS`, …) implement `BitOr`, so `WS_EX_LAYERED | WS_EX_TRANSPARENT | …` compiles.

### 1.2 Window styles and class

Extended styles (verified values): `WS_EX_LAYERED` (524288) — mandatory for `UpdateLayeredWindow`; `WS_EX_TRANSPARENT` (32) — click-through (see §1.3); `WS_EX_TOOLWINDOW` (128) — no taskbar button, no Alt-Tab entry; `WS_EX_NOACTIVATE` (134217728) — never takes foreground; `WS_EX_TOPMOST` (8) — always-on-top (belt-and-braces together with `SetWindowPos(HWND_TOPMOST, …)`).

Window style: `WS_POPUP` (2147483648) — borderless, no caption. Do **not** add `WS_VISIBLE` at creation; show explicitly without activation (§1.5).

Class (`WNDCLASSW`): `style = CS_HREDRAW | CS_VREDRAW` (optional; we never rely on class-level redraw since we present via `UpdateLayeredWindow`), `hbrBackground = HBRUSH::default()` (null — prevents erase-background flicker; also return `LRESULT(1)` from `WM_ERASEBKGND`=20), `hIcon`/`hCursor` null, `lpfnWndProc = Some(overlay_wnd_proc)`, `hInstance = GetModuleHandleW(None)?`, `lpszClassName = w!("CatCursorOverlay")`.

### 1.3 Click-through semantics (verified against MS Learn "Window Features")

Two distinct mechanisms — choose deliberately:

1. **Per-pixel alpha hit-testing (no `WS_EX_TRANSPARENT`):** for a layered window updated with `UpdateLayeredWindow` + `AC_SRC_ALPHA`, pixels with **alpha = 0 let mouse messages pass through** to windows below; opaque pixels hit the window. This gives a "clickable cat, transparent around it" behavior for free.
2. **`WS_EX_TRANSPARENT`:** the **entire window** becomes click-through regardless of alpha; the system hit-tests it as `HTTRANSPARENT` (-1, verified constant). Mouse messages go straight to underlying windows.

**Recommendation for cat-cursor:** create the window **with** `WS_EX_TRANSPARENT` (a desktop pet must never steal clicks from the user's work). All click/drag/scroll reactions come from the **global low-level hooks** (§2), not from window messages, so the overlay never needs input. If a future mode needs the cat itself to be draggable via the window, remove `WS_EX_TRANSPARENT` at runtime (`SetWindowLongPtrW` `GWL_EXSTYLE`) and rely on mechanism 1, or handle `WM_NCHITTEST` (132) manually. Toggling ex-styles at runtime on a layered window is supported but re-test on Win11. **[UNVERIFIED: runtime ex-style toggling on Win11 24H2+ — not tested]**

### 1.4 Pixel format — BGRA swizzle, premultiplied alpha, top-down DIB

- `CreateDIBSection` with `biBitCount = 32`, `biCompression = BI_RGB` yields a buffer whose in-memory byte order is **B, G, R, A** (little-endian BGRA). `catcore`'s `CatCanvas` wraps a tiny-skia `Pixmap` (`canvas.pixmap()` / `into_pixmap()`, tiny-skia 0.11.4) which is **premultiplied RGBA** (`pixmap.data()` → `&[u8]`, R, G, B, A order).
- **Swizzle required per pixel:** copy `rgba[0..4] = [r, g, b, a]` → `bgra[0..4] = [b, g, r, a]` (swap bytes 0 and 2). Alpha byte unchanged.
- **Premultiplied alpha is mandatory**: `UpdateLayeredWindow` with `AlphaFormat = AC_SRC_ALPHA` expects premultiplied colors (color channels already multiplied by alpha). tiny-skia output is already premultiplied — do not un-premultiply.
- **Top-down DIB:** set `biHeight = -(height as i32)` (negative) so row 0 of the buffer is the **top** row, matching tiny-skia's Y-down device-pixel layout. With positive `biHeight` the image would be vertically flipped.
- `SourceConstantAlpha = 255` (full opacity multiplier), `BlendOp = AC_SRC_OVER as u8`, `BlendFlags = 0`, `AlphaFormat = AC_SRC_ALPHA as u8`.

### 1.5 Showing without stealing focus

- Create with `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW` and show via `ShowWindow(hwnd, SW_SHOWNOACTIVATE)` (4) — or `SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE)`.
- Keep it topmost with `SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)` once at startup (and re-assert if a fullscreen app or the shell ever overtakes it — watch `WM_WINDOWPOSCHANGED` **[UNVERIFIED: how often re-assert is needed on Win11]**).
- Because the window never activates, it never appears in Alt-Tab (also guaranteed by `WS_EX_TOOLWINDOW`) and never steals keyboard focus from the user's app.

### 1.6 Complete minimal sketch

```rust
// overlay.rs — minimal per-pixel-alpha click-through overlay (windows 0.101.0)
use std::mem::{size_of, zeroed};
use windows::core::w;
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, RegisterClassW, SetWindowPos, ShowWindow,
    UpdateLayeredWindow, CS_HREDRAW, CS_VREDRAW, HWND_TOPMOST, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE, ULW_ALPHA,
    WM_DESTROY, WM_ERASEBKGND, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1), // we present via UpdateLayeredWindow; never erase
        WM_DESTROY => { unsafe { windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0) }; LRESULT(0) }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

pub struct Overlay {
    hwnd: HWND,
    mem_dc: HDC,
    dib: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u8,          // BGRA, premultiplied, top-down
    width: i32,
    height: i32,
}

impl Overlay {
    pub unsafe fn create(width: i32, height: i32) -> windows::core::Result<Self> {
        let hinstance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = w!("CatCursorOverlay");
        let wc = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            lpszClassName: class,
            ..zeroed()
        };
        unsafe { RegisterClassW(&wc) };

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                class,
                w!("cat-cursor"),
                WS_POPUP,
                0, 0, width, height,
                None, None, Some(hinstance), None,
            )?
        };

        // Memory DC + top-down 32bpp DIB we own.
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        let mut bmi: BITMAPINFO = unsafe { zeroed() };
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,                 // negative => top-down rows
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..zeroed()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let dib = unsafe { CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)? };
        let old_obj = unsafe { SelectObject(mem_dc, dib.into()) };

        // Show topmost without activating.
        unsafe {
            SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, width, height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW)?;
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(Self { hwnd, mem_dc, dib, old_obj, bits: bits as *mut u8, width, height })
    }

    /// `rgba` = premultiplied RGBA bytes from `catcore::canvas::CatCanvas::pixmap().data()`
    /// (width*height*4). Moves the window to (`x`,`y`) and presents in ONE atomic call.
    pub unsafe fn present(&mut self, rgba: &[u8], x: i32, y: i32) -> windows::core::Result<()> {
        // RGBA -> BGRA swizzle (premultiplied alpha preserved).
        let px = (self.width * self.height) as usize;
        let dst = unsafe { std::slice::from_raw_parts_mut(self.bits, px * 4) };
        for (s, d) in rgba.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            d[0] = s[2]; d[1] = s[1]; d[2] = s[0]; d[3] = s[3];
        }
        let pt_dst = POINT { x, y };
        let size = SIZE { cx: self.width, cy: self.height };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                None,                                   // hdcdst: None = screen DC
                Some(&pt_dst as *const POINT),          // move + present atomically (see §8)
                Some(&size as *const SIZE),
                Some(self.mem_dc),
                Some(&pt_src as *const POINT),
                COLORREF(0),
                Some(&blend as *const BLENDFUNCTION),
                ULW_ALPHA,
            )
        }
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem_dc, self.old_obj);
            DeleteObject(self.dib.into());
            DeleteDC(self.mem_dc);
        }
    }
}
```

### 1.7 Caveats

- **Never mix `SetLayeredWindowAttributes` with `UpdateLayeredWindow` on the same hwnd** — after `SetLayeredWindowAttributes`, `UpdateLayeredWindow` calls fail until the layered style is reset (MS docs + community reports).
- `UpdateLayeredWindow` requires `WS_EX_LAYERED`; it fails otherwise.
- The window rect is in **physical pixels** once the process is per-monitor-aware V2 (§7); the DIB size must match the desired physical size.
- Large per-frame windows cost a GDI blit per frame; keep the overlay sized to the cat's bounding box (plus shadow margin), not full-screen. **[UNVERIFIED: measurable CPU cost at 60 Hz for e.g. 400×400 — expect it to be fine, measure on target machines]**
- On Windows 11, layered windows are still composited by DWM; no special attribute is required. `DwmSetWindowAttribute` (`Win32::Graphics::Dwm`, `DWMWA_CLOAK=13`) exists if you ever need to hide the window from screen capture — not needed for this app.

---

## 2. Global input — low-level hooks on a dedicated thread + cursor polling

### 2.1 Verified API paths (windows 0.101.0, all in `Win32::UI::WindowsAndMessaging` unless noted)

| Item | Verified signature / value |
|---|---|
| `SetWindowsHookExW` | `unsafe fn(idhook: WINDOWS_HOOK_ID, lpfn: HOOKPROC, hmod: Option<HINSTANCE>, dwthreadid: u32) -> Result<HHOOK>` |
| `HOOKPROC` | `Option<unsafe extern "system" fn(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT>` |
| `CallNextHookEx` | `unsafe fn(hhk: Option<HHOOK>, ncode: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT` |
| `UnhookWindowsHookEx` | `unsafe fn(hhk: HHOOK) -> Result<()>` |
| `WH_KEYBOARD_LL` / `WH_MOUSE_LL` | `WINDOWS_HOOK_ID(13)` / `WINDOWS_HOOK_ID(14)` |
| `HC_ACTION` | `0u32` — only process when `code == HC_ACTION` |
| `MSLLHOOKSTRUCT` | `{ pt: POINT, mouseData: u32, flags: u32, time: u32, dwExtraInfo: usize }` |
| `KBDLLHOOKSTRUCT` | `{ vkCode: u32, scanCode: u32, flags: KBDLLHOOKSTRUCT_FLAGS, time: u32, dwExtraInfo: usize }` |
| Hook flags | `LLKHF_UP=128, LLKHF_INJECTED=16, LLKHF_EXTENDED=1, LLKHF_ALTDOWN=32` (`KBDLLHOOKSTRUCT_FLAGS`); `LLMHF_INJECTED=1u32` (mouse `flags`) |
| `WHEEL_DELTA` | `120u32` |
| `GetCursorPos` | `unsafe fn(*mut POINT) -> Result<()>` |
| `GetMessageW` / `TranslateMessage` / `DispatchMessageW` | `GetMessageW(*mut MSG, Option<HWND>, u32, u32) -> BOOL` (`BOOL(pub i32)` with `.as_bool()`, from `windows-result` via `windows::core`); `MSG { hwnd, message: u32, wParam, lParam, time: u32, pt: POINT }` |
| `GetCurrentThreadId` | `Win32::System::Threading::GetCurrentThreadId() -> u32` |
| `PostThreadMessageW` | `unsafe fn(idthread: u32, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Result<()>` (to wake the hook thread) |
| Message constants | `WM_MOUSEWHEEL=522, WM_MOUSEHWHEEL=526, WM_LBUTTONDOWN=513, WM_LBUTTONUP=514, WM_RBUTTONDOWN=516, WM_RBUTTONUP=517, WM_MBUTTONDOWN=519, WM_MBUTTONUP=520, WM_KEYDOWN=256, WM_KEYUP=257, WM_SYSKEYDOWN=260, WM_SYSKEYUP=261, WM_MOUSEMOVE=512, WM_QUIT=18` |

### 2.2 Threading model (required by Win32)

Low-level hooks are **called on the thread that installed them, inside that thread's message loop**. Therefore:

- Spawn a **dedicated hook thread**.
- On that thread: install both hooks with `SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), hmod, 0)` and `SetWindowsHookExW(WH_KEYBOARD_LL, Some(kbd_proc), hmod, 0)` (`dwthreadid = 0` = all threads → global).
- `hmod`: for `WH_*_LL` hooks the callback executes inside our own process, so passing the exe module handle `GetModuleHandleW(None)` (or `None`) is the standard pattern; a DLL is **not** required for low-level hooks. **[UNVERIFIED: None vs exe-HINSTANCE subtlety — both are widely used; pick exe HINSTANCE and test]**
- Then run a blocking `GetMessageW(&mut msg, None, 0, 0)` loop on that thread — **the loop must exist before/while hooks are installed**, otherwise callbacks are never invoked. `TranslateMessage`/`DispatchMessageW` are unnecessary for the hook thread (no hwnd) but harmless; `WM_QUIT` ends the loop → `UnhookWindowsHookEx` both hooks.

### 2.3 Event decoding

- **Mouse** (`wparam` = message id): `WM_LBUTTONDOWN/UP`, `WM_RBUTTONDOWN/UP`, `WM_MBUTTONDOWN/UP` → button events. `WM_MOUSEWHEEL` (vertical) / `WM_MOUSEHWHEEL` (horizontal): `lparam` → `*mut MSLLHOOKSTRUCT`; wheel delta = **high word of `mouseData`** as `i16`: `((ms.mouseData >> 16) & 0xFFFF) as u16 as i16`, in units of `WHEEL_DELTA` (120) per notch. `ms.pt` = cursor position at event time (physical px). Ignore events with `flags & LLMHF_INJECTED != 0` if you don't want to react to synthetic input (e.g., your own automation) — decide per product need.
- **Keyboard** (`wparam` = `WM_KEYDOWN`/`WM_SYSKEYDOWN`/`WM_KEYUP`/…): `lparam` → `*mut KBDLLHOOKSTRUCT`; key down = `wparam == WM_KEYDOWN || wparam == WM_SYSKEYDOWN`; auto-repeat shows up as repeated `WM_KEYDOWN` (filter via a pressed-set if you want one event per physical press); `flags & LLKHF_INJECTED` filters synthetic keys; `flags & LLKHF_UP` marks key-up.
- **Cursor position polling:** `GetCursorPos(&mut pt)` from the **main/render thread** at 60 Hz (cheap, no hook needed) — this is the primary follow-cursor signal; the mouse hook is only for clicks/wheel.

### 2.4 Marshaling to the main thread

Hook callbacks must do **almost nothing** — decode the struct and `try_send` a small `Copy` enum into a `std::sync::mpsc::SyncSender<InputEvent>` (bounded channel, `try_send` to never block; drop events if full — the state machine can tolerate dropped scroll ticks but prefer a generous bound like 1024). The main thread drains the receiver each frame (`try_iter()`), updates `catcore` state machine inputs, and polls `GetCursorPos` itself. Use `PostThreadMessageW(hook_thread_id, WM_QUIT‑like custom msg, …)` or a shared `AtomicBool` + `PostThreadMessageW(…, WM_NULL, …)` to shut the hook thread down cleanly.

```rust
#[derive(Clone, Copy, Debug)]
pub enum InputEvent {
    MouseDown(MouseButton), MouseUp(MouseButton),
    Wheel { delta: i32, horizontal: bool },   // delta in WHEEL_DELTA units
    KeyDown { vk: u32, injected: bool },
    KeyUp   { vk: u32 },
}

unsafe extern "system" fn mouse_ll(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let msg = wp.0 as u32;
        let ms = unsafe { &*(lp.0 as *const MSLLHOOKSTRUCT) };
        let ev = match msg {
            WM_LBUTTONDOWN => Some(InputEvent::MouseDown(MouseButton::Left)),
            WM_LBUTTONUP   => Some(InputEvent::MouseUp(MouseButton::Left)),
            WM_RBUTTONDOWN => Some(InputEvent::MouseDown(MouseButton::Right)),
            WM_RBUTTONUP   => Some(InputEvent::MouseUp(MouseButton::Right)),
            WM_MBUTTONDOWN => Some(InputEvent::MouseDown(MouseButton::Middle)),
            WM_MBUTTONUP   => Some(InputEvent::MouseUp(MouseButton::Middle)),
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let delta = ((ms.mouseData >> 16) & 0xFFFF) as u16 as i16 as i32;
                Some(InputEvent::Wheel { delta, horizontal: msg == WM_MOUSEHWHEEL })
            }
            _ => None,
        };
        if let Some(ev) = ev { let _ = TX.lock().unwrap().try_send(ev); } // TX: static SyncSender
    }
    unsafe { CallNextHookEx(None, code, wp, lp) } // ALWAYS call, ALWAYS return its value
}
```

### 2.5 Performance caveats (verified via MS Learn)

- The system waits for your callback up to **`LowLevelHooksTimeout`** (`HKCU\Control Panel\Desktop`, milliseconds; capped at **1000 ms** on Windows 10 1709+). Exceeding it **silently removes the hook** with no notification. → Keep callbacks O(1): decode + `try_send` + `CallNextHookEx`. Never allocate large buffers, never lock contended mutexes, never call into the state machine from the hook thread.
- **Always call `CallNextHookEx` and return its value** (for `code < 0` too) so other hooks (AV, accessibility tools) keep working.
- Two LL hooks (mouse+keyboard) on one dedicated thread is fine; each callback runs on that thread's message loop, so a slow callback delays *both*.
- Antivirus/EDR commonly injects LL hooks; keep ours minimal to coexist.

---

## 3. Tray icon + menu

### 3.1 `tray-icon` 0.29.0 + `muda` 0.22.3 (verified from crate sources)

- **API:** `TrayIconBuilder::new()` → `.with_id(…)`, `.with_menu(Box<dyn ContextMenu>)`, `.with_icon(Icon)`, `.with_tooltip(…)`, `.with_menu_on_left_click(bool)`, `.with_menu_on_right_click(bool)` → `.build() -> Result<TrayIcon>`. `TrayIcon` has `set_icon(Option<Icon>)`, `set_menu(...)`, `set_tooltip(...)`, `set_visible(bool)`, `set_status(...)`, `id()`.
- **Events:** `TrayIconEvent` enum (`Click { id, button, .. }`, `DoubleClick`, `RightClick`, …, lib.rs:791) delivered through a global channel: `TrayIconEvent::receiver() -> &TrayIconEventReceiver` (crossbeam channel; `try_recv()`), or `TrayIconEvent::set_event_handler(...)`.
- **Menus:** `tray-icon` re-exports muda wholesale as **`tray_icon::menu`** (`pub mod menu { pub use muda::*; }`) plus `tray_icon::dpi` and `tray_icon::NativeIcon`. muda 0.22.3 verified builders: `Menu::new()`, `menu.append(&item) -> Result<()>` (`&dyn IsMenuItem`), `MenuItem::new(text, enabled: bool, Option<Accelerator>)`, `CheckMenuItem::new(text, enabled, checked, Option<Accelerator>)`, `PredefinedMenuItem::separator()`, `PredefinedMenuItem::quit(Option<&str>)`, `Submenu::new(text, enabled)`; menu events via `MenuEvent::receiver() -> &MenuEventReceiver` (also a channel) with `MenuEvent { id: MenuId }`.
- **Icon:** `Icon::from_rgba(rgba: Vec<u8>, width: u32, height: u32) -> Result<Icon, BadIcon>` (RGBA bytes, **not** premultiplied-BGRA — tray-icon converts internally), `Icon::from_path(path)` (`.ico`/`.png`), and on Windows `Icon::from_resource(ordinal: u16, size: Option<(u32,u32)>)` / `from_resource_name` (icon embedded in the exe's resources — nicest for a shipped app: embed a `.ico` via the exe manifest/RC).
- **Dependencies:** on Windows tray-icon 0.29 uses `windows-sys >=0.60, <=0.61` (separate crate from `windows` 0.101 — they coexist without conflict) + `crossbeam-channel` + `muda 0.22`.

### 3.2 The event-loop requirement (critical, from tray-icon README)

> "On Windows … an event loop must be running on the thread." (README line 12)

Source inspection of `src/platform_impl/windows/mod.rs` confirms **why**: the backend creates its **own hidden window** (`CreateWindowExW` with `tray_proc`) **on the calling thread**, submits `Shell_NotifyIconW(NIM_ADD, …)` from there, handles the `TaskbarCreated` broadcast (re-adds the icon when Explorer restarts), and delivers events via `TrayIconEvent::send(...)` into the global channel. So the thread that calls `.build()` **must pump messages** (`GetMessageW`/`PeekMessage` + `DispatchMessageW`) for the tray icon to work and to receive its callback messages.

**Consequence for our architecture:** create the tray icon on the **main thread** — the same thread that owns the overlay hwnd and runs the main `GetMessageW` loop (§8, §Recommended architecture). Do not create it on the render worker or the hook thread. Integration of tray-icon 0.29 with a **raw Win32 `GetMessageW` loop** (instead of winit/tao, which its examples use) is expected to work because it is "just" an hwnd + standard message dispatch, but this exact combination is **[UNVERIFIED — verified by source inspection only, not runtime-tested; spike it early]**. Fallback if it misbehaves: the direct `Shell_NotifyIconW` approach in §3.4, which is fully under our control.

### 3.3 Recommendation

**Use `tray-icon` 0.29.0 + `muda` (via `tray_icon::menu`)**, created on the main thread, with events polled from the main loop:

```rust
use tray_icon::{TrayIconBuilder, TrayIconEvent, Icon};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, CheckMenuItem, PredefinedMenuItem};

let tray_menu = Menu::new();
let toggle = CheckMenuItem::new("Pause cat", true, false, None);
let quit = MenuItem::new("Quit", true, None);
tray_menu.append(&toggle)?;
tray_menu.append(&PredefinedMenuItem::separator())?;
tray_menu.append(&quit)?;

let icon = Icon::from_resource(1, Some((32, 32)))?; // .ico embedded in exe resources
let tray = TrayIconBuilder::new()
    .with_id("cat-cursor".into())
    .with_tooltip("Cat Cursor")
    .with_icon(icon)
    .with_menu(Box::new(tray_menu))
    .with_menu_on_left_click(false)
    .build()?;

// In the main GetMessageW loop, once per iteration (non-blocking):
while let Ok(ev) = TrayIconEvent::receiver().try_recv() { /* Click/RightClick … */ }
while let Ok(ev) = MenuEvent::receiver().try_recv() {
    if ev.id == toggle.id() { /* toggle pause */ }
    if ev.id == quit.id()   { /* post WM_QUIT */ }
}
```

Bonus for the roadmap: tray-icon has a **`ksni` feature** (Linux StatusNotifierItem) and muda works on Linux — the same tray code can serve the planned KDE Plasma 6 port (`PORTING.md`).

### 3.4 Alternative: direct `Shell_NotifyIconW` (verified paths, zero extra deps)

All in `Win32::UI::Shell` / `Win32::UI::WindowsAndMessaging` (windows 0.101.0): `Shell_NotifyIconW(dwmessage: NOTIFY_ICON_MESSAGE, lpdata: *const NOTIFYICONDATAW) -> BOOL`; `NOTIFYICONDATAW { cbSize, hWnd, uID, uFlags: NOTIFY_ICON_DATA_FLAGS, uCallbackMessage: u32, hIcon: HICON, szTip: [u16;128], …, Anonymous: NOTIFYICONDATAW_0 (union { uTimeout: u32, uVersion: u32 }), guidItem: GUID, … }`; `NIM_ADD=0, NIM_MODIFY=1, NIM_DELETE=2, NIM_SETVERSION=4`; `NIF_MESSAGE=1, NIF_ICON=2, NIF_TIP=4, NIF_GUID=32` (BitOr impl'd); `NOTIFYICON_VERSION_4=4`; `NIN_SELECT=1024` (= `WM_USER`+0x400… use `WM_APP + n` for the callback message id, `WM_APP=32768`, `WM_USER=1024`); icon from `ExtractIconExW(path, index, …)` or `LoadImageW(None, w!("icon.ico"), IMAGE_ICON, 0, 0, LR_LOADFROMFILE | LR_DEFAULTSIZE)` (`IMAGE_ICON = GDI_IMAGE_TYPE(1)`, `LR_LOADFROMFILE=16`, `LR_DEFAULTSIZE=64`) or `CreateIconIndirect(&ICONINFO { fIcon: BOOL(1), xHotspot, yHotspot, hbmMask, hbmColor })` for an RGBA-derived icon; popup menu via `CreatePopupMenu()` + `AppendMenuW(hmenu, MF_STRING, id, w!("Pause"))` + `SetForegroundWindow(hwnd)` + `TrackPopupMenu(hmenu, TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, x, y, None, hwnd, None)` + `DestroyMenu` (all verified in `Win32::UI::WindowsAndMessaging`; `MF_STRING=0, MF_SEPARATOR=2048, MF_CHECKED=8`; `TPM_RIGHTBUTTON=2, TPM_BOTTOMALIGN=32, TPM_RETURNCMD=256`).

```rust
// Sketch: callback message WM_APP+1 arrives at our overlay hwnd's wnd_proc.
let mut nid: NOTIFYICONDATAW = unsafe { zeroed() };
nid.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
nid.hWnd = hwnd;
nid.uID = 1;
nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
nid.uCallbackMessage = WM_APP + 1;
nid.hIcon = hicon;
// szTip: copy wide "Cat Cursor" (null-terminated) into nid.szTip
unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
// later: NIM_DELETE on exit; handle TaskbarCreated broadcast to re-NIM_ADD.
```

Choose this if the tray-icon spike (§3.2) fails; otherwise prefer tray-icon for the Linux reuse and nicer menu API.

---

## 4. Volume monitoring — Core Audio default render endpoint

### 4.1 Verified API paths (windows 0.101.0)

| Item | Path | Notes |
|---|---|---|
| `CoInitializeEx` | `Win32::System::Com` | `unsafe fn(Option<*const c_void>, COINIT) -> HRESULT` — **returns `HRESULT`, not `Result`**; call `.ok()?` (`HRESULT::ok()` exists in `windows-result`). `COINIT_APARTMENTTHREADED=2`, `COINIT_MULTITHREADED=0` |
| `CoCreateInstance` | `Win32::System::Com` | `unsafe fn<P1: Param<IUnknown>, T: Interface>(rclsid: *const GUID, punkouter: P1, dwclscontext: CLSCTX) -> Result<T>` — generic over the interface: `let enum_: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;` |
| `CLSCTX_ALL` / `CLSCTX_INPROC_SERVER` | `Win32::System::Com` | `23` / `1` |
| `MMDeviceEnumerator` (CLSID) | **`Win32::Media::Audio`** | `GUID::from_u128(0xbcde0395_e52f_467c_8e3d_c4579291692e)` |
| `IMMDeviceEnumerator` | **`Win32::Media::Audio`** | IID `a95664d2-9614-4f35-a746-de8db63617e6`; `GetDefaultAudioEndpoint(&self, dataflow: EDataFlow, role: ERole) -> Result<IMMDevice>` |
| `eRender` / `eConsole` | **`Win32::Media::Audio`** | `eRender = EDataFlow(0)`, `eConsole = ERole(0)` |
| `IMMDevice::Activate` | `Win32::Media::Audio` | `unsafe fn Activate<T: Interface>(&self, dwclsctx: CLSCTX, pactivationparams: Option<*const PROPVARIANT>) -> Result<T>` — **cfg-gated on features `Win32_Foundation` + `Win32_System_Com_StructuredStorage` + `Win32_System_Variant`** (all three must be enabled!) |
| `IAudioEndpointVolume` | **`Win32::Media::Audio::Endpoints`** (feature `Win32_Media_Audio_Endpoints`, which pulls in `Win32_Media_Audio`) | IID `5cdf2c82-841e-4546-9722-0cf74078229a`; verified methods: `GetMasterVolumeLevelScalar() -> Result<f32>` (0.0–1.0), `GetMasterVolumeLevel() -> Result<f32>` (dB), `SetMasterVolumeLevelScalar(f32, *const GUID)`, `GetMute() -> Result<BOOL>`, `SetMute(bool, *const GUID)`, `GetChannelCount`, `GetVolumeRange`, `RegisterControlChangeNotify<P0: Param<IAudioEndpointVolumeCallback>>`, `UnregisterControlChangeNotify` |
| `IAudioEndpointVolumeCallback` | `Win32::Media::Audio::Endpoints` | IID `657804fa-d6ad-4496-8a60-352752af4f89`; `OnNotify(&self, *mut AUDIO_VOLUME_NOTIFICATION_DATA)` — implement via `#[implement(IAudioEndpointVolumeCallback)]`; the `implement`/`interface` macros come from windows-core's **`proc-macros` feature, which is in its default feature set** (verified in windows-core-0.101.0/Cargo.toml) |

Feature dependency facts (from `windows-0.101.0/Cargo.toml`): `Win32_Media_Audio_Endpoints = ["Win32_Media_Audio"]`, `Win32_System_Com_StructuredStorage = ["Win32_System_Com"]`, **`Win32_System_Variant = ["Win32_System"]` only** — it does *not* come in via `Win32_System_Com`, so it must be listed explicitly.

### 4.2 Polling vs event callbacks

- **Polling (recommended):** `GetMasterVolumeLevelScalar` + `GetMute` are cheap local COM calls. Poll at **4 Hz** (every 250 ms) on a small worker thread (or the main loop timer), compare with the previous value, and forward changes to the state machine's `handleVolumeChange`. Re-create the enumerator/device/endpoint chain when a call fails (default device unplug/switch) — or simply re-acquire the chain every poll; it is cheap enough at 4 Hz. **[UNVERIFIED: exact cost of full re-acquisition per poll — measure; if significant, re-acquire only on error + every ~10 s]**
- **Callbacks:** `RegisterControlChangeNotify` exists, but the callback is delivered through COM to the registering apartment — with `COINIT_APARTMENTTHREADED` that requires a **message pump on the registering thread**, and default-device *changes* additionally need `IMMNotificationClient`. This adds complexity for no benefit at 4 Hz polling granularity (the cat's volume reaction is a visual ear-twitch, not an audio-processed effect). **Use polling.**
- COM init: call `CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?` on the thread that does the polling (each thread needs its own init; balance with `CoUninitialize()` on exit). `COINIT_MULTITHREADED` also works for pure client calls; STA is the conventional choice.

### 4.3 Sketch

```rust
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_APARTMENTTHREADED};

pub struct VolumeMonitor { endpoint: IAudioEndpointVolume }

impl VolumeMonitor {
    pub unsafe fn new() -> windows::core::Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok()?;
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole)? };
        let endpoint: IAudioEndpointVolume =
            unsafe { device.Activate(CLSCTX_ALL, None)? }; // needs StructuredStorage+Variant features
        Ok(Self { endpoint })
    }
    /// Returns (scalar 0.0..=1.0, muted). Call at ~4 Hz; on Err, drop and rebuild `Self`.
    pub unsafe fn poll(&self) -> windows::core::Result<(f32, bool)> {
        let level = unsafe { self.endpoint.GetMasterVolumeLevelScalar()? };
        let muted = unsafe { self.endpoint.GetMute()? }.as_bool();
        Ok((level, muted))
    }
}
```

---

## 5. Global pause hotkey — `RegisterHotKey`

### 5.1 Verified API (`Win32::UI::Input::KeyboardAndMouse`, windows 0.101.0)

- `RegisterHotKey(hwnd: Option<HWND>, id: i32, fsmodifiers: HOT_KEY_MODIFIERS, vk: u32) -> Result<()>`
- `UnregisterHotKey(hwnd: Option<HWND>, id: i32) -> Result<()>`
- `MOD_ALT=1, MOD_CONTROL=2, MOD_SHIFT=4, MOD_WIN=8, MOD_NOREPEAT=16384` — `HOT_KEY_MODIFIERS(pub u32)` newtype with `BitOr` impl → `MOD_ALT | MOD_CONTROL | MOD_NOREPEAT` compiles.
- `vk: u32` — raw virtual-key code; `VK_*` constants exist as `VIRTUAL_KEY` newtype (`VK_SPACE=32, VK_PAUSE=19, VK_ESCAPE=27, VK_F24=135`, …) — pass `VK_SPACE.0` or a literal.
- `WM_HOTKEY = 786` (`Win32::UI::WindowsAndMessaging`); `wParam` = the `id` passed to `RegisterHotKey`, `lParam` = modifiers/vk packed.

### 5.2 hwnd vs thread-queue (verified via MS Learn)

- `RegisterHotKey(Some(hwnd), …)` → `WM_HOTKEY` goes to that window's wnd proc.
- **`RegisterHotKey(None, …)` → `WM_HOTKEY` is posted to the calling thread's message queue** and must be pumped by a `GetMessageW` loop **on that same thread**. `MOD_NOREPEAT` (0x4000, Win7+) suppresses auto-repeat so holding the key produces a single `WM_HOTKEY`.
- Hotkeys are system-wide; `RegisterHotKey` fails if another app already registered the same combination — handle the error and fall back to a different default or report via tray tooltip.

### 5.3 Sketch (recommendation: register on the main thread with `None` hwnd)

```rust
pub const HOTKEY_ID_PAUSE: i32 = 1;

// On the main thread, before entering the GetMessageW loop:
unsafe {
    // vk is u32; VIRTUAL_KEY is a newtype over u16, hence the cast.
    RegisterHotKey(None, HOTKEY_ID_PAUSE, MOD_ALT | MOD_CONTROL | MOD_NOREPEAT, VK_SPACE.0 as u32)?;
}

// In the main loop:
while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
    if msg.message == WM_HOTKEY && msg.wParam.0 == HOTKEY_ID_PAUSE as usize {
        toggle_pause(); // flip AtomicBool consumed by the state machine tick
    }
    unsafe { TranslateMessage(&msg); DispatchMessageW(&msg); }
}
// On exit: unsafe { UnregisterHotKey(None, HOTKEY_ID_PAUSE) };
```

(Alternative: register with `Some(overlay_hwnd)` and handle `WM_HOTKEY` in the overlay wnd proc — equivalent; the `None`/thread-queue form keeps the overlay proc minimal. Note the main thread must have a message queue — call `PeekMessageW` once or create the hwnd first, which we do anyway.)

---

## 6. Audio playback — bundled MP3 cues with per-play pitch shift and looping

### 6.1 Requirements (extracted from the Swift original `SoundEngine.swift`)

- **14 MP3 cues** (present in `crates/catcursor/resources/sounds/`): `meow1..4`, `mew1..2`, `pat`, `pats`, `rub`, `drop`, `fall`, `roll`, `purr`, `sleep`.
- **Pitch = playback rate** (AVAudioUnitVarispeed semantics: rate changes speed *and* pitch together): per-coat base rate `coatRate()` = black **1.06**, orange **0.88**, tuxedo **1.04**, white **1.08**, gray **0.96**; per-play jitter `1 + (rand-0.5)*vary` (vary 0.08–0.16); final rate clamped to **[0.5, 2.0]**.
- **Looping cues with exact loop windows** (start s, duration s): `roll` (0.1, 0.46), `purr` (0.1, 8.03263), `sleep` (0.1, 5.37363); loop gain fades: purr in 0.35 s / out 0.60 s, roll 0.08/0.12, sleep 1.20/1.60.
- **Voice model:** 6 round-robin one-shot voices + 1 dedicated `fall` voice + 3 loop channels (purr/roll/sleep); 44.1 kHz mono mix; master volume 0.65; per-group retrigger gaps (meow 0.70 s loud / 0.35 s soft, roll 0.25, rub/drop 0.06, fall 0.15); meow pool selection: loud = non-repeating cursor over meow1–4, soft = random mew1–2.

### 6.2 `rodio` 0.23.0 (verified from source)

- **Features:** `default = ["playback", "recording", "flac", "mp3", "mp4", "vorbis", "wav", "dither"]`; `mp3 = ["symphonia-mp3"]` (Symphonia decoder); `playback = ["dep:cpal"]`. Minimal for us: `default-features = false, features = ["playback", "mp3"]`. `rust-version = 1.87`.
- **API changed significantly vs older rodio** (old `OutputStream`/`Sink::try_new` tutorials are outdated): `DeviceSinkBuilder::open_default_sink() -> Result<MixerDeviceSink, DeviceSinkError>`; `sink.mixer() -> &Mixer`; `Mixer::add(source)`; `rodio::play(&mixer, input) -> Result<Player, PlayError>`; `Player::connect_new(&mixer)`; `Player::new() -> (Player, SourcesQueueOutput)`.
- **`Player`** (verified methods): `append(source)`, `set_volume(Float)`, `speed() / set_speed(f32)`, `play()`, `pause()`, `is_paused()`, `stop()`, `clear()`, `skip_one()`, `try_seek(Duration)`, `sleep_until_end()`, `detach()`, `empty()`, `len()`, `get_pos()`.
- **Pitch shift:** `Source::speed(ratio: f32) -> Speed<Self>` (source/mod.rs:564) and `Player::set_speed(f32)`. Docs (verified verbatim): *"Increasing the speed will increase the pitch by the same factor… If you set the speed to 2 the frequency will double raising the pitch"* — i.e., **resampling, speed+pitch coupled**, exactly matching `AVAudioUnitVarispeed`. `set_speed` is dynamic (can change mid-playback, e.g., gliding a loop channel's rate like the Swift `setLoop` does when `|rate - current| > 0.005`).
- **Looping:** `Decoder::new_looped(data) -> LoopedDecoder` loops the whole file; for the exact loop *windows* use source adapters: `decoder.skip_duration(start).take_duration(dur).repeat_infinite()` (verified: `skip_duration` :283, `take_duration` :260, `repeat_infinite` :251). Fades: `.fade_in(d)` / `.fade_out(d)` (:441/:450) — note `fade_out` is a source adapter (fixed duration from start), so for gain envelopes on loop channels prefer `Player::set_volume` ramped from a timer, mirroring the Swift `currentGain/targetGain` logic.
- **Pre-decoding:** decode each MP3 once at startup and store as `SamplesBuffer` (buffer.rs, `#[derive(Clone)]`) so one-shots start with zero decode latency. `Source` extends `Iterator<Item = Sample>` and `Sample = Float = f32` by default (`f64` with the `64bit` feature), so the pattern is: `let d = Decoder::new_mp3(Cursor::new(&bytes[..]))?; let buf = SamplesBuffer::new(d.channels(), d.sample_rate(), d.collect::<Vec<f32>>());` — `SamplesBuffer::new(channels: ChannelCount, sample_rate: SampleRate, data: Vec<f32>)` (verified; `SampleRate = NonZero<u32>`). `Player::set_volume` takes `Float` (= `f32` by default).

### 6.3 `kira` 0.12.6 (verified from source)

- **Features:** `mp3 = ["symphonia", "symphonia/mp3"]` (also ogg/flac/wav/aac…).
- **API:** `AudioManager::new(AudioManagerSettings::<DefaultBackend>::default()) -> Result<AudioManager, _>`; `manager.play(sound_data)` → handle; `StaticSoundData::from_file(path)?` / `from_cursor`, builder-style `.playback_rate(impl Into<Value<PlaybackRate>>)`; **`PlaybackRate(pub f64)` docs (verified): "Changing the playback rate of a sound will affect both the speed and pitch"** — same coupled semantics; `From<Semitones>` exists (musical pitch math); instances support `set_playback_rate(...)` at runtime (clock.rs).
- **Looping:** `StaticSoundSettings::new().loop_region(2.0..4.0)` / `.loop_region(3.0..)` — **loop regions in seconds**, a direct fit for the (start, start+duration) windows (e.g., purr `0.1..8.13263`).
- Kira adds a full mixer/track/effect/tween model — more machinery than this app needs.

### 6.4 Comparison and recommendation

| Criterion | rodio 0.23.0 | kira 0.12.6 |
|---|---|---|
| MP3 decode | symphonia (`mp3` feature) | symphonia (`mp3` feature) |
| Pitch shift | `Source::speed` / `Player::set_speed` — resampling, pitch+speed coupled ✓ matches varispeed | `PlaybackRate` — coupled ✓; also `Semitones` helper |
| Dynamic rate change mid-play | `Player::set_speed` (verified) | instance `set_playback_rate` (verified) |
| Loop windows | `skip_duration`+`take_duration`+`repeat_infinite` (manual) | `loop_region(start..end)` (first-class) |
| Gain envelopes | `Player::set_volume` + own ramp timer | tweens (`Tween`) built in |
| Voice pooling | manual (`Player` per voice, round-robin) | manual (sound instances) |
| API stability | **0.23 restructured the API** (new `DeviceSinkBuilder`/`Player`); older tutorials misleading | stable, smaller surface |
| Fit for ~14 short cues + 3 loops | Excellent, minimal deps (`playback`+`mp3` only) | Excellent but pulls in its mixer/effect stack |

**Recommendation: rodio 0.23.0** with `default-features = false, features = ["playback", "mp3"]`. Rationale: smallest dependency surface, `Player` maps 1:1 onto the Swift `OneShotVoice`/`LoopChannel` design (append + set_speed + set_volume + stop), and the coupled speed/pitch resampling is exactly the original's varispeed behavior. Kira is the fallback if rodio 0.23's new API proves problematic — its `loop_region` is genuinely nicer for the loop windows. **[UNVERIFIED: rodio 0.23 `Speed` resampling audio quality/CPU at rates 0.5–2.0, and default `DeviceSinkBuilder` buffer latency — listen-test on target; if latency is high, configure `DeviceSinkBuilder::with_buffer_size`/`with_sample_rate(44100)` (both verified to exist)]**

### 6.5 Sketch (rodio, mapping the Swift design)

```rust
use rodio::{Decoder, DeviceSinkBuilder, Player, Source};
use std::io::Cursor;

struct SoundEngine {
    mixer: rodio::mixer::Mixer,           // from MixerDeviceSink::mixer() — keep the sink alive!
    _sink: rodio::MixerDeviceSink,        // dropping the sink stops audio
    one_shots: Vec<Player>,               // 6 round-robin voices
    fall: Player,
    loops: HashMap<SoundId, LoopChannel>, // purr, roll, sleep
    buffers: HashMap<SoundId, rodio::buffer::SamplesBuffer>,
    coat_rate: f32,                       // 1.06/0.88/1.04/1.08/0.96 per CatCoat
}

struct LoopChannel { player: Player, target_gain: f32, current_gain: f32 }

impl SoundEngine {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let sink = DeviceSinkBuilder::open_default_sink()?;
        let mixer = sink.mixer().clone();   // Mixer: #[derive(Clone)] (Arc inside)
        let voices = (0..6).map(|_| Player::connect_new(&mixer)).collect();
        // Decode all 14 mp3s once into cloneable SamplesBuffers:
        //   let d = Decoder::new_mp3(Cursor::new(&include_bytes!("meow1.mp3")[..]))?;
        //   let buf = SamplesBuffer::new(d.channels(), d.sample_rate(), d.collect::<Vec<f32>>());
        Ok(Self { _sink: sink, mixer, one_shots: voices, fall: Player::connect_new(&mixer),
                  loops: HashMap::new(), buffers: load_all(), coat_rate: 1.06 })
    }

    fn play_one_shot(&mut self, id: SoundId, base_rate: f32, vary: f32, gain: f32) {
        let jitter = 1.0 + (rand::random::<f32>() - 0.5) * vary;
        let rate = (base_rate * jitter).clamp(0.5, 2.0);
        let voice = &mut self.one_shots[self.next_voice]; self.next_voice = (self.next_voice + 1) % 6;
        voice.stop();
        voice.set_speed(rate);                       // pitch shift (varispeed-equivalent)
        voice.set_volume(gain);                      // Float = f32 by default
        if let Some(buf) = self.buffers.get(&id) { voice.append(buf.clone()); }
        voice.play();
    }

    fn set_loop(&mut self, id: SoundId, active: bool, rate: f32, fade_in: f32, fade_out: f32) {
        let ch = self.loops.entry(id).or_insert_with(|| LoopChannel {
            player: Player::connect_new(&self.mixer), target_gain: 0.0, current_gain: 0.0 });
        if active {
            if ch.player.empty() {
                let (start, dur) = LOOP_WINDOW[id];           // e.g. purr (0.1, 8.03263)
                let src = self.buffers[&id].clone()
                    .skip_duration(Duration::from_secs_f32(start))
                    .take_duration(Duration::from_secs_f32(dur))
                    .repeat_infinite();
                ch.player.append(src.speed(rate));
                ch.player.set_volume(0.0);
                ch.player.play();
            } else if (ch.player.speed() - rate).abs() > 0.005 {
                ch.player.set_speed(rate);                    // live rate glide, like Swift setLoop
            }
            ch.target_gain = 1.0;                             // ramp current_gain→target in tick()
        } else {
            ch.target_gain = 0.0;                             // ramp down, then ch.player.stop()
        }
    }
}
```

---

## 7. DPI awareness, work area, taskbar rect, multi-monitor

### 7.1 DPI awareness (verified)

- `SetProcessDpiAwarenessContext(value: DPI_AWARENESS_CONTEXT) -> Result<()>` in **`Win32::UI::HiDpi`**; `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = DPI_AWARENESS_CONTEXT(-4 as _)` (also `UNAWARE=-1`, `SYSTEM_AWARE=-2`, `UNAWARE_GDISCALED=-5`; type is `DPI_AWARENESS_CONTEXT(pub *mut c_void)`).
- **Rules (MS Learn):** call it **once, as the very first thing in the process, before any HWND is created**; later calls fail with `ERROR_ACCESS_DENIED` (also fails if a manifest or the exe's compatibility settings already set awareness — tolerate that error if awareness is already PMv2). PMv2 gives per-monitor DPI scaling and automatic DPI-aware system APIs (`GetDpiForWindow(hwnd) -> u32`, `GetDpiForSystem() -> u32`, both verified in `Win32::UI::HiDpi`).
- Consequence: **all window/cursor coordinates are physical pixels**; `GetCursorPos`, `GetWindowRect`, `SystemParametersInfoW(SPI_GETWORKAREA)` etc. return physical px. The logical↔physical conversion happens only at the platform boundary (see §7.5).

### 7.2 Work area (verified)

- Primary monitor: `SystemParametersInfoW(SPI_GETWORKAREA=48, 0, Some(&mut rect as *mut _ as *mut c_void), Default::default())` — signature: `unsafe fn(uiaction: SYSTEM_PARAMETERS_INFO_ACTION, uiparam: u32, pvparam: Option<*mut c_void>, fwinini: SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS) -> Result<()>` (`Win32::UI::WindowsAndMessaging`).
- **Per-monitor (needed for multi-monitor corner modes):** `MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST=2) -> HMONITOR` and `GetMonitorInfoW(hmon, &mut MONITORINFO) -> BOOL` are in **`Win32::Graphics::Gdi`**; `MONITORINFO { cbSize: u32, rcMonitor: RECT, rcWork: RECT, dwFlags: u32 }` (`MONITORINFOF_PRIMARY=1u32` is in `Win32::UI::WindowsAndMessaging`). `rcWork` = that monitor's work area (excludes its taskbar).

### 7.3 Taskbar rect for "corner rest" mode (verified APIs)

- Primary taskbar: `FindWindowW(w!("Shell_TrayWnd"), None) -> Result<HWND>` (class name `Shell_TrayWnd`, window name null) then `GetWindowRect(hwnd, &mut rect) -> Result<()>` — both in `Win32::UI::WindowsAndMessaging`. `FindWindowW` is generic over `Param<PCWSTR>`, so `FindWindowW(w!("Shell_TrayWnd"), None::<&u16>)`-style calls work; pass `PCWSTR::null()` for the name.
- Secondary-monitor taskbars (Win8+): class **`Shell_SecondaryTrayWnd`** — commonly documented; **[UNVERIFIED: re-verify on target Win11 build]**. Enum via `EnumWindows` if needed.
- The taskbar can be on any edge and auto-hide; read the rect fresh when entering corner mode (and on `WM_DISPLAYCHANGE`/timer), don't cache forever. Auto-hidden taskbars report a 1–2 px rect — decide whether the cat sits on the visible sliver or the screen edge.

### 7.4 Multi-monitor coordinates (verified constants)

- Virtual screen origin can be **negative**: `GetSystemMetrics(SM_XVIRTUALSCREEN=76)`, `SM_YVIRTUALSCREEN=77`, `SM_CXVIRTUALSCREEN=78`, `SM_CYVIRTUALSCREEN=79`, `SM_CMONITORS=80` (all `SYSTEM_METRICS_INDEX`, `Win32::UI::WindowsAndMessaging`; `GetSystemMetrics(idx) -> i32`). A monitor left of the primary has negative X. All positioning math (cat position, work-area clamping, corner anchors) must use `i32` and never assume origin (0,0).
- With PMv2, different monitors can have different DPI scales; a window spanning monitors is scaled by the monitor with the largest area — another reason to keep the overlay small and per-monitor positioned in physical px.

### 7.5 Coordinate policy vs `catcore` (from `PORTING.md`)

`catcore` keeps the Cocoa **logical Y-up** coordinate system (origin main-screen bottom-left); `CatCanvas`/tiny-skia renders **Y-down device px** with a Y-flip at `CatRenderer::draw` entry. The Windows platform layer must therefore convert at the boundary:

```
physical_px (Y-down, origin virtual-screen top-left, possibly negative)
    ↔ logical (Y-up, origin primary-screen bottom-left, points = px / dpi_scale)
```

Do this in one place (`platform::coords` module): `logical_to_physical(rect, monitor_info, dpi)` and inverse, using the monitor containing the cursor (`MonitorFromPoint(GetCursorPos)`). Keep `catcore` untouched.

### 7.6 Sketch

```rust
// Call FIRST in main(), before any window creation:
unsafe {
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
        .or_else(|_| Ok(())); // already set via manifest/compat — tolerate
}

fn work_area_of_cursor() -> windows::core::Result<RECT> {
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt)? };
    let mon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..unsafe { zeroed() } };
    unsafe { GetMonitorInfoW(mon, &mut mi) }.ok()?;
    Ok(mi.rcWork)
}

fn taskbar_rect() -> Option<RECT> {
    let hwnd = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.ok()?;
    let mut rc = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rc) }.ok()?;
    Some(rc)
}
```

---

## 8. Window positioning precision at 60 Hz

### 8.1 Options compared

| Approach | Behavior |
|---|---|
| `SetWindowPos(hwnd, …, x, y, …)` then `UpdateLayeredWindow(hwnd, None, None, …)` | Two separate DWM transactions: geometry change, then content update. Between them the compositor can show the **old bitmap at the new position** (or vice versa) → visible tearing/flicker during fast motion. |
| `MoveWindow(hwnd, x, y, w, h, true)` | Same problem, plus `bRepaint=true` forces a redraw of a window we never paint via `WM_PAINT` (we present via ULW) — worst option. |
| **`UpdateLayeredWindow` with `pptDst` set** | **One atomic call updates position + size + content + alpha** (MS docs: the function updates the window's "position, size, shape, content, and translucency"). The compositor never sees an intermediate state → smoothest, flicker-free movement. |

### 8.2 Recommendation

**Always present with `pptDst`** (as in the §1.6 sketch): each frame, compute the cat's physical-pixel top-left, swizzle the RGBA frame into the DIB, and call `UpdateLayeredWindow(hwnd, None, Some(&pt_dst), Some(&size), Some(mem_dc), Some(&pt_src), COLORREF(0), Some(&blend), ULW_ALPHA)`. This is both the move and the present — no `SetWindowPos` per frame at all. `SetWindowPos` is used only for one-off z-order/topmost management (§1.5). Also verified: `ULW_EX_NORESIZE=8` exists for indirect updates when the size is unchanged, but passing `psize` every frame is fine and simpler.

### 8.3 DWM / Windows 11 notes

- Layered windows are composited by DWM; ULW updates are picked up at the next composition frame. At 60 Hz on a 60/120/144 Hz display, presentation is vsync-aligned by DWM — no tearing within the window itself.
- Avoid mixing `SetLayeredWindowAttributes` with ULW on the same hwnd (§1.7).
- Keep the window small (cat bounding box + shadow margin): the per-frame cost is the RGBA→BGRA swizzle (a simple loop, vectorizable; consider `bytemuck`/`wide` or chunked `u32` swaps) plus the GDI blit of `w×h×4` bytes. **[UNVERIFIED: actual frame cost on target hardware — measure with a frame-time counter; if the swizzle shows up in profiles, do the swizzle in the renderer by rendering directly into a BGRA-ordered buffer or swizzle with u32 chunks]**
- Windows 11 centered taskbar / rounded corners do not affect a `WS_POPUP` layered window. No `DwmSetWindowAttribute` call is required for normal operation.
- If the cat ever needs to be visible over fullscreen games: topmost layered windows typically still render over fullscreen exclusive apps only in windowed/borderless modes; true exclusive fullscreen may cover it. **[UNVERIFIED: behavior over exclusive fullscreen — test if this matters for the product]**

### 8.4 Frame pacing sketch

```rust
// Main thread: GetMessageW loop + 60 Hz ticker (WaitableTimer or MsgWaitForMultipleObjectsEx
// with a 16 ms timeout so tray/hotkey messages still dispatch promptly).
loop {
    // 1. drain Win32 messages (GetMessageW/PeekMessageW + DispatchMessageW) — tray, hotkey, WM_QUIT
    // 2. drain InputEvent channel from hook thread; poll GetCursorPos
    // 3. tick catcore state machine (dt), evaluate animation, render into CatCanvas (tiny-skia)
    // 4. overlay.present(canvas.pixmap().data(), phys_x, phys_y)  // atomic move+present (§8.2)
    // 5. sleep until next 16.666 ms deadline
}
```

Use `PeekMessageW` in the frame loop rather than blocking `GetMessageW` so rendering never stalls on an empty queue; block only when the app is paused/idle. Verified signature (windows 0.101.0, `Win32::UI::WindowsAndMessaging`): `PeekMessageW(lpmsg: *mut MSG, hwnd: Option<HWND>, wmsgfiltermin: u32, wmsgfiltermax: u32, wremovemsg: PEEK_MESSAGE_REMOVE_TYPE) -> BOOL` with `PM_REMOVE = PEEK_MESSAGE_REMOVE_TYPE(1)` — `while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() { … dispatch … }`. (`MsgWaitForMultipleObjectsEx`, same module, is the alternative for timer+message waiting.)

---

## Recommended architecture

**Thread layout (4 threads):**

```
┌─ main thread ─────────────────────────────────────────────────────────┐
│ • SetProcessDpiAwarenessContext(PMv2) FIRST                           │
│ • CoInitializeEx(STA)                                                 │
│ • creates overlay hwnd (§1) + tray icon (§3, MUST be this thread)     │
│ • RegisterHotKey(None, …) (§5)                                        │
│ • frame loop @60Hz: PeekMessageW pump → drain input channel →         │
│   GetCursorPos → catcore tick/render → overlay.present(pptDst) (§8)   │
│ • polls TrayIconEvent/MenuEvent receivers each frame (§3)             │
├─ hook thread ─────────────────────────────────────────────────────────┤
│ • SetWindowsHookExW(WH_MOUSE_LL) + (WH_KEYBOARD_LL), then blocking    │
│   GetMessageW loop (§2); callbacks only decode + try_send into        │
│   std::sync::mpsc::SyncSender<InputEvent> + CallNextHookEx            │
├─ volume thread ───────────────────────────────────────────────────────┤
│ • CoInitializeEx(STA); VolumeMonitor::new(); poll @4Hz (§4);          │
│   send VolumeChanged { scalar, muted } via mpsc to main               │
├─ audio ────────────────────────────────────────────────────────────────┤
│ • rodio MixerDeviceSink + Players live on whichever thread commands   │
│   them (Players are handle-based; keep the sink alive on main) (§6)   │
└───────────────────────────────────────────────────────────────────────┘
```

**Module map for `crates/catcursor`:**

| File | Contents |
|---|---|
| `src/main.rs` | entry: DPI awareness → COM → build platform → run main loop |
| `src/platform/mod.rs` | cfg(windows) module root |
| `src/platform/overlay.rs` | §1 layered window (create/present/Drop) |
| `src/platform/input.rs` | §2 hook thread + `InputEvent` channel + `GetCursorPos` polling |
| `src/platform/tray.rs` | §3 tray-icon + muda menu, event polling |
| `src/platform/volume.rs` | §4 Core Audio polling worker |
| `src/platform/hotkey.rs` | §5 RegisterHotKey + WM_HOTKEY dispatch |
| `src/platform/coords.rs` | §7 logical↔physical conversion, work area, taskbar rect, monitor info |
| `src/sound.rs` | §6 rodio engine (voices, coat rates, loop windows, fades) — mirrors Swift `SoundEngine` |
| `src/app.rs` | wires catcore state machine ↔ platform events; pause flag from hotkey/tray |

**Key data-flow rules:** hook thread never touches catcore; all state changes flow through `mpsc` channels drained on the main thread; the overlay hwnd is only touched by the main thread; coordinates convert logical↔physical only in `coords.rs`.

---

## Cargo.toml dependency snippet (verified versions, 2026-12-31)

```toml
# crates/catcursor/Cargo.toml — Windows platform layer
[dependencies]
catcore = { path = "../catcore" }
serde = { version = "1", features = ["derive"] }
serde_json = "1"

[target.'cfg(windows)'.dependencies]
# Win32 bindings — 0.101.0 verified on crates.io 2026-12-31.
# Feature notes (verified against windows-0.101.0 sources):
#  • UpdateLayeredWindow/hooks/windowing/menus/icons live in
#    Win32_UI_WindowsAndMessaging (NOT Graphics_Gdi).
#  • CreateDIBSection/CreateCompatibleDC/BLENDFUNCTION/GetDC/MonitorFromPoint/
#    GetMonitorInfoW live in Win32_Graphics_Gdi.
#  • IMMDeviceEnumerator/MMDeviceEnumerator/eRender live in Win32_Media_Audio;
#    IAudioEndpointVolume lives in Win32_Media_Audio_Endpoints (auto-includes
#    Win32_Media_Audio).
#  • IMMDevice::Activate is cfg-gated on Win32_Foundation +
#    Win32_System_Com_StructuredStorage + Win32_System_Variant — all three
#    must be listed (Win32_System_Variant does NOT come in via System_Com).
windows = { version = "0.101.0", features = [
    "Win32_Foundation",
    "Win32_Graphics_Gdi",
    "Win32_Graphics_Dwm",              # optional: DwmSetWindowAttribute (cloak etc.)
    "Win32_UI_WindowsAndMessaging",    # UpdateLayeredWindow, hooks, windows, menus, icons
    "Win32_UI_Input_KeyboardAndMouse", # RegisterHotKey, MOD_*, VK_*
    "Win32_UI_HiDpi",                  # SetProcessDpiAwarenessContext, GetDpiForWindow
    "Win32_UI_Shell",                  # Shell_NotifyIconW / ExtractIconExW (direct-tray fallback)
    "Win32_Media_Audio",               # IMMDeviceEnumerator, MMDeviceEnumerator, eRender/eConsole
    "Win32_Media_Audio_Endpoints",     # IAudioEndpointVolume, IAudioEndpointVolumeCallback
    "Win32_System_Com",                # CoInitializeEx, CoCreateInstance, CLSCTX_*, COINIT_*
    "Win32_System_Com_StructuredStorage", # PROPVARIANT — required by IMMDevice::Activate
    "Win32_System_Variant",            # VARIANT — required by IMMDevice::Activate
    "Win32_System_LibraryLoader",      # GetModuleHandleW
    "Win32_System_Threading",          # GetCurrentThreadId
] }

# Tray icon + menus — 0.29.0 / 0.22.3 verified 2026-12-31.
# MUST be created on the thread that runs the GetMessageW loop (main thread).
# muda is re-exported as tray_icon::menu; no separate muda dep needed.
# Windows backend pulls windows-sys 0.60/0.61 — coexists fine with windows 0.101.
tray-icon = "0.29.0"

# Audio — rodio 0.23.0 verified 2026-12-31 (rust-version 1.87).
# NEW API in 0.21+: DeviceSinkBuilder::open_default_sink() + Player
# (old OutputStream/Sink::try_new examples are outdated).
# mp3 = symphonia-mp3; playback = cpal backend.
rodio = { version = "0.23.0", default-features = false, features = ["playback", "mp3"] }

# Optional: faster RGBA->BGRA swizzle if profiling shows it matters [UNVERIFIED need]
# bytemuck = "1"
```

**Not included (deliberately):** `kira` (fallback audio engine if rodio 0.23 disappoints — §6.4), `winit`/`tao` (we run a raw Win32 loop; tray-icon integration with a raw loop is [UNVERIFIED — spike early, fallback §3.4]), `windows-sys` (only needed transitively via tray-icon).

---

### Unverified-items summary (re-verify during implementation)

1. tray-icon 0.29.0 running on a **raw `GetMessageW` loop** (not winit/tao) — source-inspected only (§3.2); fallback: direct `Shell_NotifyIconW` (§3.4).
2. `SetWindowsHookExW` `hmod`: `None` vs exe `HINSTANCE` for LL hooks (§2.2).
3. Runtime toggling of `WS_EX_TRANSPARENT` on Win11 (§1.3).
4. rodio 0.23 `Speed` resampling quality/CPU and default sink latency (§6.4); overlay visibility over exclusive-fullscreen apps (§8.3); per-frame ULW cost at 60 Hz for the chosen window size (§1.7, §8.3) — measure on target hardware. (The volume-callback path via `IAudioEndpointVolumeCallback` is not needed if polling is used; `PeekMessageW`/`PM_REMOVE` signatures are now verified, §8.4.)
5. `Shell_SecondaryTrayWnd` secondary-taskbar class name on the target Win11 build (§7.3); runtime `WS_EX_TRANSPARENT` toggling behavior on Win11 24H2+ (§1.3); how often the topmost z-order needs re-asserting (§1.5).
