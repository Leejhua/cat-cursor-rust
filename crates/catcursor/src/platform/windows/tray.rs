//! Tray icon + menu via `tray-icon` 0.29 + muda (re-exported as `tray_icon::menu`) —
//! `docs/research-windows.md` §3.
//!
//! **Threading (critical, §3.2):** the Windows backend creates its own hidden message
//! window on the calling thread and delivers menu events through that window's message
//! pump. [`Tray::new`] therefore **MUST be called on the main thread** — the same thread
//! that runs the `GetMessageW`/`PeekMessageW` loop and owns the overlay hwnd. The struct
//! is deliberately `!Send` (muda items are `Rc`-based); do not move it to another
//! thread.
//!
//! **Integrator contract:**
//! 1. Call [`Tray::drain`] once per frame; apply each returned [`TrayAction`] to
//!    `App`/`AppSettings`.
//! 2. After applying actions (and once at startup), call [`Tray::sync_checks`] so the
//!    checkmarks match the settings — muda check items toggle natively on click but
//!    have no radio-group behavior, so the app is the source of truth.
//! 3. Keep the `Tray` alive for the whole run; dropping it removes the icon.

use catcore::corner_play::CornerActivityKind;
use catcore::localization::{AppLanguage, AppStrings};
use catcore::settings::AppSettings;
use catcore::types::{CatClip, CatCoat, CatSoundCategory, CursorFollowMode, PointerDotStyle};
use tray_icon::menu::{
    CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu,
};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::platform::TrayAction;

/// Tray icon edge length in pixels (square RGBA).
const ICON_SIZE: u32 = 32;
/// Brand amber `#EAB73C`.
const AMBER: [u8; 3] = [0xEA, 0xB7, 0x3C];

/// The tray icon and its menu. `!Send` — main thread only (see module docs).
pub struct Tray {
    /// Keeps the icon and the whole menu tree alive; dropping removes the tray icon.
    /// Never read directly — held for its lifetime and `Drop` only.
    /// Field order matters for drop safety only for `Menu`/`Submenu` (which have Drop
    /// impls); they live inside `_icon`, and the item handles below have no Drop impls.
    _icon: TrayIcon,
    /// Menu event id → action, consulted by [`Tray::drain`].
    actions: Vec<(MenuId, TrayAction)>,
    pause_item: CheckMenuItem,
    coat_items: Vec<(CatCoat, CheckMenuItem)>,
    follow_items: Vec<(CursorFollowMode, CheckMenuItem)>,
    dot_items: Vec<(PointerDotStyle, CheckMenuItem)>,
    master_sound_item: CheckMenuItem,
    sound_items: Vec<(CatSoundCategory, CheckMenuItem)>,
}

