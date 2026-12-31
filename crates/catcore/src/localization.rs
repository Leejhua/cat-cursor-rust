//! Port of `CatCursorCore/App/AppLocalization.swift` — bilingual UI string table.
//!
//! Adaptation notes (Swift → Rust):
//! - `AppLanguage` keeps the exact Swift raw values (`"zh-Hans"`, `"en"`) for
//!   serde; `CaseIterable` becomes the `AppLanguage::ALL` constant (PORTING.md
//!   convention). Enum cases are `PascalCase` (`zhHans` → `ZhHans`).
//! - `AppStrings` fixed strings are returned as `&'static str` (all contents are
//!   compile-time constants, verbatim from Swift including emoji/symbols); the
//!   three interpolating helpers return an owned `String` like the Swift originals.
//! - The Swift `extension` blocks on `CatClip` / `CatCoat` / `CursorFollowMode` /
//!   `PointerDotStyle` / `CatSoundCategory` are ported as inherent `impl` blocks
//!   in this module — allowed because those types are defined in the same crate —
//!   so call sites read exactly like Swift: `clip.localized_name(language)`.

use serde::{Deserialize, Serialize};

use crate::types::{CatClip, CatCoat, CatSoundCategory, CursorFollowMode, PointerDotStyle};

/// Supported UI display languages for the Cat Cursor desktop app.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AppLanguage {
    #[serde(rename = "zh-Hans")]
    ZhHans,
    #[serde(rename = "en")]
    En,
}

impl AppLanguage {
    /// `CaseIterable` — all cases in declaration order.
    pub const ALL: [AppLanguage; 2] = [AppLanguage::ZhHans, AppLanguage::En];

    /// Raw string value, identical to the Swift `rawValue`.
    pub fn as_str(self) -> &'static str {
        match self {
            AppLanguage::ZhHans => "zh-Hans",
            AppLanguage::En => "en",
        }
    }

    pub fn from_raw(s: &str) -> Option<AppLanguage> {
        AppLanguage::ALL.iter().copied().find(|l| l.as_str() == s)
    }

    /// Swift `Identifiable.id` (`id: String { rawValue }`).
    pub fn id(self) -> &'static str {
        self.as_str()
    }

    /// Compact pill label shown on the language switch button.
    pub fn short_badge(self) -> &'static str {
        match self {
            AppLanguage::ZhHans => "中",
            AppLanguage::En => "EN",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            AppLanguage::ZhHans => "简体中文",
            AppLanguage::En => "English",
        }
    }

    pub fn toggled(self) -> AppLanguage {
        match self {
            AppLanguage::ZhHans => AppLanguage::En,
            AppLanguage::En => AppLanguage::ZhHans,
        }
    }
}

impl Default for AppLanguage {
    /// Swift `AppSettings.init` falls back to `.zhHans` when no language is stored.
    fn default() -> Self {
        AppLanguage::ZhHans
    }
}

/// Type-safe bilingual UI string table supporting instant runtime switching without relaunch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppStrings {
    pub language: AppLanguage,
}

impl AppStrings {
    pub fn new(language: AppLanguage) -> AppStrings {
        AppStrings { language }
    }

