//! Windows layered-window overlay: the cat sprite window and the pointer-dot window.
//!
//! Implements `docs/research-windows.md` §1 (borderless, per-pixel-alpha, click-through,
//! always-on-top window) and §8 (atomic move+present via `UpdateLayeredWindow` with
//! `pptDst` — no per-frame `SetWindowPos`, so the compositor never observes an
//! intermediate state and fast cursor motion stays flicker-free).
//!
//! ## Presentation pipeline (per frame)
//!
//! 1. `catcore` renders a [`FrameImage`]: premultiplied RGBA bytes in top-down row order
//!    (tiny-skia native layout) plus the sprite **center** in catcore logical coordinates
//!    (Cocoa style: origin bottom-left of the primary monitor, Y up).
//! 2. The center is converted to physical Win32 pixels (origin top-left, Y down) via
//!    [`coords::physical_from_logical`]; the window top-left is
//!    `center_physical - (width / 2, height / 2)` and the window size is the frame's
//!    device size in physical pixels.
//! 3. Pixels are swizzled RGBA → BGRA ([`swizzle_rgba_to_bgra`]) into a top-down 32bpp
//!    DIB section (negative `biHeight`) selected into a memory DC, recreated whenever the
//!    frame size changes. Alpha is already premultiplied by tiny-skia and passes through
//!    unchanged.
//! 4. A single `UpdateLayeredWindow` call with `pptDst` set moves **and** presents
//!    atomically, with `BLENDFUNCTION { AC_SRC_OVER, AC_SRC_ALPHA }` and `ULW_ALPHA`.
//!
//! ## Window characteristics
//!
//! Both windows are `WS_POPUP` with
//! `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST`:
//! never focusable, no taskbar button / Alt-Tab entry, always on top, and fully
//! click-through — all pet reactions come from the global hooks, never from window
//! messages (§1.3). `WM_NCHITTEST` additionally returns `HTTRANSPARENT` as
//! belt-and-braces. Windows are created hidden (no `WS_VISIBLE`) and shown with
//! `SW_SHOWNOACTIVATE` plus a topmost `SetWindowPos(..., SWP_NOACTIVATE)` on the
//! hide→present transition only, so they never steal focus.
//!
//! ## Threading
//!
//! `OverlayWindow` holds raw Win32 handles and is therefore `!Send`/`!Sync` by
//! construction: create it on, and only touch it from, the main thread that runs the
//! message loop (the "Recommended architecture" in the research doc already mandates
//! this). The caller must have set per-monitor DPI awareness (PMv2) **before** `new()` —
//! it is process-wide and must precede any HWND creation (§7.1).

use std::sync::OnceLock;

use catcore::corner_play::{CornerEnvironment, CornerPlayGeometry, DockOrientation};
use catcore::geom::Rect;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, COLORREF, ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT,
    POINT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, SelectObject, AC_SRC_ALPHA,
    AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP,
    HDC, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SetWindowPos, ShowWindow,
    UpdateLayeredWindow, CS_HREDRAW, CS_VREDRAW, HTTRANSPARENT, HWND_TOPMOST, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WM_ERASEBKGND,
    WM_NCHITTEST, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use super::coords;
use crate::app::FrameImage;

/// Window class shared by both overlay windows; registered once per process.
const OVERLAY_CLASS: PCWSTR = w!("CatCursorOverlay");

/// Estimated number of taskbar buttons fed to
/// [`CornerPlayGeometry::build_estimated_dock_layout`] by
/// [`OverlayWindow::corner_environment`].
///
/// No API is wired up to enumerate real taskbar buttons (that would need IUIAutomation
/// over the taskbar), so the icon count is a guess. The estimate centers the icons along
/// the taskbar, which matches the Windows 11 centered taskbar reasonably well; when the
/// estimate is inapplicable (e.g. an auto-hidden taskbar leaves no work-area inset) the
/// icon list is empty and corner play degrades to resting. See
/// [`OverlayWindow::corner_environment`].
const ESTIMATED_TASKBAR_ICON_COUNT: i32 = 12;