impl Tray {
    /// Builds the icon + full menu. **Main thread only** (see module docs).
    ///
    /// Checkmarks start at the `AppSettings::default()` state (cat enabled, all sounds
    /// on, no coat/follow/dot selection marked); call [`Tray::sync_checks`] right after
    /// construction with the real loaded settings.
    pub fn new(strings: &AppStrings) -> Result<Tray, String> {
        let lang = strings.language;
        let menu = Menu::new();
        let mut actions: Vec<(MenuId, TrayAction)> = Vec::new();

        // ----- pause (checked = cat enabled) -----
        let pause_item = CheckMenuItem::new(strings.pause(), true, true, None);
        menu.append(&pause_item).map_err(menu_err)?;
        actions.push((pause_item.id().clone(), TrayAction::TogglePause));
        menu.append(&PredefinedMenuItem::separator()).map_err(menu_err)?;

        // ----- coat submenu (5) -----
        let coat_menu = Submenu::new(strings.coat_title(), true);
        let mut coat_items = Vec::with_capacity(CatCoat::ALL.len());
        for coat in CatCoat::ALL {
            let item = CheckMenuItem::new(coat.localized_name(lang), true, false, None);
            coat_menu.append(&item).map_err(menu_err)?;
            actions.push((item.id().clone(), TrayAction::SetCoat(coat)));
            coat_items.push((coat, item));
        }
        menu.append(&coat_menu).map_err(menu_err)?;

        // ----- follow-mode submenu (3) -----
        // AppStrings has no follow-mode title; local bilingual fallback.
        let follow_menu = Submenu::new(pick(strings, "跟随模式", "Follow mode"), true);
        let mut follow_items = Vec::with_capacity(CursorFollowMode::ALL.len());
        for mode in CursorFollowMode::ALL {
            let item = CheckMenuItem::new(mode.localized_name(lang), true, false, None);
            follow_menu.append(&item).map_err(menu_err)?;
            actions.push((item.id().clone(), TrayAction::SetFollowMode(mode)));
            follow_items.push((mode, item));
        }
        menu.append(&follow_menu).map_err(menu_err)?;

        // ----- pointer-dot submenu (3) -----
        let dot_menu = Submenu::new(strings.target_dot(), true);
        let mut dot_items = Vec::with_capacity(PointerDotStyle::ALL.len());
        for style in PointerDotStyle::ALL {
            let item = CheckMenuItem::new(style.localized_name(lang), true, false, None);
            dot_menu.append(&item).map_err(menu_err)?;
            actions.push((item.id().clone(), TrayAction::SetPointerDotStyle(style)));
            dot_items.push((style, item));
        }
        menu.append(&dot_menu).map_err(menu_err)?;

        // ----- sound submenu: master + 5 category check items -----
        let sound_menu = Submenu::new(strings.sound_effects_title(), true);
        let master_sound_item =
            CheckMenuItem::new(pick(strings, "总开关", "Master"), true, true, None);
        sound_menu.append(&master_sound_item).map_err(menu_err)?;
        actions.push((master_sound_item.id().clone(), TrayAction::ToggleMasterSound));
        sound_menu.append(&PredefinedMenuItem::separator()).map_err(menu_err)?;
        let mut sound_items = Vec::with_capacity(CatSoundCategory::ALL.len());
        for category in CatSoundCategory::ALL {
            let item = CheckMenuItem::new(category.localized_name(lang), true, true, None);
            sound_menu.append(&item).map_err(menu_err)?;
            actions.push((item.id().clone(), TrayAction::ToggleSoundCategory(category)));
            sound_items.push((category, item));
        }
        menu.append(&sound_menu).map_err(menu_err)?;

        // ----- "Play clip" submenu (18) -----
        let clip_menu = Submenu::new(strings.try_personality_title(), true);
        for clip in CatClip::ALL {
            let item = MenuItem::new(clip.localized_name(lang), true, None);
            clip_menu.append(&item).map_err(menu_err)?;
            actions.push((item.id().clone(), TrayAction::TriggerClip(clip)));
        }
        menu.append(&clip_menu).map_err(menu_err)?;

        // ----- corner activities submenu -----
        let corner_menu = Submenu::new(strings.corner_play_title(), true);
        for kind in CornerActivityKind::ALL {
            // CornerActivityKind has no display_name/localized_name; use AppStrings
            // where a member fits, else a local bilingual fallback.
            let label = match kind {
                CornerActivityKind::Resting => pick(strings, "角落休息", "Resting"),
                CornerActivityKind::DockHopping => strings.corner_play_dock_hop(),
            };
            let item = MenuItem::new(label, true, None);
            corner_menu.append(&item).map_err(menu_err)?;
            actions.push((item.id().clone(), TrayAction::TriggerCornerActivity(kind)));
        }
        menu.append(&corner_menu).map_err(menu_err)?;

        menu.append(&PredefinedMenuItem::separator()).map_err(menu_err)?;

        // ----- inspector -----
        let inspector_item = MenuItem::new(strings.mechanism_and_sprites(), true, None);
        menu.append(&inspector_item).map_err(menu_err)?;
        actions.push((inspector_item.id().clone(), TrayAction::OpenInspector));

        // ----- quit -----
        let quit_item = MenuItem::new(strings.quit(), true, None);
        menu.append(&quit_item).map_err(menu_err)?;
        actions.push((quit_item.id().clone(), TrayAction::Quit));

        // ----- icon + tray -----
        let icon = Icon::from_rgba(cat_head_icon_rgba(ICON_SIZE), ICON_SIZE, ICON_SIZE)
            .map_err(|e| format!("tray icon RGBA rejected: {e:?}"))?;
        let tray_icon = TrayIconBuilder::new()
            .with_id("cat-cursor")
            .with_tooltip(strings.app_name())
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_menu_on_right_click(true)
            .build()
            .map_err(|e| format!("tray icon build failed: {e}"))?;

        Ok(Tray {
            _icon: tray_icon,
            actions,
            pause_item,
            coat_items,
            follow_items,
            dot_items,
            master_sound_item,
            sound_items,
        })
    }

