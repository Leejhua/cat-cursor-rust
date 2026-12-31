//! Tray icon (StatusNotifierItem) on Linux/KDE Plasma, via `tray-icon` 0.29 with the pure-Rust
//! `ksni` backend (no GTK) and `muda` menus — the same cross-platform API the Windows port uses.
//!
//! **Event-loop / threading model (verified against the crate sources).** No async runtime or
//! external event loop is required from the caller:
//! * `tray-icon`'s ksni backend (`platform_impl/ksni/mod.rs`) builds the SNI service with
//!   `ksni::blocking::TrayMethods::spawn()`, which runs the D-Bus service on its **own** thread,
//!   plus a "menu-watcher" thread that refreshes the menu on change. `TrayIconBuilder::build()`
//!   is non-blocking and may be called from any thread.
//! * On Linux with the `snapshot` feature (no `gtk3`/`gtk4`), `muda` uses its `noop` backend —
//!   menus are pure data and can be created on any thread with no initialization.
//! * Menu clicks surface as `muda::MenuEvent { id }` on the global `MenuEvent::receiver()`
//!   crossbeam channel (the ksni backend routes SNI menu activation through the muda snapshot's
//!   `activate` closure, which sends the item's `MenuId`). [`Tray::drain`] polls that channel
//!   each frame and maps ids to [`TrayAction`]s.
//!
//! The `TrayIcon` is stored in [`Tray`] and must be kept alive — dropping it shuts down the SNI
//! service and removes the icon.
//!
//! Note: per the StatusNotifierItem spec, KDE shows the menu on **right-click** (ContextMenu);
//! left-click ("Activate") is delivered as a `TrayIconEvent::Click` on
//! `TrayIconEvent::receiver()`, which the integrator may handle if desired (e.g. to toggle pause
//! or call `TrayIcon::show_menu()`). Check-item *initial* states are defaults — this contract
//! (`new` + `drain`) has no method to push live settings into the menu; add one if the
//! integrator wants checkmarks to track external settings changes.

use std::collections::HashMap;

use catcore::corner_play::CornerActivityKind;
use catcore::localization::{AppLanguage, AppStrings};
use catcore::types::{CatClip, CatCoat, CatSoundCategory, CursorFollowMode, PointerDotStyle};
use tray_icon::menu::{
    CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu,
};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::platform::TrayAction;

/// Tray icon pixel size (width == height).
const ICON_SIZE: u32 = 32;
/// Amber brand color #EAB73C.
const AMBER: [u8; 4] = [0xEA, 0xB7, 0x3C, 0xFF];

/// A running tray icon + its menu. Drains menu actions via [`Tray::drain`].
pub struct Tray {
    /// Kept alive for the whole app lifetime; dropping it removes the tray icon.
    #[allow(dead_code)]
    icon: TrayIcon,
    /// Maps a menu-item id (the string passed to `with_id`) to the action it emits.
    actions: HashMap<String, TrayAction>,
}

impl Tray {
    /// Builds the tray icon and its menu. `strings` provides the UI labels.
    pub fn new(strings: &AppStrings) -> Result<Tray, String> {
        let image = build_icon()?;
        let (menu, actions) = build_menu(strings)?;
        let icon = TrayIconBuilder::new()
            .with_id("org.catcursor.app")
            .with_menu(Box::new(menu))
            .with_icon(image)
            .with_tooltip(strings.app_name())
            .with_title(strings.app_name())
            .build()
            .map_err(|e| format!("failed to create tray icon (is a StatusNotifierWatcher running?): {e}"))?;
        Ok(Tray { icon, actions })
    }

    /// Drains pending tray-menu actions into `out` (called once per frame by the run loop).
    pub fn drain(&mut self, out: &mut Vec<TrayAction>) {
        for ev in MenuEvent::receiver().try_iter() {
            if let Some(action) = self.actions.get(ev.id.as_ref()) {
                out.push(*action);
            }
        }
    }
}

