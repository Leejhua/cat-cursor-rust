//! Port of `CatCursorCore/Core/CatTypes.swift` — shared vocabulary types.
//!
//! Serde raw string values match the Swift `Codable` raw values exactly.

use serde::{Deserialize, Serialize};

use crate::geom::Point;

/// All animation clips matching the cat-cursor-xi.vercel.app CatClips catalog (plus Drag & Jump).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CatClip {
    #[serde(rename = "idle")]
    Idle,
    #[serde(rename = "walk")]
    Walk,
    #[serde(rename = "run")]
    Run,
    #[serde(rename = "jump")]
    Jump,
    #[serde(rename = "sit")]
    Sit,
    #[serde(rename = "loading")]
    Loading,
    #[serde(rename = "lieDown")]
    LieDown,
    #[serde(rename = "sleep")]
    Sleep,
    #[serde(rename = "wakeUp")]
    WakeUp,
    #[serde(rename = "leftPaw")]
    LeftPaw,
    #[serde(rename = "rightPaw")]
    RightPaw,
    #[serde(rename = "bothPaws")]
    BothPaws,
    #[serde(rename = "drag")]
    Drag,
    #[serde(rename = "spinAndFall")]
    SpinAndFall,
    #[serde(rename = "purrAndTurn")]
    PurrAndTurn,
    #[serde(rename = "stretch")]
    Stretch,
    #[serde(rename = "meow")]
    Meow,
    #[serde(rename = "roll")]
    Roll,
}

impl CatClip {
    pub const ALL: [CatClip; 18] = [
        CatClip::Idle,
        CatClip::Walk,
        CatClip::Run,
        CatClip::Jump,
        CatClip::Sit,
        CatClip::Loading,
        CatClip::LieDown,
        CatClip::Sleep,
        CatClip::WakeUp,
        CatClip::LeftPaw,
        CatClip::RightPaw,
        CatClip::BothPaws,
        CatClip::Drag,
        CatClip::SpinAndFall,
        CatClip::PurrAndTurn,
        CatClip::Stretch,
        CatClip::Meow,
        CatClip::Roll,
    ];

    /// Raw string value, identical to the Swift `rawValue`.
    pub fn as_str(self) -> &'static str {
        match self {
            CatClip::Idle => "idle",
            CatClip::Walk => "walk",
            CatClip::Run => "run",
            CatClip::Jump => "jump",
            CatClip::Sit => "sit",
            CatClip::Loading => "loading",
            CatClip::LieDown => "lieDown",
            CatClip::Sleep => "sleep",
            CatClip::WakeUp => "wakeUp",
            CatClip::LeftPaw => "leftPaw",
            CatClip::RightPaw => "rightPaw",
            CatClip::BothPaws => "bothPaws",
            CatClip::Drag => "drag",
            CatClip::SpinAndFall => "spinAndFall",
            CatClip::PurrAndTurn => "purrAndTurn",
            CatClip::Stretch => "stretch",
            CatClip::Meow => "meow",
            CatClip::Roll => "roll",
        }
    }

    pub fn from_raw(s: &str) -> Option<CatClip> {
        CatClip::ALL.iter().copied().find(|c| c.as_str() == s)
    }

    pub fn display_name(self) -> &'static str {
        match self {
            CatClip::Idle => "Idle",
            CatClip::Walk => "Walk",
            CatClip::Run => "Run",
            CatClip::Jump => "Jump",
            CatClip::Sit => "Sit",
            CatClip::Loading => "Loading",
            CatClip::LieDown => "Lie down",
            CatClip::Sleep => "Sleep",
            CatClip::WakeUp => "Wake up",
            CatClip::LeftPaw => "Left paw",
            CatClip::RightPaw => "Right paw",
            CatClip::BothPaws => "Both paws",
            CatClip::Drag => "Drag",
            CatClip::SpinAndFall => "Spin and fall",
            CatClip::PurrAndTurn => "Purr and turn",
            CatClip::Stretch => "Stretch",
            CatClip::Meow => "Meow",
            CatClip::Roll => "Roll",
        }
    }

    /// Exact logical frame count from cat-cursor-xi.vercel.app `CatClips` (plus Jump).
    pub fn frame_count(self) -> i32 {
        match self {
            CatClip::Idle => 32,
            CatClip::Walk => 16,
            CatClip::Run => 12,
            CatClip::Jump => 24,
            CatClip::Sit => 32,
            CatClip::Loading => 32,
            CatClip::LieDown => 32,
            CatClip::Sleep => 32,
            CatClip::WakeUp => 42,
            CatClip::LeftPaw => 16,
            CatClip::RightPaw => 16,
            CatClip::BothPaws => 20,
            CatClip::Drag => 16,
            CatClip::SpinAndFall => 48,
            CatClip::PurrAndTurn => 40,
            CatClip::Stretch => 24,
            CatClip::Meow => 28,
            CatClip::Roll => 24,
        }
    }

    /// Exact playback duration in seconds from cat-cursor-xi.vercel.app `CatClips` (plus Jump).
    pub fn duration(self) -> f64 {
        match self {
            CatClip::Idle => 4.0,
            CatClip::Walk => 0.72,
            CatClip::Run => 0.44,
            CatClip::Jump => 0.74,
            CatClip::Sit => 4.0,
            CatClip::Loading => 3.2,
            CatClip::LieDown => 2.1,
            CatClip::Sleep => 3.6,
            CatClip::WakeUp => 2.8,
            CatClip::LeftPaw => 0.42,
            CatClip::RightPaw => 0.42,
            CatClip::BothPaws => 0.52,
            CatClip::Drag => 0.72,
            CatClip::SpinAndFall => 3.6,
            CatClip::PurrAndTurn => 2.6,
            CatClip::Stretch => 2.8,
            CatClip::Meow => 1.1,
            CatClip::Roll => 0.64,
        }
    }

    /// Whether this clip loops continuously rather than finishing as a one-shot action.
    pub fn loops(self) -> bool {
        match self {
            CatClip::Idle
            | CatClip::Walk
            | CatClip::Run
            | CatClip::Sit
            | CatClip::Loading
            | CatClip::Sleep
            | CatClip::Stretch
            | CatClip::Roll
            | CatClip::Drag => true,
            CatClip::Jump
            | CatClip::LieDown
            | CatClip::WakeUp
            | CatClip::LeftPaw
            | CatClip::RightPaw
            | CatClip::BothPaws
            | CatClip::SpinAndFall
            | CatClip::PurrAndTurn
            | CatClip::Meow => false,
        }
    }
}