    /// Drains pending menu events into `out` (non-blocking), mapped 1:1 to
    /// [`TrayAction`]s. Raw tray-icon click events are drained and discarded (no
    /// `TrayAction` corresponds to them; keeping that channel empty prevents unbounded
    /// growth). Call once per frame on the main thread.
    pub fn drain(&mut self, out: &mut Vec<TrayAction>) {
        while TrayIconEvent::receiver().try_recv().is_ok() {}
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if let Some((_, action)) = self.actions.iter().find(|(id, _)| *id == ev.id) {
                out.push(*action);
            }
        }
    }

    /// Aligns every checkmark with the current settings. Call once after [`Tray::new`]
    /// with the loaded settings, and again after applying any drained [`TrayAction`]
    /// (muda check items toggle natively on click and know nothing about radio groups).
    pub fn sync_checks(&self, settings: &AppSettings) {
        self.pause_item.set_checked(settings.is_enabled);
        for (coat, item) in &self.coat_items {
            item.set_checked(*coat == settings.coat);
        }
        for (mode, item) in &self.follow_items {
            item.set_checked(*mode == settings.follow_mode);
        }
        for (style, item) in &self.dot_items {
            item.set_checked(*style == settings.pointer_dot_style);
        }
        self.master_sound_item.set_checked(settings.sound_enabled);
        for (category, item) in &self.sound_items {
            let enabled = match category {
                CatSoundCategory::Click => settings.click_sound_enabled,
                CatSoundCategory::Scroll => settings.scroll_sound_enabled,
                CatSoundCategory::Meow => settings.meow_sound_enabled,
                CatSoundCategory::Shake => settings.shake_sound_enabled,
                CatSoundCategory::Sleep => settings.sleep_sound_enabled,
            };
            item.set_checked(enabled);
        }
    }
}

/// Formats a muda error for [`Tray::new`]'s `String` error channel.
fn menu_err(e: impl std::fmt::Display) -> String {
    format!("tray menu: {e}")
}

/// Bilingual pick for the few labels `AppStrings` does not provide. Everything else in
/// the menu uses `AppStrings` members or the enums' `localized_name` (which itself falls
/// back to `display_name()` for non-zh languages).
fn pick(strings: &AppStrings, zh: &'static str, en: &'static str) -> &'static str {
    if strings.language == AppLanguage::ZhHans {
        zh
    } else {
        en
    }
}

/// Builds the tray icon pixel buffer: a cat-head silhouette (circle head + two triangle
/// ears) in amber `#EAB73C` on a transparent background, straight (non-premultiplied)
/// RGBA as [`Icon::from_rgba`] expects. 2×2 supersampled for smooth edges.
///
/// Pure function — no OS calls; unit-tested below. Design grid is 32×32, Y down;
/// `size` scales it proportionally.
fn cat_head_icon_rgba(size: u32) -> Vec<u8> {
    let mut buf = vec![0u8; (size as usize) * (size as usize) * 4];
    if size == 0 {
        return buf;
    }
    let s = size as f64 / 32.0;
    // Head circle: center (16, 19.5), radius 9 (design coords).
    let (cx, cy, r) = (16.0 * s, 19.5 * s, 9.0 * s);
    // Ears: left triangle (10,3)-(5,14)-(15,11); right mirrored around x = 16.
    let left_ear: [(f64, f64); 3] = [(10.0 * s, 3.0 * s), (5.0 * s, 14.0 * s), (15.0 * s, 11.0 * s)];
    let right_ear: [(f64, f64); 3] =
        [(22.0 * s, 3.0 * s), (27.0 * s, 14.0 * s), (17.0 * s, 11.0 * s)];
    // 2×2 supersample offsets within each pixel.
    const SAMPLES: [(f64, f64); 4] = [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)];

    for y in 0..size {
        for x in 0..size {
            let mut covered = 0u32;
            for (ox, oy) in SAMPLES {
                let px = x as f64 + ox;
                let py = y as f64 + oy;
                let dx = px - cx;
                let dy = py - cy;
                if dx * dx + dy * dy <= r * r
                    || point_in_triangle(px, py, &left_ear)
                    || point_in_triangle(px, py, &right_ear)
                {
                    covered += 1;
                }
            }
            if covered == 0 {
                continue;
            }
            let i = ((y * size + x) * 4) as usize;
            buf[i] = AMBER[0];
            buf[i + 1] = AMBER[1];
            buf[i + 2] = AMBER[2];
            buf[i + 3] = (covered * 255 / 4) as u8;
        }
    }
    buf
}