/// Window procedure shared by both overlay windows.
///
/// Deliberately minimal: the overlay never takes input (all reactions come from the
/// global hooks, §2), never erases its background (content is presented exclusively via
/// `UpdateLayeredWindow`), and reports itself transparent for hit-testing as a
/// complement to `WS_EX_TRANSPARENT` (§1.3).
///
/// Unlike the §1.6 sketch this does **not** call `PostQuitMessage` on `WM_DESTROY`: two
/// windows share this proc and quit is owned by the main loop / tray, not by either
/// overlay window.
unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        // Presented via UpdateLayeredWindow — never let the system erase the background.
        WM_ERASEBKGND => LRESULT(1),
        // Extra click-through safety on top of WS_EX_TRANSPARENT (§1.3).
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Registers the shared overlay window class exactly once per process (§1.2).
fn register_overlay_class(hinstance: HINSTANCE) -> Result<(), String> {
    static REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();
    REGISTERED
        .get_or_init(|| {
            let class = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(overlay_wnd_proc),
                hInstance: hinstance,
                lpszClassName: OVERLAY_CLASS,
                // hbrBackground stays null: prevents erase-background flicker (§1.2).
                ..Default::default()
            };
            // SAFETY: `class` is a fully initialized WNDCLASSW; the class name is a
            // static wide string and the wnd proc is a valid function pointer.
            let atom = unsafe { RegisterClassW(&class) };
            if atom != 0 {
                return Ok(());
            }
            // SAFETY: GetLastError has no preconditions.
            let err = unsafe { GetLastError() };
            if err == ERROR_CLASS_ALREADY_EXISTS {
                // Same class registered earlier in this process — identical and usable.
                Ok(())
            } else {
                Err(format!("RegisterClassW(\"CatCursorOverlay\") failed: {err:?}"))
            }
        })
        .clone()
}

/// Copies premultiplied RGBA pixels to BGRA byte order (swaps bytes 0 and 2 of each
/// 4-byte pixel; green and alpha are unchanged), as required by 32bpp DIB sections
/// (§1.4). Alpha is already premultiplied by tiny-skia and must NOT be modified.
///
/// Pure and panic-free: incomplete trailing pixels and length mismatches are handled by
/// zipping over complete 4-byte chunks only (the shorter side wins).
fn swizzle_rgba_to_bgra(src: &[u8], dst: &mut [u8]) {
    for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
        d[0] = s[2];
        d[1] = s[1];
        d[2] = s[0];
        d[3] = s[3];
    }
}

/// Determines the corner-play [`DockOrientation`] from which screen edge the taskbar
/// occupies, given the primary screen frame and the taskbar rect (both logical).
///
/// Horizontal taskbars (wider than tall) sit on the top or bottom edge; vertical ones on
/// the left or right edge (whichever side edge they hug). `DockOrientation` models the
/// macOS Dock and has no `Top` variant, so a top-edge taskbar falls back to `Bottom` —
/// the corner-play geometry then finds no bottom work-area inset and degrades to resting.
fn dock_orientation_for_taskbar(screen: Rect, taskbar: Rect) -> DockOrientation {
    let screen = screen.standardized();
    let tb = taskbar.standardized();
    if tb.width >= tb.height {
        // Horizontal taskbar: bottom is the native case; top maps to the Bottom default.
        DockOrientation::Bottom
    } else {
        // Vertical taskbar: whichever side edge it hugs.
        let dist_left = (tb.min_x() - screen.min_x()).abs();
        let dist_right = (screen.max_x() - tb.max_x()).abs();
        if dist_left <= dist_right {
            DockOrientation::Left
        } else {
            DockOrientation::Right
        }
    }
}

/// A top-down 32bpp DIB section selected into a memory DC — the pixel buffer that
/// `UpdateLayeredWindow` uploads each frame (§1.4).
struct DibSurface {
    dib: HBITMAP,
    /// Bitmap that was selected into the DC before ours; restored before deletion.
    old_obj: HGDIOBJ,
    /// DIB byte buffer: BGRA, premultiplied, top-down, `width * height * 4` bytes.
    bits: *mut u8,
    width: i32,
    height: i32,
}