    fn pick(&self, zh: &'static str, en: &'static str) -> &'static str {
        if self.language == AppLanguage::ZhHans {
            zh
        } else {
            en
        }
    }

    /// `pick` for the interpolating helpers: both format arguments are evaluated
    /// eagerly, exactly like the Swift `pick("\(a)…", "\(a)…")` call sites.
    fn pick_owned(&self, zh: String, en: String) -> String {
        if self.language == AppLanguage::ZhHans {
            zh
        } else {
            en
        }
    }

    // MARK: - General & Header

    pub fn app_name(&self) -> &'static str {
        self.pick("猫咪光标", "Cat cursor")
    }
    pub fn status_active(&self) -> &'static str {
        self.pick("桌面运行中", "Active on desktop")
    }
    pub fn status_corner_rest(&self) -> &'static str {
        self.pick("右下角呆着中", "Resting in corner")
    }
    pub fn status_paused(&self) -> &'static str {
        self.pick("已暂停 (⌘⌥P)", "Paused (Cmd+Opt+P)")
    }
    pub fn pause(&self) -> &'static str {
        self.pick("暂停", "Pause")
    }
    pub fn resume(&self) -> &'static str {
        self.pick("继续", "Resume")
    }
    pub fn switch_language_tooltip(&self) -> &'static str {
        self.pick("切换到英文", "Switch to Chinese")
    }

    // MARK: - Appearance & Pointer

    pub fn coat_title(&self) -> &'static str {
        self.pick("毛色", "Coat")
    }
    pub fn size_label(&self) -> &'static str {
        self.pick("尺寸", "Size")
    }
    pub fn reset(&self) -> &'static str {
        self.pick("重置", "Reset")
    }
    pub fn target_dot(&self) -> &'static str {
        self.pick("目标点", "Target dot")
    }
    pub fn corner_play_title(&self) -> &'static str {
        self.pick("角落玩耍", "Corner play")
    }
    pub fn corner_play_auto(&self) -> &'static str {
        self.pick("Dock 漫游", "Dock play")
    }
    pub fn corner_play_dock_hop(&self) -> &'static str {
        self.pick("跳 Dock", "Hop Dock")
    }

    // MARK: - Sound Effects & Reactions

    pub fn sound_effects_title(&self) -> &'static str {
        self.pick("音效", "Sound effects")
    }
    pub fn sound_status_muted(&self) -> &'static str {
        self.pick("已静音", "Muted")
    }
    pub fn sound_status_all_off(&self) -> &'static str {
        self.pick("全部关闭", "All off")
    }
    pub fn sound_status_all_on(&self) -> &'static str {
        self.pick("全部开启", "All on")
    }

    pub fn sound_status_partial(&self, enabled: i32, total: i32) -> String {
        self.pick_owned(
            format!("{}/{} 开启", enabled, total),
            format!("{}/{} on", enabled, total),
        )
    }

    pub fn mute_all_tooltip(&self) -> &'static str {
        self.pick("静音全部音效", "Mute all sounds")
    }
    pub fn unmute_tooltip(&self) -> &'static str {
        self.pick("取消静音", "Unmute sounds")
    }

    pub fn reactions_title(&self) -> &'static str {
        self.pick("互动", "Reactions")
    }
    pub fn reactions_subtitle(&self) -> &'static str {
        self.pick("动画", "Animations")
    }
    pub fn reaction_volume_meow(&self) -> &'static str {
        self.pick("音量喵叫", "Volume meow")
    }
    pub fn reaction_shake_tricks(&self) -> &'static str {
        self.pick("晃动卖萌", "Shake tricks")
    }
    pub fn reaction_scroll_roll(&self) -> &'static str {
        self.pick("滚轮翻滚", "Scroll roll")
    }
    pub fn reaction_idle_nap(&self) -> &'static str {
        self.pick("闲置打盹", "Idle nap")
    }
    pub fn reaction_avoid_typing(&self) -> &'static str {
        self.pick("打字避让", "Avoid typing")
    }

    // MARK: - Quick Triggers & Footer

    pub fn try_personality_title(&self) -> &'static str {
        self.pick("互动演示", "Try personality")
    }
    pub fn quick_meow(&self) -> &'static str {
        self.pick("喵叫", "Meow")
    }
    pub fn quick_purr(&self) -> &'static str {
        self.pick("呼噜", "Purr")
    }
    pub fn quick_spin(&self) -> &'static str {
        self.pick("转晕", "Spin")
    }
    pub fn quick_stretch(&self) -> &'static str {
        self.pick("伸懒腰", "Stretch")
    }
    pub fn quick_roll(&self) -> &'static str {
        self.pick("翻滚", "Roll")
    }
    pub fn quick_sleep(&self) -> &'static str {
        self.pick("睡觉", "Sleep")
    }

    pub fn grant_accessibility(&self) -> &'static str {
        self.pick(
            "授予辅助功能权限以支持全局点击与打字避让",
            "Grant Accessibility for global clicks & typing avoidance",
        )
    }
    pub fn mechanism_and_sprites(&self) -> &'static str {
        self.pick("机制与精灵表", "Mechanism & Sprites")
    }
    pub fn quit(&self) -> &'static str {
        self.pick("退出", "Quit")
    }

    // MARK: - Mechanism & Sprites Inspector

    pub fn switch_to_orange_cat(&self) -> &'static str {
        self.pick("切换橘猫", "Orange cat")
    }
    pub fn switch_to_black_cat(&self) -> &'static str {
        self.pick("切换黑猫", "Black cat")
    }
    pub fn tab_playground(&self) -> &'static str {
        self.pick("沙盒", "Playground")
    }
    pub fn tab_sprite_sheet(&self) -> &'static str {
        self.pick("精灵表", "Sprite sheet")
    }
    pub fn tab_mechanism(&self) -> &'static str {
        self.pick("骨骼机制", "Mechanism")
    }

    pub fn frame_progress(&self, current: i32, total: i32) -> String {
        self.pick_owned(
            format!("第 {} / {} 帧", current, total),
            format!("Frame {} of {}", current, total),
        )
    }

    pub fn show_bones(&self) -> &'static str {
        self.pick("显示骨骼", "Show bones")
    }
    pub fn all_animations(&self) -> &'static str {
        self.pick("全部动画", "All animations")
    }

    pub fn frame_count_badge(&self, count: i32) -> String {
        self.pick_owned(format!("{}帧", count), format!("{}f", count))
    }

    pub fn playground_hint(&self) -> &'static str {
        self.pick(
            "移动、点击、滚动、晃动、拨动毛线球，或滑动左侧音量条听猫咪喵叫",
            "Move, click, scroll, shake, bat the yarn ball, or slide volume to hear a meow",
        )
    }
}

