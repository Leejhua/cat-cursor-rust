//! Port of `CatCursorCore/App/AppSettings.swift` — persistent user preferences.
//!
//! ## Design notes (Swift → Rust adaptation, read before use)
//!
//! The Swift original is an `@MainActor ObservableObject` **class** backed by
//! `UserDefaults`, with a Combine `PassthroughSubject<Void, Never>` (`didChange`)
//! fired synchronously after every preference mutates. This port makes four
//! deliberate adaptations:
//!
//! 1. **Plain value struct.** `AppSettings` is a
//!    `#[derive(Clone, Debug, Serialize, Deserialize)]` struct holding all 21
//!    preference properties of the Swift class. [`AppSettings::default`]
//!    reproduces the Swift `init(defaults:)` values for an *empty* `UserDefaults`
//!    exactly (note: the default coat is `.black` here, **not**
//!    `CatCoat::default()` which is `.orange` in `types.rs` — the Swift settings
//!    init explicitly falls back to `.black`).
//! 2. **No file I/O in catcore.** `UserDefaults` persistence is replaced by
//!    [`AppSettings::to_json`] / [`AppSettings::from_json`] (serde_json). The
//!    platform layer (`catcursor`) owns the file path and the actual
//!    read/write. JSON keys are the snake_case field names; the original
//!    `UserDefaults` key strings are preserved verbatim in [`keys`] for
//!    reference / platform-layer migration.
//! 3. **Change notification without Combine.** A monotonically increasing
//!    [`AppSettings::generation`] counter replaces `didChange`: every mutating
//!    `set_*` setter increments it, so the app layer can poll `generation`
//!    (e.g. once per frame or after dispatching UI events) and react whenever
//!    it changes. **Limitation:** fields are `pub` for ergonomic reads, so
//!    *direct* field assignment does **not** bump the counter — always mutate
//!    through the `set_*` methods, or call [`AppSettings::mark_changed`]
//!    afterwards. `generation` is skipped during (de)serialization and always
//!    starts at 0 for freshly deserialized settings.
//! 4. **`last_cursor_follow_mode` mirrors Swift's `public private(set)`**:
//!    treat it as read-only. It is only updated by
//!    [`AppSettings::set_follow_mode`], [`AppSettings::activate_cursor_follow`]
//!    and [`AppSettings::from_json`], exactly like the Swift `didSet` / `init`
//!    logic.
//!
//! Like the Swift `didSet` observers, the setters fire (bump `generation`)
//! even when the new value equals the old one, and they do **not** clamp
//! `size_scale` / `sound_volume` — clamping happens only in the Swift `init`,
//! which is replicated in [`AppSettings::from_json`].

use serde::{Deserialize, Serialize};

use crate::localization::AppLanguage;
use crate::types::{CatCoat, CatSoundPolicy, CursorFollowMode, PointerDotStyle};

/// `UserDefaults` key strings from the Swift original (`AppSettings.Keys`),
/// preserved verbatim. Not used by catcore itself — kept for the platform
/// layer (e.g. migrating existing macOS preferences) and as documentation of
/// the persisted vocabulary.
pub mod keys {
    pub const LANGUAGE: &str = "catcursor.language";
    pub const IS_ENABLED: &str = "catcursor.isEnabled";
    pub const COAT: &str = "catcursor.coat";
    pub const SIZE_SCALE: &str = "catcursor.sizeScale";
    pub const FOLLOW_MODE: &str = "catcursor.followMode";
    pub const LAST_CURSOR_FOLLOW_MODE: &str = "catcursor.lastCursorFollowMode";
    pub const POINTER_DOT_STYLE: &str = "catcursor.pointerDotStyle";
    /// Legacy key, only read by the Swift init to migrate to `pointer_dot_style`.
    pub const SHOW_HOTSPOT_DOT: &str = "catcursor.showHotspotDot";
    pub const SOUND_ENABLED: &str = "catcursor.soundEnabled";
    pub const SOUND_VOLUME: &str = "catcursor.soundVolume";
    pub const CLICK_SOUND_ENABLED: &str = "catcursor.sound.click";
    pub const SCROLL_SOUND_ENABLED: &str = "catcursor.sound.scroll";
    pub const MEOW_SOUND_ENABLED: &str = "catcursor.sound.meow";
    pub const SHAKE_SOUND_ENABLED: &str = "catcursor.sound.shake";
    pub const SLEEP_SOUND_ENABLED: &str = "catcursor.sound.sleep";
    pub const REACT_TO_VOLUME: &str = "catcursor.reactToVolume";
    pub const REACT_TO_SHAKE: &str = "catcursor.reactToShake";
    pub const REACT_TO_SCROLL: &str = "catcursor.reactToScroll";
    pub const IDLE_SLEEP_ENABLED: &str = "catcursor.idleSleepEnabled";
    pub const AVOID_TYPING_INPUT: &str = "catcursor.avoidTypingInput";
    pub const CORNER_PLAY_ENABLED: &str = "catcursor.cornerPlayEnabled";
    pub const SHOW_BONES: &str = "catcursor.showBones";
}