/// Point-in-triangle test via sign of the three edge cross products; valid for either
/// winding. Points exactly on an edge count as inside.
fn point_in_triangle(px: f64, py: f64, tri: &[(f64, f64); 3]) -> bool {
    let (ax, ay) = tri[0];
    let (bx, by) = tri[1];
    let (cx, cy) = tri[2];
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

    fn pixel(buf: &[u8], size: u32, x: u32, y: u32) -> &[u8] {
        let i = ((y * size + x) * 4) as usize;
        &buf[i..i + 4]
    }

    #[test]
    fn icon_buffer_layout_transparency_and_color() {
        let size = ICON_SIZE;
        let buf = cat_head_icon_rgba(size);
        assert_eq!(buf.len(), (size * size * 4) as usize);

        // All four corners are fully transparent.
        for (x, y) in [(0, 0), (size - 1, 0), (0, size - 1), (size - 1, size - 1)] {
            assert_eq!(pixel(&buf, size, x, y)[3], 0, "corner ({x},{y})");
        }
        // Top-middle, between the ears, is transparent.
        assert_eq!(pixel(&buf, size, 16, 1)[3], 0);
        // Head center is fully opaque amber.
        let center = pixel(&buf, size, 16, 22);
        assert_eq!(center[3], 255);
        assert_eq!(&center[0..3], &AMBER);
        // Both ear apexes are covered.
        assert!(pixel(&buf, size, 10, 4)[3] > 0, "left ear");
        assert!(pixel(&buf, size, 22, 4)[3] > 0, "right ear");
        // Straight alpha: every covered pixel carries the amber RGB.
        for p in buf.chunks_exact(4) {
            if p[3] > 0 {
                assert_eq!(&p[0..3], &AMBER);
            }
        }
        // The silhouette is non-trivial but covers less than half the canvas.
        let covered = buf.chunks_exact(4).filter(|p| p[3] > 0).count();
        assert!(covered > 200, "covered = {covered}");
        assert!(covered < (size * size / 2) as usize, "covered = {covered}");
    }

    #[test]
    fn icon_scales_with_size() {
        let small = cat_head_icon_rgba(16);
        assert_eq!(small.len(), 16 * 16 * 4);
        // Head center of the 16px variant (design (16,19.5) → (8, 9.75)).
        assert!(pixel(&small, 16, 8, 10)[3] > 0);
        assert_eq!(pixel(&small, 16, 0, 0)[3], 0);
        // Degenerate size yields an empty buffer without panicking.
        assert!(cat_head_icon_rgba(0).is_empty());
    }

    #[test]
    fn point_in_triangle_handles_both_windings() {
        let tri = [(0.0, 0.0), (10.0, 0.0), (0.0, 10.0)];
        assert!(point_in_triangle(2.0, 2.0, &tri));
        assert!(!point_in_triangle(8.0, 8.0, &tri));
        assert!(!point_in_triangle(-1.0, 2.0, &tri));
        let reversed = [(0.0, 0.0), (0.0, 10.0), (10.0, 0.0)];
        assert!(point_in_triangle(2.0, 2.0, &reversed));
        assert!(!point_in_triangle(8.0, 8.0, &reversed));
        // Edge points count as inside.
        assert!(point_in_triangle(5.0, 0.0, &tri));
    }
}