// MARK: - Localized Enum Display Names

impl CatClip {
    /// Swift `extension CatClip { func localizedName(in language: AppLanguage) }`.
    /// Non-zhHans languages fall back to `display_name`, exactly like the Swift
    /// `guard language == .zhHans else { return displayName }`.
    pub fn localized_name(self, language: AppLanguage) -> &'static str {
        if language != AppLanguage::ZhHans {
            return self.display_name();
        }
        match self {
            CatClip::Idle => "待机",
            CatClip::Walk => "行走",
            CatClip::Run => "奔跑",
            CatClip::Jump => "跳跃",
            CatClip::Sit => "坐下",
            CatClip::Loading => "加载",
            CatClip::LieDown => "趴下",
            CatClip::Sleep => "睡觉",
            CatClip::WakeUp => "醒来",
            CatClip::LeftPaw => "左爪",
            CatClip::RightPaw => "右爪",
            CatClip::BothPaws => "双爪",
            CatClip::Drag => "拖拽",
            CatClip::SpinAndFall => "转晕倒地",
            CatClip::PurrAndTurn => "呼噜转身",
            CatClip::Stretch => "伸懒腰",
            CatClip::Meow => "喵叫",
            CatClip::Roll => "翻滚",
        }
    }
}

impl CatCoat {
    /// Swift `extension CatCoat { func localizedName(in language: AppLanguage) }`.
    pub fn localized_name(self, language: AppLanguage) -> &'static str {
        if language != AppLanguage::ZhHans {
            return self.display_name();
        }
        match self {
            CatCoat::Black => "黑猫",
            CatCoat::Orange => "橘猫",
            CatCoat::Tuxedo => "奶牛",
            CatCoat::White => "白猫",
            CatCoat::Gray => "狸花",
        }
    }
}

impl CursorFollowMode {
    /// Swift `extension CursorFollowMode { func localizedName(in language: AppLanguage) }`.
    pub fn localized_name(self, language: AppLanguage) -> &'static str {
        if language != AppLanguage::ZhHans {
            return self.display_name();
        }
        match self {
            CursorFollowMode::OnPointer => "跟随光标",
            CursorFollowMode::Companion => "伴随模式",
            CursorFollowMode::CornerRest => "角落呆着",
        }
    }
}

impl PointerDotStyle {
    /// Swift `extension PointerDotStyle { func localizedName(in language: AppLanguage) }`.
    pub fn localized_name(self, language: AppLanguage) -> &'static str {
        if language != AppLanguage::ZhHans {
            return self.display_name();
        }
        match self {
            PointerDotStyle::Off => "关闭",
            PointerDotStyle::Classic => "圆点",
            PointerDotStyle::Laser => "激光",
            PointerDotStyle::Yarn => "毛线团",
        }
    }
}