/// Persistent user preferences for the Cat Cursor desktop app.
///
/// Container-level `#[serde(default)]` fills any missing JSON key from
/// [`AppSettings::default`], i.e. the Swift defaults.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub language: AppLanguage,
    pub is_enabled: bool,
    pub coat: CatCoat,
    /// Cat render scale multiplier (`0.6` to `1.6`, default `1.0`).
    /// Clamped to that range only by [`AppSettings::from_json`] (Swift `init`).
    pub size_scale: f64,
    /// Most recent cursor-following mode (`.onPointer` or `.companion`) restored
    /// when leaving `.cornerRest`. Mirrors Swift `public private(set)` — see the
    /// module docs; mutate only via `set_follow_mode` / `activate_cursor_follow`.
    pub last_cursor_follow_mode: CursorFollowMode,
    pub follow_mode: CursorFollowMode,
    pub pointer_dot_style: PointerDotStyle,
    pub sound_enabled: bool,
    /// Audio output gain (`0.0` to `1.0`).
    /// Clamped to that range only by [`AppSettings::from_json`] (Swift `init`).
    pub sound_volume: f64,
    pub click_sound_enabled: bool,
    pub scroll_sound_enabled: bool,
    pub meow_sound_enabled: bool,
    pub shake_sound_enabled: bool,
    pub sleep_sound_enabled: bool,
    pub react_to_volume: bool,
    pub react_to_shake: bool,
    pub react_to_scroll: bool,
    pub idle_sleep_enabled: bool,
    pub avoid_typing_input: bool,
    pub corner_play_enabled: bool,
    pub show_bones: bool,
    /// Change-notification counter replacing Combine's `didChange`.
    /// Incremented by every `set_*` setter; never persisted.
    #[serde(skip)]
    pub generation: u64,
}

impl Default for AppSettings {
    /// Defaults exactly matching the Swift `init(defaults:)` when every
    /// `UserDefaults` read returns `nil` (fresh install):
    /// language `.zhHans`, enabled, coat `.black`, size scale `1.0`,
    /// follow mode `.onPointer` (also the resolved `lastCursorFollowMode`),
    /// pointer dot `.classic` (legacy `showHotspotDot` defaults to `true`),
    /// sound on with volume `0.65`, all per-category sounds on, all reactions
    /// on, idle sleep / typing avoidance / corner play on, bones hidden.
    fn default() -> Self {
        AppSettings {
            language: AppLanguage::ZhHans,
            is_enabled: true,
            coat: CatCoat::Black,
            size_scale: 1.0,
            last_cursor_follow_mode: CursorFollowMode::OnPointer,
            follow_mode: CursorFollowMode::OnPointer,
            pointer_dot_style: PointerDotStyle::Classic,
            sound_enabled: true,
            sound_volume: 0.65,
            click_sound_enabled: true,
            scroll_sound_enabled: true,
            meow_sound_enabled: true,
            shake_sound_enabled: true,
            sleep_sound_enabled: true,
            react_to_volume: true,
            react_to_shake: true,
            react_to_scroll: true,
            idle_sleep_enabled: true,
            avoid_typing_input: true,
            corner_play_enabled: true,
            show_bones: false,
            generation: 0,
        }
    }
}