/// Releases a DIB surface: deselects it from `mem_dc`, then deletes the bitmap.
fn destroy_surface(mem_dc: HDC, surface: DibSurface) {
    // SAFETY: `mem_dc` is the memory DC the DIB is selected into and `old_obj` is the
    // bitmap that was selected before it, so after SelectObject the DIB is no longer in
    // use by the DC and can be deleted. Both handles are owned by the caller.
    unsafe {
        let _ = SelectObject(mem_dc, surface.old_obj);
        let _ = DeleteObject(surface.dib.into());
    }
}

/// One borderless, click-through, always-on-top layered window plus its presentation
/// surface. All methods must be called from the thread that created the window.
struct LayeredSpriteWindow {
    hwnd: HWND,
    mem_dc: HDC,
    /// `None` until the first present creates a DIB sized to the frame.
    surface: Option<DibSurface>,
    /// Tracks our own show/hide calls so a present can re-show after `hide`.
    visible: bool,
}

impl LayeredSpriteWindow {
    /// Creates a hidden 1x1 layered window; the first present sizes it via
    /// `UpdateLayeredWindow`. `register_overlay_class` must have run already.
    fn create(hinstance: HINSTANCE, window_name: PCWSTR) -> Result<Self, String> {
        // SAFETY: the class was registered with this hinstance; all styles are valid
        // constants; no parent, menu or create-params. Deliberately no WS_VISIBLE.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST,
                OVERLAY_CLASS,
                window_name,
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(hinstance),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW(overlay) failed: {e}"))?;

        // SAFETY: CreateCompatibleDC(None) returns a memory DC compatible with the
        // screen; the result is checked for null below.
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        if mem_dc.0.is_null() {
            // SAFETY: `hwnd` is the valid window created above; teardown must not fail.
            let _ = unsafe { DestroyWindow(hwnd) };
            return Err("CreateCompatibleDC failed (null HDC)".to_string());
        }

        Ok(Self { hwnd, mem_dc, surface: None, visible: false })
    }