/// Builds the whole menu and the id → [`TrayAction`] map in one pass.
fn build_menu(strings: &AppStrings) -> Result<(Menu, HashMap<String, TrayAction>), String> {
    let lang = strings.language;
    let menu = Menu::new();
    let mut actions: HashMap<String, TrayAction> = HashMap::new();

    // --- Pause (check item) ---
    let pause_id = "pause".to_string();
    let pause = CheckMenuItem::with_id(pause_id.as_str(), strings.pause(), true, false, None);
    menu.append(&pause).map_err(menu_err)?;
    actions.insert(pause_id, TrayAction::TogglePause);
    menu.append(&PredefinedMenuItem::separator()).map_err(menu_err)?;

    // --- Coat submenu ---
    let coat_menu = Submenu::with_id("coat", strings.coat_title(), true);
    for coat in CatCoat::ALL {
        let id = format!("coat.{}", coat.as_str());
        let item = MenuItem::with_id(id.as_str(), coat.localized_name(lang), true, None);
        coat_menu.append(&item).map_err(menu_err)?;
        actions.insert(id, TrayAction::SetCoat(coat));
    }
    menu.append(&coat_menu).map_err(menu_err)?;

    // --- Follow-mode submenu ---
    let follow_menu = Submenu::with_id("follow", tr(strings, "跟随模式", "Follow mode"), true);
    for mode in CursorFollowMode::ALL {
        let id = format!("follow.{}", mode.as_str());
        let item = MenuItem::with_id(id.as_str(), mode.localized_name(lang), true, None);
        follow_menu.append(&item).map_err(menu_err)?;
        actions.insert(id, TrayAction::SetFollowMode(mode));
    }
    menu.append(&follow_menu).map_err(menu_err)?;

    // --- Pointer-dot submenu ---
    let dot_menu = Submenu::with_id("dot", strings.target_dot(), true);
    for style in PointerDotStyle::ALL {
        let id = format!("dot.{}", style.as_str());
        let item = MenuItem::with_id(id.as_str(), style.localized_name(lang), true, None);
        dot_menu.append(&item).map_err(menu_err)?;
        actions.insert(id, TrayAction::SetPointerDotStyle(style));
    }
    menu.append(&dot_menu).map_err(menu_err)?;
    menu.append(&PredefinedMenuItem::separator()).map_err(menu_err)?;

    // --- Sound submenu: master + per-category check items ---
    let sound_menu = Submenu::with_id("sound", strings.sound_effects_title(), true);
    let master_id = "sound.master".to_string();
    let master =
        CheckMenuItem::with_id(master_id.as_str(), tr(strings, "声音", "Sound"), true, true, None);
    sound_menu.append(&master).map_err(menu_err)?;
    actions.insert(master_id, TrayAction::ToggleMasterSound);
    for cat in CatSoundCategory::ALL {
        let id = format!("sound.{}", cat.as_str());
        let item = CheckMenuItem::with_id(id.as_str(), cat.localized_name(lang), true, true, None);
        sound_menu.append(&item).map_err(menu_err)?;
        actions.insert(id, TrayAction::ToggleSoundCategory(cat));
    }
    menu.append(&sound_menu).map_err(menu_err)?;

    // --- "Play clip" submenu ---
    let clip_menu = Submenu::with_id("clip", tr(strings, "播放动画", "Play clip"), true);
    for clip in CatClip::ALL {
        let id = format!("clip.{}", clip.as_str());
        let item = MenuItem::with_id(id.as_str(), clip.localized_name(lang), true, None);
        clip_menu.append(&item).map_err(menu_err)?;
        actions.insert(id, TrayAction::TriggerClip(clip));
    }
    menu.append(&clip_menu).map_err(menu_err)?;

    // --- Corner-activities submenu ---
    let corner_menu = Submenu::with_id("corner", strings.corner_play_title(), true);
    for kind in CornerActivityKind::ALL {
        let id = format!("corner.{}", kind.as_str());
        let item = MenuItem::with_id(id.as_str(), corner_label(strings, kind), true, None);
        corner_menu.append(&item).map_err(menu_err)?;
        actions.insert(id, TrayAction::TriggerCornerActivity(kind));
    }
    menu.append(&corner_menu).map_err(menu_err)?;
    menu.append(&PredefinedMenuItem::separator()).map_err(menu_err)?;

    // --- Inspector ---
    let inspector_id = "inspector".to_string();
    let inspector =
        MenuItem::with_id(inspector_id.as_str(), strings.mechanism_and_sprites(), true, None);
    menu.append(&inspector).map_err(menu_err)?;
    actions.insert(inspector_id, TrayAction::OpenInspector);

    // --- Quit ---
    let quit_id = "quit".to_string();
    let quit = MenuItem::with_id(quit_id.as_str(), strings.quit(), true, None);
    menu.append(&quit).map_err(menu_err)?;
    actions.insert(quit_id, TrayAction::Quit);

    Ok((menu, actions))
}

/// Maps a muda error to a `String` for [`Tray::new`]'s `Result`.
fn menu_err(e: tray_icon::menu::Error) -> String {
    format!("failed to build tray menu: {e}")
}

/// Bilingual label helper for the few strings that have no `AppStrings` entry.
fn tr(strings: &AppStrings, zh: &str, en: &str) -> String {
    if strings.language == AppLanguage::ZhHans {
        zh.to_string()
    } else {
        en.to_string()
    }
}

/// Label for a corner-activity item (`CornerActivityKind` has no `display_name`/`localized_name`).
fn corner_label(strings: &AppStrings, kind: CornerActivityKind) -> String {
    match kind {
        CornerActivityKind::Resting => tr(strings, "休息", "Rest"),
        CornerActivityKind::DockHopping => strings.corner_play_dock_hop().to_string(),
    }
}