/// Value equality over the preference fields only. `generation` is deliberately
/// excluded: it is a change-notification counter, not a preference, so two
/// settings holding the same preferences compare equal regardless of how many
/// mutations produced them.
impl PartialEq for AppSettings {
    fn eq(&self, other: &Self) -> bool {
        self.language == other.language
            && self.is_enabled == other.is_enabled
            && self.coat == other.coat
            && self.size_scale == other.size_scale
            && self.last_cursor_follow_mode == other.last_cursor_follow_mode
            && self.follow_mode == other.follow_mode
            && self.pointer_dot_style == other.pointer_dot_style
            && self.sound_enabled == other.sound_enabled
            && self.sound_volume == other.sound_volume
            && self.click_sound_enabled == other.click_sound_enabled
            && self.scroll_sound_enabled == other.scroll_sound_enabled
            && self.meow_sound_enabled == other.meow_sound_enabled
            && self.shake_sound_enabled == other.shake_sound_enabled
            && self.sleep_sound_enabled == other.sleep_sound_enabled
            && self.react_to_volume == other.react_to_volume
            && self.react_to_shake == other.react_to_shake
            && self.react_to_scroll == other.react_to_scroll
            && self.idle_sleep_enabled == other.idle_sleep_enabled
            && self.avoid_typing_input == other.avoid_typing_input
            && self.corner_play_enabled == other.corner_play_enabled
            && self.show_bones == other.show_bones
    }
}

impl AppSettings {
    /// Serializes all preferences to a JSON string for the platform layer to
    /// persist. `generation` is never serialized.
    pub fn to_json(&self) -> String {
        // Serializing this struct is infallible: serde_json maps non-finite
        // f64 values to `null` rather than erroring, and no field uses a custom
        // serializer. This is a save-path call, not a per-frame path.
        serde_json::to_string(self).expect("AppSettings serialization to JSON is infallible")
    }

    /// Deserializes preferences from JSON, replicating the Swift
    /// `init(defaults:)` normalization on top of serde decoding:
    /// - missing keys fall back to the Swift defaults (`#[serde(default)]`);
    /// - `size_scale` is clamped to `0.6...1.6` and `sound_volume` to `0.0...1.0`
    ///   (Swift: `min(max(savedScale, 0.6), 1.6)` / `min(max(savedVol, 0.0), 1.0)`);
    /// - `last_cursor_follow_mode` is resolved exactly like the Swift init: a
    ///   persisted value wins only if it follows the cursor, otherwise it is
    ///   derived from `follow_mode` (falling back to `.onPointer`);
    /// - legacy migration: when `pointer_dot_style` is absent, the legacy
    ///   `show_hotspot_dot` bool (default `true`) selects `.classic` / `.off`,
    ///   mirroring the Swift `Keys.showHotspotDot` migration.
    ///
    /// Returns `None` when the JSON is malformed or a *present* key has a wrong
    /// type / unknown enum raw value (the Swift `UserDefaults` reads tolerate
    /// those per-key with `as? ... ?? default`; serde rejects the whole
    /// document instead — see the porting report).
    pub fn from_json(json: &str) -> Option<AppSettings> {
        let value: serde_json::Value = serde_json::from_str(json).ok()?;
        let mut settings: AppSettings = serde_json::from_str(json).ok()?;

        // Swift init: self.sizeScale = min(max(savedScale, 0.6), 1.6)
        settings.size_scale = settings.size_scale.clamp(0.6, 1.6);
        // Swift init: self.soundVolume = min(max(savedVol, 0.0), 1.0)
        settings.sound_volume = settings.sound_volume.clamp(0.0, 1.0);

        // Swift init: lastCursorFollowMode resolution.
        let saved_follow_mode = settings.follow_mode;
        settings.last_cursor_follow_mode = match value.get("last_cursor_follow_mode") {
            Some(_) if settings.last_cursor_follow_mode.follows_cursor() => {
                settings.last_cursor_follow_mode
            }
            _ => {
                if saved_follow_mode.follows_cursor() {
                    saved_follow_mode
                } else {
                    CursorFollowMode::OnPointer
                }
            }
        };

        // Swift init legacy migration: Keys.pointerDotStyle missing entirely ->
        // fall back to the legacy Keys.showHotspotDot bool (default true).
        if value.get("pointer_dot_style").is_none() {
            let legacy_dot = value
                .get("show_hotspot_dot")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            settings.pointer_dot_style = if legacy_dot {
                PointerDotStyle::Classic
            } else {
                PointerDotStyle::Off
            };
        }

        // A freshly loaded settings value has not changed anything yet.
        settings.generation = 0;
        Some(settings)
    }