    /// Ensures the DIB surface matches `width` x `height`, recreating it when the size
    /// changed (§1.4: 32bpp, BI_RGB, negative biHeight = top-down rows).
    fn ensure_surface(&mut self, width: i32, height: i32) -> Result<(), String> {
        if let Some(surface) = &self.surface {
            if surface.width == width && surface.height == height {
                return Ok(());
            }
        }
        if let Some(old) = self.surface.take() {
            destroy_surface(self.mem_dc, old);
        }

        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // negative => top-down: row 0 is the TOP row (§1.4)
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: `bmi` is a valid BITMAPINFO describing a 32bpp top-down DIB; `bits` is
        // a valid out-pointer; no section handle (the system allocates the memory).
        let dib = unsafe {
            CreateDIBSection(Some(self.mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
        }
        .map_err(|e| format!("CreateDIBSection({width}x{height}) failed: {e}"))?;
        if bits.is_null() {
            // SAFETY: `dib` was just created and is not selected into any DC yet.
            let _ = unsafe { DeleteObject(dib.into()) };
            return Err("CreateDIBSection returned a null bit buffer".to_string());
        }
        // SAFETY: `mem_dc` is our memory DC and `dib` a valid HBITMAP; SelectObject
        // returns the previously selected bitmap, which we restore on teardown.
        let old_obj = unsafe { SelectObject(self.mem_dc, dib.into()) };
        self.surface = Some(DibSurface {
            dib,
            old_obj,
            bits: bits as *mut u8,
            width,
            height,
        });
        Ok(())
    }

    /// Shows the window without activating it and re-asserts the topmost z-order.
    /// No-op when already visible. Runs only on the hide→present transition — never per
    /// frame (§8.2: per-frame geometry goes through `UpdateLayeredWindow` alone).
    fn show_if_hidden(&mut self) {
        if self.visible {
            return;
        }
        // SAFETY: `self.hwnd` is a valid window owned by this struct. SW_SHOWNOACTIVATE
        // and SWP_NOACTIVATE guarantee it never takes foreground or keyboard focus.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        self.visible = true;
    }

    /// Hides the window (`SW_HIDE`). The next `try_present` shows it again.
    fn hide(&mut self) {
        if !self.visible {
            return;
        }
        // SAFETY: `self.hwnd` is a valid window owned by this struct.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.visible = false;
    }

    /// Swizzles `frame` into the DIB and atomically moves + presents the window with one
    /// `UpdateLayeredWindow` call whose `pptDst` is the physical top-left (§8).
    fn try_present(&mut self, frame: &FrameImage) -> Result<(), String> {
        let width =
            i32::try_from(frame.width).map_err(|_| "frame width out of range".to_string())?;
        let height =
            i32::try_from(frame.height).map_err(|_| "frame height out of range".to_string())?;
        if width <= 0 || height <= 0 {
            return Err("frame has zero size".to_string());
        }
        self.ensure_surface(width, height)?;

        // Physical top-left = physical center - (w/2, h/2); in Y-down physical space
        // subtracting half the size from the center yields the top-left corner.
        let (center_x, center_y) = coords::physical_from_logical(frame.logical_center);
        let x = center_x - width / 2;
        let y = center_y - height / 2;

        {
            let surface = self
                .surface
                .as_ref()
                .ok_or_else(|| "DIB surface missing after ensure_surface".to_string())?;
            let len = (width as usize) * (height as usize) * 4;
            // SAFETY: `surface.bits` points to the DIB section created in
            // `ensure_surface` with exactly `width * height * 4` bytes. The surface is
            // owned by `self` and is neither reallocated nor freed while this slice is
            // in use (no `&mut self` method runs in between).
            let dst = unsafe { std::slice::from_raw_parts_mut(surface.bits, len) };
            if frame.pixels.len() != len {
                // Defensive: the FrameImage contract is width*height*4 RGBA bytes.
                // Never present stale bytes from a previous frame if it is violated.
                dst.fill(0);
            }
            swizzle_rgba_to_bgra(&frame.pixels, dst);
        }

        let pt_dst = POINT { x, y };
        let size = SIZE { cx: width, cy: height };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: all pointers reference stack values that outlive the call; `mem_dc`
        // has the DIB selected; `hwnd` is our layered (WS_EX_LAYERED) window. `pptDst`
        // makes this single call an atomic move+present (§8.2).
        let result = unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                None, // hdcdst: None = screen DC
                Some(&pt_dst as *const POINT),
                Some(&size as *const SIZE),
                Some(self.mem_dc),
                Some(&pt_src as *const POINT),
                COLORREF(0),
                Some(&blend as *const BLENDFUNCTION),
                ULW_ALPHA,
            )
        };
        result.map_err(|e| format!("UpdateLayeredWindow failed: {e}"))?;

        // Reveal only after the first content is in place, so a stale/empty frame is
        // never shown; the no-activate flags guarantee no focus steal.
        self.show_if_hidden();
        Ok(())
    }
}