/// Builds the 32×32 amber cat-head tray icon (filled circle + two triangle ears).
fn build_icon() -> Result<Icon, String> {
    let rgba = cat_head_icon_rgba(ICON_SIZE);
    Icon::from_rgba(rgba, ICON_SIZE, ICON_SIZE)
        .map_err(|e| format!("failed to build tray icon image: {e}"))
}

/// Rasterizes the cat-head icon into an RGBA8 buffer (row-major, top-down, `size*size*4` bytes).
///
/// Geometry is expressed as fractions of `size` so it scales cleanly:
/// * head — filled circle centred at (0.50, 0.60)·size with radius 0.28·size;
/// * ears — two triangles rising from the top of the head (right ear mirrored about x = 0.5).
fn cat_head_icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f64;
    let mut buf = vec![0u8; (size * size * 4) as usize];

    let head_cx = 0.50 * s;
    let head_cy = 0.60 * s;
    let head_r = 0.28 * s;

    // Left ear triangle (x, y) in pixels; right ear is the mirror about x = 0.5·s.
    let ear_apex = (0.30 * s, 0.06 * s);
    let ear_outer = (0.15 * s, 0.44 * s);
    let ear_inner = (0.45 * s, 0.34 * s);

    for y in 0..size {
        for x in 0..size {
            let px = x as f64 + 0.5;
            let py = y as f64 + 0.5;

            let dx = px - head_cx;
            let dy = py - head_cy;
            let in_head = dx * dx + dy * dy <= head_r * head_r;

            let in_left_ear = point_in_triangle(
                px, py,
                ear_apex.0, ear_apex.1,
                ear_outer.0, ear_outer.1,
                ear_inner.0, ear_inner.1,
            );
            // Mirror the left-ear triangle about the vertical centre line for the right ear.
            let mx = s - px;
            let in_right_ear = point_in_triangle(
                mx, py,
                ear_apex.0, ear_apex.1,
                ear_outer.0, ear_outer.1,
                ear_inner.0, ear_inner.1,
            );

            if in_head || in_left_ear || in_right_ear {
                let i = ((y * size + x) * 4) as usize;
                buf[i] = AMBER[0];
                buf[i + 1] = AMBER[1];
                buf[i + 2] = AMBER[2];
                buf[i + 3] = AMBER[3];
            }
        }
    }
    buf
}

/// Sign-based point-in-triangle test (works for either winding).
#[allow(clippy::too_many_arguments)]
fn point_in_triangle(
    px: f64, py: f64,
    ax: f64, ay: f64,
    bx: f64, by: f64,
    cx: f64, cy: f64,
) -> bool {
    let d1 = (px - bx) * (ay - by) - (ax - bx) * (py - by);
    let d2 = (px - cx) * (by - cy) - (bx - cx) * (py - cy);
    let d3 = (px - ax) * (cy - ay) - (cx - ax) * (py - ay);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(buf: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    #[test]
    fn icon_buffer_layout_and_content() {
        let size = ICON_SIZE;
        let buf = cat_head_icon_rgba(size);
        // RGBA8 => exactly 4 bytes per pixel.
        assert_eq!(buf.len(), (size * size * 4) as usize);

        // Centre of the head is solid amber, fully opaque.
        let centre = pixel(&buf, size, size / 2, size / 2);
        assert_eq!(centre, AMBER, "centre pixel should be the amber head");

        // Top-left corner is outside the head and ears => fully transparent.
        let corner = pixel(&buf, size, 0, 0);
        assert_eq!(corner[3], 0, "corner pixel should be transparent");

        // The ears rise above the head: some pixels well above the head circle must be opaque.
        // Head top edge is at y ≈ (0.60 - 0.28) * size = 0.32 * size; look above y = 0.20 * size.
        let ear_band_end = (0.20 * size as f64) as u32;
        let opaque_above_head = (0..ear_band_end)
            .flat_map(|y| (0..size).map(move |x| (x, y)))
            .filter(|&(x, y)| pixel(&buf, size, x, y)[3] == 0xFF)
            .count();
        assert!(opaque_above_head > 0, "expected ear pixels above the head circle");

        // A non-trivial number of pixels are drawn (the head + ears).
        let opaque_total = buf.chunks_exact(4).filter(|p| p[3] == 0xFF).count();
        assert!(opaque_total > 100, "expected a substantial drawn shape, got {opaque_total}");
    }

    #[test]
    fn icon_is_accepted_by_tray_icon() {
        let buf = cat_head_icon_rgba(ICON_SIZE);
        // from_rgba validates length == width*height*4 and dimensions; must succeed.
        let icon = Icon::from_rgba(buf, ICON_SIZE, ICON_SIZE);
        assert!(icon.is_ok(), "Icon::from_rgba rejected the buffer: {:?}", icon.err());
    }

    #[test]
    fn icon_rejects_wrong_length() {
        // Sanity check that the validation we rely on actually exists.
        let bad = vec![0u8; (ICON_SIZE * ICON_SIZE * 4 - 4) as usize];
        assert!(Icon::from_rgba(bad, ICON_SIZE, ICON_SIZE).is_err());
    }
}