    /// Swift `soundPolicy` computed property.
    pub fn sound_policy(&self) -> CatSoundPolicy {
        CatSoundPolicy {
            master_enabled: self.sound_enabled,
            click_enabled: self.click_sound_enabled,
            scroll_enabled: self.scroll_sound_enabled,
            meow_enabled: self.meow_sound_enabled,
            shake_enabled: self.shake_sound_enabled,
            sleep_enabled: self.sleep_sound_enabled,
        }
    }

    /// Increments the change counter (replaces `didChange.send()`).
    #[inline]
    fn bump_generation(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    /// Manually bumps the change counter. Use this after *direct* field
    /// mutation (which bypasses the `set_*` setters) so the app layer still
    /// notices the change.
    pub fn mark_changed(&mut self) {
        self.bump_generation();
    }

    // MARK: - Setters (Swift @Published didSet: persist + didChange.send())
    //
    // Persistence itself moved to the platform layer (to_json); the notification
    // is the generation bump. Like Swift didSet, setters fire even when the
    // value is unchanged, and none of them clamp.

    pub fn set_language(&mut self, value: AppLanguage) {
        self.language = value;
        self.bump_generation();
    }

    pub fn set_is_enabled(&mut self, value: bool) {
        self.is_enabled = value;
        self.bump_generation();
    }

    pub fn set_coat(&mut self, value: CatCoat) {
        self.coat = value;
        self.bump_generation();
    }

    pub fn set_size_scale(&mut self, value: f64) {
        self.size_scale = value;
        self.bump_generation();
    }

    /// Swift `followMode.didSet`: remembers the last cursor-following mode.
    pub fn set_follow_mode(&mut self, value: CursorFollowMode) {
        if value.follows_cursor() {
            self.last_cursor_follow_mode = value;
        }
        self.follow_mode = value;
        self.bump_generation();
    }

    pub fn set_pointer_dot_style(&mut self, value: PointerDotStyle) {
        self.pointer_dot_style = value;
        self.bump_generation();
    }

    pub fn set_sound_enabled(&mut self, value: bool) {
        self.sound_enabled = value;
        self.bump_generation();
    }

    pub fn set_sound_volume(&mut self, value: f64) {
        self.sound_volume = value;
        self.bump_generation();
    }

    pub fn set_click_sound_enabled(&mut self, value: bool) {
        self.click_sound_enabled = value;
        self.bump_generation();
    }

    pub fn set_scroll_sound_enabled(&mut self, value: bool) {
        self.scroll_sound_enabled = value;
        self.bump_generation();
    }

    pub fn set_meow_sound_enabled(&mut self, value: bool) {
        self.meow_sound_enabled = value;
        self.bump_generation();
    }

    pub fn set_shake_sound_enabled(&mut self, value: bool) {
        self.shake_sound_enabled = value;
        self.bump_generation();
    }

    pub fn set_sleep_sound_enabled(&mut self, value: bool) {
        self.sleep_sound_enabled = value;
        self.bump_generation();
    }

    pub fn set_react_to_volume(&mut self, value: bool) {
        self.react_to_volume = value;
        self.bump_generation();
    }

    pub fn set_react_to_shake(&mut self, value: bool) {
        self.react_to_shake = value;
        self.bump_generation();
    }

    pub fn set_react_to_scroll(&mut self, value: bool) {
        self.react_to_scroll = value;
        self.bump_generation();
    }

    pub fn set_idle_sleep_enabled(&mut self, value: bool) {
        self.idle_sleep_enabled = value;
        self.bump_generation();
    }

    pub fn set_avoid_typing_input(&mut self, value: bool) {
        self.avoid_typing_input = value;
        self.bump_generation();
    }

    pub fn set_corner_play_enabled(&mut self, value: bool) {
        self.corner_play_enabled = value;
        self.bump_generation();
    }

    pub fn set_show_bones(&mut self, value: bool) {
        self.show_bones = value;
        self.bump_generation();
    }

    // MARK: - Swift convenience methods

    /// Swift `toggleCoatBlackOrange()`.
    pub fn toggle_coat_black_orange(&mut self) {
        let new_coat = if self.coat == CatCoat::Black {
            CatCoat::Orange
        } else {
            CatCoat::Black
        };
        self.set_coat(new_coat);
    }

    /// Swift `toggleLanguage()`.
    pub fn toggle_language(&mut self) {
        let toggled = self.language.toggled();
        self.set_language(toggled);
    }

    /// Restores the last active cursor-following mode (`.onPointer` or
    /// `.companion`) when leaving `.cornerRest`. Swift `activateCursorFollow()`.
    pub fn activate_cursor_follow(&mut self) {
        let target = if self.last_cursor_follow_mode.follows_cursor() {
            self.last_cursor_follow_mode
        } else {
            CursorFollowMode::OnPointer
        };
        if self.follow_mode != target {
            self.set_follow_mode(target);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::CatSoundCategory;

    #[test]
    fn default_matches_swift_empty_user_defaults() {
        let s = AppSettings::default();
        assert_eq!(s.language, AppLanguage::ZhHans);
        assert!(s.is_enabled);
        // Swift settings init falls back to .black (NOT CatCoat::default() = .orange).
        assert_eq!(s.coat, CatCoat::Black);
        assert_eq!(s.size_scale, 1.0);
        assert_eq!(s.follow_mode, CursorFollowMode::OnPointer);
        assert_eq!(s.last_cursor_follow_mode, CursorFollowMode::OnPointer);
        assert_eq!(s.pointer_dot_style, PointerDotStyle::Classic);
        assert!(s.sound_enabled);
        assert_eq!(s.sound_volume, 0.65);
        assert!(s.click_sound_enabled);
        assert!(s.scroll_sound_enabled);
        assert!(s.meow_sound_enabled);
        assert!(s.shake_sound_enabled);
        assert!(s.sleep_sound_enabled);
        assert!(s.react_to_volume);
        assert!(s.react_to_shake);
        assert!(s.react_to_scroll);
        assert!(s.idle_sleep_enabled);
        assert!(s.avoid_typing_input);
        assert!(s.corner_play_enabled);
        assert!(!s.show_bones);
        assert_eq!(s.generation, 0);
    }

    #[test]
    fn json_roundtrip_default_settings() {
        let original = AppSettings::default();
        let json = original.to_json();
        let restored = AppSettings::from_json(&json).expect("roundtrip must deserialize");
        assert_eq!(original, restored);
        // generation is a local counter, never persisted.
        assert_eq!(restored.generation, 0);
        // generation is excluded from the JSON entirely.
        assert!(!json.contains("generation"));
    }

    #[test]
    fn json_roundtrip_mutated_settings() {
        let mut original = AppSettings::default();
        original.set_language(AppLanguage::En);
        original.set_coat(CatCoat::Tuxedo);
        original.set_size_scale(1.25);
        original.set_follow_mode(CursorFollowMode::Companion);
        original.set_follow_mode(CursorFollowMode::CornerRest);
        original.set_pointer_dot_style(PointerDotStyle::Laser);
        original.set_sound_volume(0.3);
        original.set_meow_sound_enabled(false);
        original.set_show_bones(true);
        let restored = AppSettings::from_json(&original.to_json()).expect("roundtrip");
        assert_eq!(original, restored);
        assert_eq!(restored.last_cursor_follow_mode, CursorFollowMode::Companion);
    }

    #[test]
    fn from_json_missing_keys_fall_back_to_swift_defaults() {
        let s = AppSettings::from_json("{}").expect("empty object must deserialize");
        assert_eq!(s, AppSettings::default());
        assert!(AppSettings::from_json("not json at all").is_none());
    }

    #[test]
    fn from_json_clamps_like_swift_init() {
        let s = AppSettings::from_json(r#"{"size_scale": 99.0, "sound_volume": -3.0}"#)
            .expect("deserialize");
        assert_eq!(s.size_scale, 1.6);
        assert_eq!(s.sound_volume, 0.0);
        let s = AppSettings::from_json(r#"{"size_scale": 0.1, "sound_volume": 2.5}"#)
            .expect("deserialize");
        assert_eq!(s.size_scale, 0.6);
        assert_eq!(s.sound_volume, 1.0);
    }

    #[test]
    fn from_json_resolves_last_cursor_follow_mode_like_swift_init() {
        // Persisted last mode that follows the cursor wins.
        let s = AppSettings::from_json(
            r#"{"follow_mode": "cornerRest", "last_cursor_follow_mode": "companion"}"#,
        )
        .expect("deserialize");
        assert_eq!(s.last_cursor_follow_mode, CursorFollowMode::Companion);
        // Persisted last mode that does NOT follow the cursor -> derived from follow_mode.
        let s = AppSettings::from_json(
            r#"{"follow_mode": "companion", "last_cursor_follow_mode": "cornerRest"}"#,
        )
        .expect("deserialize");
        assert_eq!(s.last_cursor_follow_mode, CursorFollowMode::Companion);
        // No persisted last mode + cornerRest follow mode -> .onPointer.
        let s = AppSettings::from_json(r#"{"follow_mode": "cornerRest"}"#).expect("deserialize");
        assert_eq!(s.last_cursor_follow_mode, CursorFollowMode::OnPointer);
        // No persisted last mode + cursor-following follow mode -> follow_mode.
        let s = AppSettings::from_json(r#"{"follow_mode": "companion"}"#).expect("deserialize");
        assert_eq!(s.last_cursor_follow_mode, CursorFollowMode::Companion);
    }

    #[test]
    fn from_json_legacy_show_hotspot_dot_migration() {
        let s = AppSettings::from_json(r#"{"show_hotspot_dot": false}"#).expect("deserialize");
        assert_eq!(s.pointer_dot_style, PointerDotStyle::Off);
        let s = AppSettings::from_json(r#"{"show_hotspot_dot": true}"#).expect("deserialize");
        assert_eq!(s.pointer_dot_style, PointerDotStyle::Classic);
        // Explicit pointer_dot_style wins over the legacy key.
        let s = AppSettings::from_json(
            r#"{"pointer_dot_style": "laser", "show_hotspot_dot": false}"#,
        )
        .expect("deserialize");
        assert_eq!(s.pointer_dot_style, PointerDotStyle::Laser);
    }

    #[test]
    fn setters_bump_generation_and_follow_mode_remembers_last() {
        let mut s = AppSettings::default();
        assert_eq!(s.generation, 0);
        s.set_follow_mode(CursorFollowMode::Companion);
        assert_eq!(s.generation, 1);
        assert_eq!(s.last_cursor_follow_mode, CursorFollowMode::Companion);
        s.set_follow_mode(CursorFollowMode::CornerRest);
        assert_eq!(s.generation, 2);
        // cornerRest does not follow the cursor -> last mode untouched.
        assert_eq!(s.last_cursor_follow_mode, CursorFollowMode::Companion);
        // Like Swift didSet, setting the same value still fires.
        s.set_show_bones(false);
        assert_eq!(s.generation, 3);
        s.activate_cursor_follow();
        assert_eq!(s.follow_mode, CursorFollowMode::Companion);
        assert_eq!(s.generation, 4);
        // activate_cursor_follow with an already-correct mode does not fire.
        s.activate_cursor_follow();
        assert_eq!(s.generation, 4);
        s.toggle_coat_black_orange();
        assert_eq!(s.coat, CatCoat::Orange);
        s.toggle_coat_black_orange();
        assert_eq!(s.coat, CatCoat::Black);
        s.toggle_language();
        assert_eq!(s.language, AppLanguage::En);
        s.toggle_language();
        assert_eq!(s.language, AppLanguage::ZhHans);
        // Direct field mutation + mark_changed.
        s.show_bones = true;
        s.mark_changed();
        assert_eq!(s.generation, 9);
    }

    #[test]
    fn partial_eq_ignores_generation() {
        let mut a = AppSettings::default();
        let b = AppSettings::default();
        a.set_is_enabled(true); // same value, but bumps generation
        assert_ne!(a.generation, b.generation);
        assert_eq!(a, b);
    }

    #[test]
    fn sound_policy_reflects_fields() {
        let mut s = AppSettings::default();
        let policy = s.sound_policy();
        assert!(policy.master_enabled);
        assert!(policy.allows_category(CatSoundCategory::Click));
        assert_eq!(policy.enabled_category_count(), 5);
        s.set_sound_enabled(false);
        assert!(!s.sound_policy().allows_category(CatSoundCategory::Click));
        s.set_sound_enabled(true);
        s.set_click_sound_enabled(false);
        assert!(!s.sound_policy().allows_category(CatSoundCategory::Click));
        assert!(s.sound_policy().allows_category(CatSoundCategory::Meow));
        assert_eq!(s.sound_policy().enabled_category_count(), 4);
    }
}