impl Drop for LayeredSpriteWindow {
    fn drop(&mut self) {
        // SAFETY: `hwnd` and `mem_dc` are owned by this struct and were validated at
        // creation. The window is destroyed first so no further window messages can
        // reference the GDI objects released afterwards.
        unsafe {
            if !self.hwnd.0.is_null() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
        if let Some(surface) = self.surface.take() {
            destroy_surface(self.mem_dc, surface);
        }
        // SAFETY: `mem_dc` is our own memory DC, valid until deleted here.
        unsafe {
            if !self.mem_dc.0.is_null() {
                let _ = DeleteDC(self.mem_dc);
            }
        }
    }
}

/// The Windows overlay: two layered windows — the cat sprite and the pointer dot —
/// presented per frame via `UpdateLayeredWindow` (see module docs).
///
/// `!Send`/`!Sync` by construction (raw Win32 handles): keep it on the main thread that
/// created it and runs the message loop.
pub struct OverlayWindow {
    cat: LayeredSpriteWindow,
    dot: LayeredSpriteWindow,
}

impl OverlayWindow {
    /// Creates BOTH overlay windows (cat + dot), hidden. The caller must already have set
    /// per-monitor DPI awareness (PMv2) — it is process-wide and must precede any HWND
    /// creation (§7.1). Must be called on the main thread that will run the message loop.
    pub fn new() -> Result<OverlayWindow, String> {
        // SAFETY: GetModuleHandleW(None) returns the executable's own module handle; it
        // has no preconditions.
        let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None) }
            .map_err(|e| format!("GetModuleHandleW(null) failed: {e}"))?
            .into();
        register_overlay_class(hinstance)?;
        // If `dot` creation fails, `cat` is dropped and its window/DC are released.
        let cat = LayeredSpriteWindow::create(hinstance, w!("cat-cursor"))?;
        let dot = LayeredSpriteWindow::create(hinstance, w!("cat-cursor-dot"))?;
        Ok(OverlayWindow { cat, dot })
    }

    /// Primary-monitor DPI scale (device pixels per logical point), e.g. 1.0 / 1.25 / 2.0.
    ///
    /// Uses `GetDpiForSystem` (the system/primary-monitor DPI of a PMv2 process) rather
    /// than `GetDpiForWindow`, because catcore's logical coordinate space is defined
    /// relative to the *primary* monitor (see `coords`) and must not change when the cat
    /// follows the cursor onto a secondary monitor with a different DPI. Evaluated live
    /// (cheap) so a system DPI change is picked up without recreating the overlay.
    pub fn scale_factor(&self) -> f64 {
        // SAFETY: GetDpiForSystem has no preconditions; it returns 0 only on failure,
        // in which case we fall back to 96 (100% scale).
        let dpi = unsafe { GetDpiForSystem() };
        if dpi == 0 {
            1.0
        } else {
            dpi as f64 / 96.0
        }
    }

    /// Presents the cat sprite: the window is placed at
    /// `physical_from_logical(frame.logical_center) - (w/2, h/2)` with size
    /// `frame.width x frame.height` device pixels, moved and presented in ONE atomic
    /// `UpdateLayeredWindow` call (§8). Shows the window again after [`Self::hide_cat`].
    ///
    /// Presentation errors are swallowed: a failed frame is skipped and the next frame
    /// retries (the required signature returns no `Result`).
    pub fn present_cat(&mut self, frame: &FrameImage) {
        let _ = self.cat.try_present(frame);
    }

    /// Hides the cat overlay (`SW_HIDE`); the next [`Self::present_cat`] shows it again.
    pub fn hide_cat(&mut self) {
        self.cat.hide();
    }

    /// Presents the pointer-dot sprite, positioned like [`Self::present_cat`]. Shows the
    /// window again after [`Self::hide_dot`].
    pub fn present_dot(&mut self, frame: &FrameImage) {
        let _ = self.dot.try_present(frame);
    }

    /// Hides the pointer dot (`SW_HIDE`); the next [`Self::present_dot`] shows it again.
    pub fn hide_dot(&mut self) {
        self.dot.hide();
    }

    /// The cat window's HWND, e.g. for hotkey/tray message routing if needed.
    #[allow(dead_code)] // available for message routing; hotkey/tray use their own queues
    pub fn cat_hwnd(&self) -> HWND {
        self.cat.hwnd
    }

    /// Builds the corner-play environment from the primary monitor's work area, screen
    /// frame and the **live** taskbar rect (`Shell_TrayWnd`, re-read on every call — do
    /// not cache it across taskbar moves / auto-hide changes, §7.3). Returns `None` when
    /// no taskbar window is found.
    ///
    /// Windows approximations (no macOS-Dock equivalent exists):
    /// * `dock_orientation` comes from which screen edge the taskbar occupies
    ///   ([`dock_orientation_for_taskbar`]); a top-edge taskbar maps to `Bottom` because
    ///   `DockOrientation` has no `Top` variant.
    /// * `dock_rect` is the **real** taskbar rect — catcore uses it for
    ///   "pointer over dock → cat yields", where real geometry beats an estimate.
    /// * `dock_icons` are **estimated** with
    ///   [`CornerPlayGeometry::build_estimated_dock_layout`], using the taskbar thickness
    ///   as the tile size and [`ESTIMATED_TASKBAR_ICON_COUNT`] as the icon count (no
    ///   taskbar-button enumeration API is wired up). When the estimate is inapplicable
    ///   — e.g. an auto-hidden taskbar leaves no work-area inset — the list is empty and
    ///   corner play degrades to resting (`CornerEnvironment::is_dock_visible` = false).
    pub fn corner_environment(&self) -> Option<CornerEnvironment> {
        let work = coords::primary_work_area_logical();
        let screen = coords::primary_screen_frame_logical();
        let taskbar = coords::taskbar_rect_logical()?.standardized();
        if taskbar.width <= 0.0 || taskbar.height <= 0.0 {
            // Degenerate rect — treat as "no taskbar".
            return None;
        }
        let orientation = dock_orientation_for_taskbar(screen, taskbar);
        let tile_size = match orientation {
            DockOrientation::Bottom => taskbar.height,
            DockOrientation::Left | DockOrientation::Right => taskbar.width,
        };
        let icons = CornerPlayGeometry::build_estimated_dock_layout(
            screen,
            work,
            orientation,
            tile_size,
            ESTIMATED_TASKBAR_ICON_COUNT,
        )
        .map(|(_, icons)| icons)
        .unwrap_or_default();
        Some(CornerEnvironment::new(
            work,
            Some(screen),
            orientation,
            Some(taskbar),
            icons,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swizzle_swaps_red_and_blue_and_preserves_alpha() {
        // One pixel R=0x11 G=0x22 B=0x33 A=0x44 -> B G R A byte order.
        let src = [0x11u8, 0x22, 0x33, 0x44];
        let mut dst = [0u8; 4];
        swizzle_rgba_to_bgra(&src, &mut dst);
        assert_eq!(dst, [0x33, 0x22, 0x11, 0x44]);
    }

    #[test]
    fn swizzle_handles_multiple_pixels() {
        let src: Vec<u8> = (0..8u8).collect(); // pixels [0,1,2,3] and [4,5,6,7]
        let mut dst = vec![0u8; 8];
        swizzle_rgba_to_bgra(&src, &mut dst);
        assert_eq!(dst, vec![2, 1, 0, 3, 6, 5, 4, 7]);
    }

    #[test]
    fn swizzle_keeps_premultiplied_channels_scaled() {
        // 50%-alpha red, premultiplied: r=0x80 a=0x80. Only the byte ORDER changes;
        // premultiplied values must pass through untouched (§1.4).
        let src = [0x80u8, 0x00, 0x00, 0x80];
        let mut dst = [0u8; 4];
        swizzle_rgba_to_bgra(&src, &mut dst);
        assert_eq!(dst, [0x00, 0x00, 0x80, 0x80]);
    }

    #[test]
    fn swizzle_tolerates_empty_and_mismatched_lengths() {
        let mut dst = [0xAAu8; 8];
        swizzle_rgba_to_bgra(&[], &mut dst);
        assert_eq!(dst, [0xAAu8; 8]);

        // Shorter src: only complete pixels are written, the rest is untouched.
        let mut dst2 = [0xAAu8; 8];
        swizzle_rgba_to_bgra(&[1, 2, 3, 4], &mut dst2);
        assert_eq!(dst2, [3, 2, 1, 4, 0xAA, 0xAA, 0xAA, 0xAA]);

        // Trailing partial pixel in src is ignored (chunks_exact).
        let mut dst3 = [0u8; 4];
        swizzle_rgba_to_bgra(&[1, 2, 3, 4, 5, 6], &mut dst3);
        assert_eq!(dst3, [3, 2, 1, 4]);
    }

    #[test]
    fn dock_orientation_detects_the_taskbar_edge() {
        let screen = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        // Bottom taskbar: full width, short (logical Y-up: y 0..48).
        assert_eq!(
            dock_orientation_for_taskbar(screen, Rect::new(0.0, 0.0, 1920.0, 48.0)),
            DockOrientation::Bottom
        );
        // Top taskbar: no Top variant — documented fallback is Bottom.
        assert_eq!(
            dock_orientation_for_taskbar(screen, Rect::new(0.0, 1032.0, 1920.0, 48.0)),
            DockOrientation::Bottom
        );
        // Left vertical taskbar.
        assert_eq!(
            dock_orientation_for_taskbar(screen, Rect::new(0.0, 0.0, 64.0, 1080.0)),
            DockOrientation::Left
        );
        // Right vertical taskbar.
        assert_eq!(
            dock_orientation_for_taskbar(screen, Rect::new(1856.0, 0.0, 64.0, 1080.0)),
            DockOrientation::Right
        );
    }
}