/// Available feline coat palettes (Black & Orange match cat-cursor-xi.vercel.app verbatim).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CatCoat {
    #[serde(rename = "black")]
    Black,
    #[serde(rename = "orange")]
    Orange,
    #[serde(rename = "tuxedo")]
    Tuxedo,
    #[serde(rename = "white")]
    White,
    #[serde(rename = "gray")]
    Gray,
}

impl CatCoat {
    pub const ALL: [CatCoat; 5] = [
        CatCoat::Black,
        CatCoat::Orange,
        CatCoat::Tuxedo,
        CatCoat::White,
        CatCoat::Gray,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            CatCoat::Black => "black",
            CatCoat::Orange => "orange",
            CatCoat::Tuxedo => "tuxedo",
            CatCoat::White => "white",
            CatCoat::Gray => "gray",
        }
    }

    pub fn from_raw(s: &str) -> Option<CatCoat> {
        CatCoat::ALL.iter().copied().find(|c| c.as_str() == s)
    }

    pub fn display_name(self) -> &'static str {
        match self {
            CatCoat::Black => "Black",
            CatCoat::Orange => "Orange",
            CatCoat::Tuxedo => "Tuxedo",
            CatCoat::White => "Snow",
            CatCoat::Gray => "Tabby",
        }
    }
}

impl Default for CatCoat {
    fn default() -> Self {
        CatCoat::Orange
    }
}

/// Positioning mode of the cat overlay relative to the pointer hotspot or display corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CursorFollowMode {
    #[serde(rename = "onPointer")]
    OnPointer,
    #[serde(rename = "companion")]
    Companion,
    #[serde(rename = "cornerRest")]
    CornerRest,
}

