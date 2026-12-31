//! Windows coordinate conversion + screen geometry.
//!
//! **Physical space (Win32):** origin at the top-left of the primary monitor, Y axis
//! **down**, in physical pixels; X can be negative for monitors left of the primary.
//! **catcore logical space:** Cocoa style — origin at the **bottom-left of the primary
//! monitor**, Y axis **up**, in **device-independent points** (96 DPI based), exactly
//! like the Swift original's `NSScreen` points + backing-scale model.
//!
//! With `s = primary DPI / 96` and `H` = primary monitor height in physical pixels:
//! ```text
//! logical_x = physical_x / s
//! logical_y = (H - physical_y) / s
//! physical_x = logical_x * s
//! physical_y = H - logical_y * s
//! ```
//!
//! This keeps every consumer consistent: `app.rs` renders sprites at
//! `logical_size * scale_factor` device pixels, and the state machine models the cat in
//! the same point units. (Multi-monitor mixes of different DPIs are approximated with
//! the primary monitor's scale — documented limitation for v1.)
//!
//! Requires per-monitor DPI awareness to be set BEFORE any of these are called
//! (`SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)` — done in
//! `run()`), otherwise GetSystemMetrics/GetDpiForSystem return scaled values.

use std::sync::OnceLock;

use catcore::geom::{Point, Rect};
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetSystemMetrics, GetWindowRect, SystemParametersInfoW, SM_CXSCREEN,
    SM_CYSCREEN, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

fn primary_size_physical() -> (i32, i32) {
    static SIZE: OnceLock<(i32, i32)> = OnceLock::new();
    *SIZE.get_or_init(|| unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) })
}

/// Primary monitor height in physical pixels (`H` in the conversion above).
pub fn primary_height_physical() -> i32 {
    primary_size_physical().1
}

/// Primary monitor DPI scale (device pixels per logical point), e.g. 1.0 / 1.25 / 1.5 / 2.0.
pub fn dpi_scale() -> f64 {
    let dpi = unsafe { GetDpiForSystem() };
    if dpi == 0 {
        1.0
    } else {
        dpi as f64 / 96.0
    }
}

/// Converts a physical Win32 point to catcore logical coordinates (points, Y-up).
#[inline]
pub fn logical_from_physical(x: i32, y: i32) -> Point {
    let s = dpi_scale();
    Point::new(
        x as f64 / s,
        (primary_height_physical() - y) as f64 / s,
    )
}

/// Converts a catcore logical point (points, Y-up) to a physical Win32 point.
#[inline]
pub fn physical_from_logical(p: Point) -> (i32, i32) {
    let s = dpi_scale();
    (
        (p.x * s).round() as i32,
        primary_height_physical() - (p.y * s).round() as i32,
    )
}

/// Primary display work area (excludes the taskbar) in **physical** coordinates
/// as `(x, y_top, width, height)` — note `y_top` is the top edge in Y-down space.
pub fn primary_work_area_physical() -> (i32, i32, i32, i32) {
    unsafe {
        let mut rect = RECT::default();
        let result = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut rect as *mut RECT as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        if result.is_ok() {
            (
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
            )
        } else {
            let (w, h) = primary_size_physical();
            (0, 0, w, h)
        }
    }
}

/// Primary display work area in catcore **logical** coordinates (points, Y-up rect).
pub fn primary_work_area_logical() -> Rect {
    let (x, y_top, w, h) = primary_work_area_physical();
    let s = dpi_scale();
    let height = primary_height_physical();
    // Physical top edge y_top maps to logical y = (H - y_top)/s; the rect's bottom edge
    // in logical space is (H - (y_top + h))/s.
    Rect::new(
        x as f64 / s,
        (height - (y_top + h)) as f64 / s,
        w as f64 / s,
        h as f64 / s,
    )
}

/// Full primary monitor bounds in logical coordinates (points).
pub fn primary_screen_frame_logical() -> Rect {
    let (w, h) = primary_size_physical();
    let s = dpi_scale();
    Rect::new(0.0, 0.0, w as f64 / s, h as f64 / s)
}

/// Taskbar (`Shell_TrayWnd`) rectangle in **physical** coordinates, if found.
pub fn taskbar_rect_physical() -> Option<(i32, i32, i32, i32)> {
    unsafe {
        let hwnd = FindWindowW(windows::core::w!("Shell_TrayWnd"), None).ok()?;
        let mut rect = RECT::default();
        GetWindowRect(hwnd, &mut rect).ok()?;
        Some((rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top))
    }
}

/// Taskbar rectangle in catcore **logical** coordinates (points, Y-up rect), if found.
pub fn taskbar_rect_logical() -> Option<Rect> {
    let (x, y_top, w, h) = taskbar_rect_physical()?;
    let s = dpi_scale();
    let height = primary_height_physical();
    Some(Rect::new(
        x as f64 / s,
        (height - (y_top + h)) as f64 / s,
        w as f64 / s,
        h as f64 / s,
    ))
}