impl CatSoundCategory {
    /// Swift `extension CatSoundCategory { func localizedName(in language: AppLanguage) }`.
    pub fn localized_name(self, language: AppLanguage) -> &'static str {
        if language != AppLanguage::ZhHans {
            return self.display_name();
        }
        match self {
            CatSoundCategory::Click => "点击",
            CatSoundCategory::Scroll => "滚动",
            CatSoundCategory::Meow => "喵叫",
            CatSoundCategory::Shake => "晃动",
            CatSoundCategory::Sleep => "睡眠",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_raw_values_match_swift() {
        assert_eq!(AppLanguage::ALL, [AppLanguage::ZhHans, AppLanguage::En]);
        assert_eq!(AppLanguage::ZhHans.as_str(), "zh-Hans");
        assert_eq!(AppLanguage::En.as_str(), "en");
        assert_eq!(AppLanguage::ZhHans.id(), "zh-Hans");
        assert_eq!(AppLanguage::from_raw("zh-Hans"), Some(AppLanguage::ZhHans));
        assert_eq!(AppLanguage::from_raw("en"), Some(AppLanguage::En));
        assert_eq!(AppLanguage::from_raw("fr"), None);
        assert_eq!(AppLanguage::ZhHans.toggled(), AppLanguage::En);
        assert_eq!(AppLanguage::En.toggled(), AppLanguage::ZhHans);
        assert_eq!(AppLanguage::ZhHans.short_badge(), "中");
        assert_eq!(AppLanguage::En.short_badge(), "EN");
        assert_eq!(AppLanguage::ZhHans.display_name(), "简体中文");
        assert_eq!(AppLanguage::En.display_name(), "English");
        assert_eq!(AppLanguage::default(), AppLanguage::ZhHans);
        // Serde raw values must match the Swift `Codable` raw values exactly.
        assert_eq!(
            serde_json::to_string(&AppLanguage::ZhHans).expect("serialize"),
            "\"zh-Hans\""
        );
        assert_eq!(
            serde_json::from_str::<AppLanguage>("\"en\"").expect("deserialize"),
            AppLanguage::En
        );
    }

    #[test]
    fn strings_switch_with_language() {
        let zh = AppStrings::new(AppLanguage::ZhHans);
        let en = AppStrings::new(AppLanguage::En);
        assert_eq!(zh.language, AppLanguage::ZhHans);
        assert_eq!(zh.app_name(), "猫咪光标");
        assert_eq!(en.app_name(), "Cat cursor");
        assert_eq!(zh.status_active(), "桌面运行中");
        assert_eq!(en.status_active(), "Active on desktop");
        assert_eq!(zh.status_corner_rest(), "右下角呆着中");
        assert_eq!(en.status_corner_rest(), "Resting in corner");
        assert_eq!(zh.status_paused(), "已暂停 (⌘⌥P)");
        assert_eq!(en.status_paused(), "Paused (Cmd+Opt+P)");
        assert_eq!(zh.switch_language_tooltip(), "切换到英文");
        assert_eq!(en.switch_language_tooltip(), "Switch to Chinese");
        assert_eq!(zh.corner_play_auto(), "Dock 漫游");
        assert_eq!(en.corner_play_auto(), "Dock play");
        assert_eq!(zh.corner_play_dock_hop(), "跳 Dock");
        assert_eq!(en.corner_play_dock_hop(), "Hop Dock");
        assert_eq!(zh.grant_accessibility(), "授予辅助功能权限以支持全局点击与打字避让");
        assert_eq!(
            en.grant_accessibility(),
            "Grant Accessibility for global clicks & typing avoidance"
        );
        assert_eq!(zh.playground_hint(), "移动、点击、滚动、晃动、拨动毛线球，或滑动左侧音量条听猫咪喵叫");
        assert_eq!(
            en.playground_hint(),
            "Move, click, scroll, shake, bat the yarn ball, or slide volume to hear a meow"
        );
        assert_eq!(zh.quit(), "退出");
        assert_eq!(en.quit(), "Quit");
    }

    #[test]
    fn interpolating_helpers_match_swift_format() {
        let zh = AppStrings::new(AppLanguage::ZhHans);
        let en = AppStrings::new(AppLanguage::En);
        assert_eq!(zh.sound_status_partial(3, 5), "3/5 开启");
        assert_eq!(en.sound_status_partial(3, 5), "3/5 on");
        assert_eq!(zh.frame_progress(2, 32), "第 2 / 32 帧");
        assert_eq!(en.frame_progress(2, 32), "Frame 2 of 32");
        assert_eq!(zh.frame_count_badge(16), "16帧");
        assert_eq!(en.frame_count_badge(16), "16f");
    }

    #[test]
    fn localized_enum_names_match_swift() {
        let zh = AppLanguage::ZhHans;
        let en = AppLanguage::En;
        // CatClip: zh names verbatim; other languages fall back to display_name.
        assert_eq!(CatClip::Idle.localized_name(zh), "待机");
        assert_eq!(CatClip::Walk.localized_name(zh), "行走");
        assert_eq!(CatClip::Run.localized_name(zh), "奔跑");
        assert_eq!(CatClip::Jump.localized_name(zh), "跳跃");
        assert_eq!(CatClip::Sit.localized_name(zh), "坐下");
        assert_eq!(CatClip::Loading.localized_name(zh), "加载");
        assert_eq!(CatClip::LieDown.localized_name(zh), "趴下");
        assert_eq!(CatClip::Sleep.localized_name(zh), "睡觉");
        assert_eq!(CatClip::WakeUp.localized_name(zh), "醒来");
        assert_eq!(CatClip::LeftPaw.localized_name(zh), "左爪");
        assert_eq!(CatClip::RightPaw.localized_name(zh), "右爪");
        assert_eq!(CatClip::BothPaws.localized_name(zh), "双爪");
        assert_eq!(CatClip::Drag.localized_name(zh), "拖拽");
        assert_eq!(CatClip::SpinAndFall.localized_name(zh), "转晕倒地");
        assert_eq!(CatClip::PurrAndTurn.localized_name(zh), "呼噜转身");
        assert_eq!(CatClip::Stretch.localized_name(zh), "伸懒腰");
        assert_eq!(CatClip::Meow.localized_name(zh), "喵叫");
        assert_eq!(CatClip::Roll.localized_name(zh), "翻滚");
        assert_eq!(CatClip::Idle.localized_name(en), "Idle");
        assert_eq!(CatClip::LieDown.localized_name(en), "Lie down");
        // CatCoat
        assert_eq!(CatCoat::Black.localized_name(zh), "黑猫");
        assert_eq!(CatCoat::Orange.localized_name(zh), "橘猫");
        assert_eq!(CatCoat::Tuxedo.localized_name(zh), "奶牛");
        assert_eq!(CatCoat::White.localized_name(zh), "白猫");
        assert_eq!(CatCoat::Gray.localized_name(zh), "狸花");
        assert_eq!(CatCoat::Tuxedo.localized_name(en), "Tuxedo");
        assert_eq!(CatCoat::White.localized_name(en), "Snow");
        // CursorFollowMode
        assert_eq!(CursorFollowMode::OnPointer.localized_name(zh), "跟随光标");
        assert_eq!(CursorFollowMode::Companion.localized_name(zh), "伴随模式");
        assert_eq!(CursorFollowMode::CornerRest.localized_name(zh), "角落呆着");
        assert_eq!(CursorFollowMode::CornerRest.localized_name(en), "Corner");
        // PointerDotStyle
        assert_eq!(PointerDotStyle::Off.localized_name(zh), "关闭");
        assert_eq!(PointerDotStyle::Classic.localized_name(zh), "圆点");
        assert_eq!(PointerDotStyle::Laser.localized_name(zh), "激光");
        assert_eq!(PointerDotStyle::Classic.localized_name(en), "Dot");
        // CatSoundCategory
        assert_eq!(CatSoundCategory::Click.localized_name(zh), "点击");
        assert_eq!(CatSoundCategory::Scroll.localized_name(zh), "滚动");
        assert_eq!(CatSoundCategory::Meow.localized_name(zh), "喵叫");
        assert_eq!(CatSoundCategory::Shake.localized_name(zh), "晃动");
        assert_eq!(CatSoundCategory::Sleep.localized_name(zh), "睡眠");
        assert_eq!(CatSoundCategory::Sleep.localized_name(en), "Sleep");
    }
}