impl CursorFollowMode {
    pub const ALL: [CursorFollowMode; 3] = [
        CursorFollowMode::OnPointer,
        CursorFollowMode::Companion,
        CursorFollowMode::CornerRest,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            CursorFollowMode::OnPointer => "onPointer",
            CursorFollowMode::Companion => "companion",
            CursorFollowMode::CornerRest => "cornerRest",
        }
    }

    pub fn from_raw(s: &str) -> Option<CursorFollowMode> {
        CursorFollowMode::ALL.iter().copied().find(|c| c.as_str() == s)
    }

    /// Whether the cat actively tracks and follows the pointer.
    #[inline(always)]
    pub fn follows_cursor(self) -> bool {
        self != CursorFollowMode::CornerRest
    }

    pub fn display_name(self) -> &'static str {
        match self {
            CursorFollowMode::OnPointer => "On cursor",
            CursorFollowMode::Companion => "Companion",
            CursorFollowMode::CornerRest => "Corner",
        }
    }

    /// Screen-space extra offset in points applied in addition to paw-hotspot alignment.
    pub fn offset_points(self) -> Point {
        match self {
            CursorFollowMode::OnPointer => Point::ZERO,
            CursorFollowMode::Companion => Point::new(28.0, -22.0),
            CursorFollowMode::CornerRest => Point::ZERO,
        }
    }
}

impl Default for CursorFollowMode {
    fn default() -> Self {
        CursorFollowMode::OnPointer
    }
}

/// Visual style of the independent zero-lag pointer dot that the cat chases.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PointerDotStyle {
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "classic")]
    Classic,
    #[serde(rename = "laser")]
    Laser,
    /// A little ball of yarn the cat chases (port extension, not in the Swift original).
    #[serde(rename = "yarn")]
    Yarn,
}

impl PointerDotStyle {
    pub const ALL: [PointerDotStyle; 4] = [
        PointerDotStyle::Off,
        PointerDotStyle::Classic,
        PointerDotStyle::Laser,
        PointerDotStyle::Yarn,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            PointerDotStyle::Off => "off",
            PointerDotStyle::Classic => "classic",
            PointerDotStyle::Laser => "laser",
            PointerDotStyle::Yarn => "yarn",
        }
    }

    pub fn from_raw(s: &str) -> Option<PointerDotStyle> {
        PointerDotStyle::ALL.iter().copied().find(|c| c.as_str() == s)
    }

    pub fn display_name(self) -> &'static str {
        match self {
            PointerDotStyle::Off => "Off",
            PointerDotStyle::Classic => "Dot",
            PointerDotStyle::Laser => "Laser",
            PointerDotStyle::Yarn => "Yarn",
        }
    }
}

impl Default for PointerDotStyle {
    fn default() -> Self {
        PointerDotStyle::Classic
    }
}

/// Lightweight 3D vector used by the procedural skeleton, IK solver, and projection pipeline.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3 {
    pub const ZERO: Vec3 = Vec3 { x: 0.0, y: 0.0, z: 0.0 };

    #[inline(always)]
    pub const fn new(x: f64, y: f64, z: f64) -> Vec3 {
        Vec3 { x, y, z }
    }

    #[inline(always)]
    pub fn length(self) -> f64 {
        (self.x * self.x + self.y * self.y + self.z * self.z).sqrt()
    }

    #[inline(always)]
    pub fn normalized(self, fallback: Vec3) -> Vec3 {
        let len = self.length();
        if len <= 1e-6 {
            return fallback;
        }
        Vec3::new(self.x / len, self.y / len, self.z / len)
    }

    /// `normalized` with the Swift default fallback `Vec3(0, 0, 1)`.
    #[inline(always)]
    pub fn normalized_or_z(self) -> Vec3 {
        self.normalized(Vec3::new(0.0, 0.0, 1.0))
    }

    #[inline(always)]
    pub fn dot(self, other: Vec3) -> f64 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    #[inline(always)]
    pub fn cross(self, other: Vec3) -> Vec3 {
        Vec3::new(
            self.y * other.z - self.z * other.y,
            self.z * other.x - self.x * other.z,
            self.x * other.y - self.y * other.x,
        )
    }

    #[inline(always)]
    pub fn lerped(self, target: Vec3, t: f64) -> Vec3 {
        Vec3::new(
            self.x + (target.x - self.x) * t,
            self.y + (target.y - self.y) * t,
            self.z + (target.z - self.z) * t,
        )
    }

    /// Quadratic Bezier evaluation at `t`.
    #[inline(always)]
    pub fn bezier(a: Vec3, b: Vec3, c: Vec3, t: f64) -> Vec3 {
        let k = 1.0 - t;
        let w0 = k * k;
        let w1 = 2.0 * k * t;
        let w2 = t * t;
        Vec3::new(
            a.x * w0 + b.x * w1 + c.x * w2,
            a.y * w0 + b.y * w1 + c.y * w2,
            a.z * w0 + b.z * w1 + c.z * w2,
        )
    }

    /// Rodrigues rotation around unit axis `axis` by `angle` radians.
    #[inline(always)]
    pub fn rotated(self, axis: Vec3, angle: f64) -> Vec3 {
        let c = angle.cos();
        let s = angle.sin();
        let d = self.dot(axis) * (1.0 - c);
        let cr = axis.cross(self);
        Vec3::new(
            self.x * c + cr.x * s + axis.x * d,
            self.y * c + cr.y * s + axis.y * d,
            self.z * c + cr.z * s + axis.z * d,
        )
    }

    /// Rotate around Y axis (yaw) by radians.
    #[inline(always)]
    pub fn rotated_y(self, radians: f64) -> Vec3 {
        let c = radians.cos();
        let s = radians.sin();
        Vec3::new(self.x * c + self.z * s, self.y, -self.x * s + self.z * c)
    }

    /// Rotate around X axis (pitch) by radians.
    #[inline(always)]
    pub fn rotated_x(self, radians: f64) -> Vec3 {
        let c = radians.cos();
        let s = radians.sin();
        Vec3::new(self.x, self.y * c - self.z * s, self.y * s + self.z * c)
    }

    /// Rotate around Z axis (roll) by radians.
    #[inline(always)]
    pub fn rotated_z(self, radians: f64) -> Vec3 {
        let c = radians.cos();
        let s = radians.sin();
        Vec3::new(self.x * c - self.y * s, self.x * s + self.y * c, self.z)
    }
}

impl std::ops::Add for Vec3 {
    type Output = Vec3;
    #[inline(always)]
    fn add(self, rhs: Vec3) -> Vec3 {
        Vec3::new(self.x + rhs.x, self.y + rhs.y, self.z + rhs.z)
    }
}

impl std::ops::Sub for Vec3 {
    type Output = Vec3;
    #[inline(always)]
    fn sub(self, rhs: Vec3) -> Vec3 {
        Vec3::new(self.x - rhs.x, self.y - rhs.y, self.z - rhs.z)
    }
}

impl std::ops::Mul<f64> for Vec3 {
    type Output = Vec3;
    #[inline(always)]
    fn mul(self, rhs: f64) -> Vec3 {
        Vec3::new(self.x * rhs, self.y * rhs, self.z * rhs)
    }
}

impl std::ops::Mul<Vec3> for f64 {
    type Output = Vec3;
    #[inline(always)]
    fn mul(self, rhs: Vec3) -> Vec3 {
        Vec3::new(self * rhs.x, self * rhs.y, self * rhs.z)
    }
}

impl std::ops::Neg for Vec3 {
    type Output = Vec3;
    #[inline(always)]
    fn neg(self) -> Vec3 {
        Vec3::new(-self.x, -self.y, -self.z)
    }
}

/// Facial expression summary (derived from continuous `CatPose.eyes` & `CatPose.mouth`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CatExpression {
    Neutral,
    Blink,
    Happy,
    Sleepy,
    Asleep,
    Meow,
    Dizzy,
    Loading,
}

/// Logical audio categories controllable independently in the menu panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CatSoundCategory {
    Click,
    Scroll,
    Meow,
    Shake,
    Sleep,
}

impl CatSoundCategory {
    pub const ALL: [CatSoundCategory; 5] = [
        CatSoundCategory::Click,
        CatSoundCategory::Scroll,
        CatSoundCategory::Meow,
        CatSoundCategory::Shake,
        CatSoundCategory::Sleep,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            CatSoundCategory::Click => "click",
            CatSoundCategory::Scroll => "scroll",
            CatSoundCategory::Meow => "meow",
            CatSoundCategory::Shake => "shake",
            CatSoundCategory::Sleep => "sleep",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            CatSoundCategory::Click => "Click",
            CatSoundCategory::Scroll => "Scroll",
            CatSoundCategory::Meow => "Meow",
            CatSoundCategory::Shake => "Shake",
            CatSoundCategory::Sleep => "Sleep",
        }
    }
}

/// Master + per-category audio gating policy shared between settings and the sound engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CatSoundPolicy {
    pub master_enabled: bool,
    pub click_enabled: bool,
    pub scroll_enabled: bool,
    pub meow_enabled: bool,
    pub shake_enabled: bool,
    pub sleep_enabled: bool,
}

impl Default for CatSoundPolicy {
    fn default() -> Self {
        CatSoundPolicy {
            master_enabled: true,
            click_enabled: true,
            scroll_enabled: true,
            meow_enabled: true,
            shake_enabled: true,
            sleep_enabled: true,
        }
    }
}

impl CatSoundPolicy {
    /// Returns whether the individual category switch is enabled (ignoring master mute).
    pub fn is_category_enabled(&self, category: CatSoundCategory) -> bool {
        match category {
            CatSoundCategory::Click => self.click_enabled,
            CatSoundCategory::Scroll => self.scroll_enabled,
            CatSoundCategory::Meow => self.meow_enabled,
            CatSoundCategory::Shake => self.shake_enabled,
            CatSoundCategory::Sleep => self.sleep_enabled,
        }
    }

    /// Returns whether playback is allowed for `category` (requires both master and category enabled).
    pub fn allows_category(&self, category: CatSoundCategory) -> bool {
        if !self.master_enabled {
            return false;
        }
        self.is_category_enabled(category)
    }

    /// Returns whether playback is allowed for a discrete [`CatSoundCue`].
    pub fn allows_cue(&self, cue: CatSoundCue) -> bool {
        self.allows_category(cue.category())
    }

    /// Number of individual categories currently turned on (0...5).
    pub fn enabled_category_count(&self) -> i32 {
        CatSoundCategory::ALL
            .iter()
            .filter(|c| self.is_category_enabled(**c))
            .count() as i32
    }
}

/// Sound cues emitted by the state machine for the audio engine.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CatSoundCue {
    Meow { pitch: f32 },
    Purr,
    PawTap { intensity: f32 },
    SpinDizzy,
    RollWhoosh,
    WakeStretch,
}

impl CatSoundCue {
    pub fn category(self) -> CatSoundCategory {
        match self {
            CatSoundCue::PawTap { .. } => CatSoundCategory::Click,
            CatSoundCue::RollWhoosh => CatSoundCategory::Scroll,
            CatSoundCue::Meow { .. } => CatSoundCategory::Meow,
            CatSoundCue::Purr | CatSoundCue::SpinDizzy => CatSoundCategory::Shake,
            CatSoundCue::WakeStretch => CatSoundCategory::Sleep,
        }
    }
}

/// Exact FX channel set ported from cat-cursor-xi.vercel.app `CatPose.fx`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CatFXState {
    pub zzz: f64,
    pub hearts: f64,
    pub stars: f64,
    pub impact_l: f64,
    pub impact_r: f64,
    pub purr: f64,
    pub meow: f64,
    pub loud: f64,
    pub boil: f64,
    pub phase: f64,
}

impl Default for CatFXState {
    fn default() -> Self {
        CatFXState {
            zzz: 0.0,
            hearts: 0.0,
            stars: 0.0,
            impact_l: 0.0,
            impact_r: 0.0,
            purr: 0.0,
            meow: 0.0,
            loud: 1.0,
            boil: 0.0,
            phase: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_raw_values_roundtrip() {
        for clip in CatClip::ALL {
            let s = serde_json::to_string(&clip).unwrap();
            let back: CatClip = serde_json::from_str(&s).unwrap();
            assert_eq!(clip, back);
        }
        assert_eq!(serde_json::to_string(&CatClip::LieDown).unwrap(), "\"lieDown\"");
        assert_eq!(serde_json::to_string(&CatClip::SpinAndFall).unwrap(), "\"spinAndFall\"");
        for style in PointerDotStyle::ALL {
            let s = serde_json::to_string(&style).unwrap();
            let back: PointerDotStyle = serde_json::from_str(&s).unwrap();
            assert_eq!(style, back);
        }
        assert_eq!(serde_json::to_string(&PointerDotStyle::Yarn).unwrap(), "\"yarn\"");
    }

    #[test]
    fn vec3_ops() {
        let a = Vec3::new(1.0, 0.0, 0.0);
        let b = Vec3::new(0.0, 1.0, 0.0);
        assert_eq!(a.cross(b), Vec3::new(0.0, 0.0, 1.0));
        let r = a.rotated_z(std::f64::consts::FRAC_PI_2);
        assert!(r.x.abs() < 1e-12 && (r.y - 1.0).abs() < 1e-12 && r.z.abs() < 1e-12);
    }
}
