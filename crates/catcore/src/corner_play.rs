//! Port of `CatCursorCore/Core/CornerPlayDirector.swift` — corner-play / Dock environment types
//! and pure Dock geometry & sequence planning.
//!
//! Coordinate system: Cocoa logical coordinates (origin bottom-left, +Y up), exactly like the
//! Swift original; see [`crate::geom`].
//!
//! Mapping notes:
//! - `CGFloat` → `f64`; `CGPoint`/`CGRect` → [`Point`]/[`Rect`]; Swift `Int` → `i32`.
//! - `Codable` string raw values are preserved exactly via `#[serde(rename = ...)]`.
//! - `CaseIterable` → `pub const ALL`; `Identifiable` → an `id()` method / `id` field.
//! - Swift default arguments do not exist in Rust; call sites pass the Swift default values
//!   explicitly (documented on each function).

use serde::{Deserialize, Serialize};

use crate::geom::{Point, Rect};
use crate::skeleton::CatProjection;
use crate::typing_avoidance::TypingAvoidanceGeometry;

// Swift `CatProjection.renderAnchorYFactor` (CatSkeleton.swift:979) is provided by the ported
// `skeleton.rs` as `CatProjection::RENDER_ANCHOR_Y_FACTOR` and used directly below.

/// Dock edge position on the active macOS display.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DockOrientation {
    #[serde(rename = "bottom")]
    Bottom,
    #[serde(rename = "left")]
    Left,
    #[serde(rename = "right")]
    Right,
}

impl DockOrientation {
    /// Raw string value, identical to the Swift `rawValue`.
    pub fn as_str(self) -> &'static str {
        match self {
            DockOrientation::Bottom => "bottom",
            DockOrientation::Left => "left",
            DockOrientation::Right => "right",
        }
    }

    /// Swift `RawRepresentable.init?(rawValue:)`.
    pub fn from_raw(s: &str) -> Option<DockOrientation> {
        match s {
            "bottom" => Some(DockOrientation::Bottom),
            "left" => Some(DockOrientation::Left),
            "right" => Some(DockOrientation::Right),
            _ => None,
        }
    }
}

impl Default for DockOrientation {
    /// Swift default argument `dockOrientation: DockOrientation = .bottom`.
    fn default() -> Self {
        DockOrientation::Bottom
    }
}

/// Screen-space bounding rect of a single macOS Dock item (in Cocoa coordinates: origin bottom-left, +Y up).
#[derive(Clone, Debug, PartialEq)]
pub struct DockIconTarget {
    /// Swift `Identifiable.id`.
    pub id: String,
    pub title: String,
    pub frame: Rect,
}

impl DockIconTarget {
    pub fn new(id: impl Into<String>, title: impl Into<String>, frame: Rect) -> DockIconTarget {
        DockIconTarget {
            id: id.into(),
            title: title.into(),
            frame: frame.standardized(),
        }
    }
}

/// Desktop & Dock geometry snapshot supplied to `CatStateMachine` for `.cornerRest` Dock play.
#[derive(Clone, Debug, PartialEq)]
pub struct CornerEnvironment {
    pub screen_visible_frame: Rect,
    pub screen_frame: Rect,
    pub dock_orientation: DockOrientation,
    pub dock_rect: Option<Rect>,
    pub dock_icons: Vec<DockIconTarget>,
}

impl CornerEnvironment {
    /// Swift initializer defaults — `screenFrame: CGRect? = nil`,
    /// `dockOrientation: DockOrientation = .bottom`, `dockRect: CGRect? = nil`,
    /// `dockIcons: [DockIconTarget] = []` — pass `None` / `DockOrientation::default()` /
    /// `None` / `Vec::new()` respectively (Rust has no default arguments).
    pub fn new(
        screen_visible_frame: Rect,
        screen_frame: Option<Rect>,
        dock_orientation: DockOrientation,
        dock_rect: Option<Rect>,
        dock_icons: Vec<DockIconTarget>,
    ) -> CornerEnvironment {
        let vis = screen_visible_frame.standardized();
        CornerEnvironment {
            screen_visible_frame: vis,
            screen_frame: screen_frame.unwrap_or(vis).standardized(),
            dock_orientation,
            dock_rect: dock_rect.map(|r| r.standardized()),
            dock_icons,
        }
    }

    pub fn is_dock_visible(&self) -> bool {
        self.dock_rect.is_some() && !self.dock_icons.is_empty()
    }
}

/// Active autonomous play episode while the cat is in `.cornerRest` mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CornerActivityKind {
    #[serde(rename = "resting")]
    Resting,
    #[serde(rename = "dockHopping")]
    DockHopping,
}

impl CornerActivityKind {
    /// Swift `CaseIterable.allCases`.
    pub const ALL: [CornerActivityKind; 2] =
        [CornerActivityKind::Resting, CornerActivityKind::DockHopping];

    /// Raw string value, identical to the Swift `rawValue`.
    pub fn as_str(self) -> &'static str {
        match self {
            CornerActivityKind::Resting => "resting",
            CornerActivityKind::DockHopping => "dockHopping",
        }
    }

    /// Swift `RawRepresentable.init?(rawValue:)`.
    pub fn from_raw(s: &str) -> Option<CornerActivityKind> {
        CornerActivityKind::ALL
            .iter()
            .copied()
            .find(|k| k.as_str() == s)
    }

    /// Swift `Identifiable.id` == `rawValue`.
    pub fn id(self) -> &'static str {
        self.as_str()
    }
}

// MARK: - Pure Dock Geometry & Sequence Planning

/// Swift: `enum CornerPlayGeometry` (static namespace) → unit struct + associated functions.
pub struct CornerPlayGeometry;

impl CornerPlayGeometry {
    /// Computes the cat's body-center coordinate so its standing paws (`y = position.y - ppu * 0.56`)
    /// land squarely on the top edge of `icon` while keeping the cat safely inside `screen_frame`.
    pub fn dock_icon_perch_center(
        icon: &DockIconTarget,
        orientation: DockOrientation,
        screen_frame: Rect,
        pixels_per_unit: f64,
    ) -> Point {
        let ppu = 16.0_f64.max(pixels_per_unit);
        let paw_anchor_offset = ppu * CatProjection::RENDER_ANCHOR_Y_FACTOR;
        // Seat paws ~3pt onto the icon's upper bevel so the cat visually rests ON the app icon.
        let seat_overlap: f64 = 4.0_f64.min(1.5_f64.max(icon.frame.height * 0.06));

        let (raw_x, raw_y): (f64, f64) = match orientation {
            DockOrientation::Bottom => (
                icon.frame.mid_x(),
                (icon.frame.max_y() - seat_overlap) + paw_anchor_offset,
            ),
            DockOrientation::Left => (
                (icon.frame.mid_x() + 4.0).max(screen_frame.min_x() + ppu * 0.68),
                (icon.frame.max_y() - seat_overlap) + paw_anchor_offset,
            ),
            DockOrientation::Right => (
                (icon.frame.mid_x() - 4.0).min(screen_frame.max_x() - ppu * 0.68),
                (icon.frame.max_y() - seat_overlap) + paw_anchor_offset,
            ),
        };

        let min_x = screen_frame.min_x() + ppu * 0.62;
        let max_x = screen_frame.max_x() - ppu * 0.62;
        let min_y = screen_frame.min_y() + paw_anchor_offset;
        let max_y = screen_frame.max_y() - ppu * 1.10;

        let clamped_x = if min_x <= max_x {
            raw_x.max(min_x).min(max_x)
        } else {
            screen_frame.mid_x()
        };
        let clamped_y = if min_y <= max_y {
            raw_y.max(min_y).min(max_y)
        } else {
            screen_frame.mid_y()
        };
        // Swift `.rounded()` (toNearestOrAwayFromZero) == Rust `f64::round`.
        Point::new(clamped_x.round(), clamped_y.round())
    }

    /// Computes a grounded takeoff spot inside `visible_frame` near the target Dock icon so the cat
    /// trots up to the Dock edge, aims cleanly, and leaps onto the icon.
    /// Swift labels `toward icon:` / `from currentPosition:` dropped (not valid Rust syntax).
    pub fn dock_launch_position(
        icon: &DockIconTarget,
        orientation: DockOrientation,
        visible_frame: Rect,
        current_position: Point,
        pixels_per_unit: f64,
    ) -> Point {
        let safe =
            TypingAvoidanceGeometry::safe_screen_bounds(visible_frame, pixels_per_unit);

        let (raw_x, raw_y): (f64, f64) = match orientation {
            DockOrientation::Bottom => {
                let side_sign: f64 = if current_position.x >= icon.frame.mid_x() {
                    1.0
                } else {
                    -1.0
                };
                (
                    icon.frame.mid_x()
                        + side_sign * 85.0_f64.min(42.0_f64.max(icon.frame.width * 1.15)),
                    safe.min_y() + 10.0,
                )
            }
            DockOrientation::Left => (safe.min_x() + 14.0, icon.frame.mid_y()),
            DockOrientation::Right => (safe.max_x() - 14.0, icon.frame.mid_y()),
        };

        let clamped_x = raw_x.max(safe.min_x()).min(safe.max_x());
        let clamped_y = raw_y.max(safe.min_y()).min(safe.max_y());
        Point::new(clamped_x.round(), clamped_y.round())
    }

    /// Returns `true` when the user's pointer enters the Dock zone so the cat politely yields space.
    ///
    /// Swift default `margin: CGFloat = 22.0` — pass `22.0` explicitly (Rust has no default arguments).
    pub fn is_pointer_over_dock(pointer: Point, dock_rect: Option<Rect>, margin: f64) -> bool {
        let Some(dock_rect) = dock_rect else {
            return false;
        };
        dock_rect.inset(-margin, -margin).contains_point(pointer)
    }

    /// Fallback estimated Dock icon rects when Accessibility permission is not yet granted.
    /// Returns `None` when the Dock appears hidden/auto-hidden (`visible_frame` has no Dock inset).
    ///
    /// Swift returns the labeled tuple `(dockRect: CGRect, icons: [DockIconTarget])?`; Rust returns
    /// `Option<(Rect, Vec<DockIconTarget>)>` — destructure positionally as `(dock_rect, icons)`.
    pub fn build_estimated_dock_layout(
        screen_frame: Rect,
        visible_frame: Rect,
        orientation: DockOrientation,
        raw_tile_size: f64,
        raw_icon_count: i32,
    ) -> Option<(Rect, Vec<DockIconTarget>)> {
        let screen = screen_frame.standardized();
        let visible = visible_frame.standardized();
        let count = raw_icon_count.clamp(3, 28); // max(3, min(28, rawIconCount))
        let base_tile = raw_tile_size.max(28.0).min(86.0);
        let gap: f64 = 6.0;

        match orientation {
            DockOrientation::Bottom => {
                let inset = visible.min_y() - screen.min_y();
                if inset < 24.0 {
                    return None;
                }
                let max_avail_width = 120.0_f64.max(screen.width - 48.0);
                let tile = base_tile
                    .min(24.0_f64.max(inset - 14.0))
                    .min((max_avail_width - ((count - 1) as f64) * gap) / (count as f64));
                let total_width = (count as f64) * tile + ((count - 1) as f64) * gap;
                let start_x = screen.mid_x() - total_width * 0.5;
                let icon_y = screen.min_y() + 6.0_f64.max((inset - tile) * 0.42);
                let dock_rect = Rect::new(
                    screen.min_x().max(start_x - 14.0),
                    screen.min_y(),
                    screen.width.min(total_width + 28.0),
                    inset,
                );
                let mut icons = Vec::with_capacity(count as usize);
                for idx in 0..count {
                    let rect = Rect::new(
                        start_x + (idx as f64) * (tile + gap),
                        icon_y,
                        tile,
                        tile,
                    );
                    icons.push(DockIconTarget::new(
                        format!("est-bottom-{}", idx),
                        format!("App {}", idx + 1),
                        rect,
                    ));
                }
                Some((dock_rect, icons))
            }
            DockOrientation::Left => {
                let inset = visible.min_x() - screen.min_x();
                if inset < 24.0 {
                    return None;
                }
                let max_avail_height = 120.0_f64.max(screen.height - 80.0);
                let tile = base_tile
                    .min(24.0_f64.max(inset - 14.0))
                    .min((max_avail_height - ((count - 1) as f64) * gap) / (count as f64));
                let total_height = (count as f64) * tile + ((count - 1) as f64) * gap;
                let top_y = screen.mid_y() + total_height * 0.5;
                let icon_x = screen.min_x() + 6.0_f64.max((inset - tile) * 0.42);
                let dock_rect = Rect::new(
                    screen.min_x(),
                    screen.min_y().max(top_y - total_height - 14.0),
                    inset,
                    screen.height.min(total_height + 28.0),
                );
                let mut icons = Vec::with_capacity(count as usize);
                for idx in 0..count {
                    let y = top_y - ((idx + 1) as f64) * tile - (idx as f64) * gap;
                    let rect = Rect::new(icon_x, y, tile, tile);
                    icons.push(DockIconTarget::new(
                        format!("est-left-{}", idx),
                        format!("App {}", idx + 1),
                        rect,
                    ));
                }
                Some((dock_rect, icons))
            }
            DockOrientation::Right => {
                let inset = screen.max_x() - visible.max_x();
                if inset < 24.0 {
                    return None;
                }
                let max_avail_height = 120.0_f64.max(screen.height - 80.0);
                let tile = base_tile
                    .min(24.0_f64.max(inset - 14.0))
                    .min((max_avail_height - ((count - 1) as f64) * gap) / (count as f64));
                let total_height = (count as f64) * tile + ((count - 1) as f64) * gap;
                let top_y = screen.mid_y() + total_height * 0.5;
                let icon_x = visible.max_x() + 6.0_f64.max((inset - tile) * 0.42);
                let dock_rect = Rect::new(
                    visible.max_x(),
                    screen.min_y().max(top_y - total_height - 14.0),
                    inset,
                    screen.height.min(total_height + 28.0),
                );
                let mut icons = Vec::with_capacity(count as usize);
                for idx in 0..count {
                    let y = top_y - ((idx + 1) as f64) * tile - (idx as f64) * gap;
                    let rect = Rect::new(icon_x, y, tile, tile);
                    icons.push(DockIconTarget::new(
                        format!("est-right-{}", idx),
                        format!("App {}", idx + 1),
                        rect,
                    ));
                }
                Some((dock_rect, icons))
            }
        }
    }

    /// Selects a playful sequence of 4–7 Dock icon indices that bounds back and forth across
    /// app icons (mixing snappy adjacent hops, longer cross-Dock leaps, and direction reversals).
    pub fn build_dock_hop_sequence(
        icon_count: i32,
        start_index: i32,
        hop_count: i32,
        rng: &mut CornerPRNG,
    ) -> Vec<i32> {
        if icon_count <= 0 {
            return Vec::new();
        }
        let clamped_start = start_index.max(0).min(icon_count - 1);
        let mut seq: Vec<i32> = vec![clamped_start];
        if icon_count < 2 {
            return seq;
        }

        let target_hops = hop_count.min(7).max(2);
        let mut current = clamped_start;
        let mut direction: i32 = if clamped_start > icon_count / 2 { -1 } else { 1 };
        let mut same_dir_streak: i32 = 0;

        for hop_idx in 0..target_hops {
            let max_jump = 3.min(icon_count - 1);
            let step_mag: i32 = if hop_idx % 3 == 2 && max_jump >= 2 {
                // Occasional energetic longer leap across 2–3 icons
                rng.next_int_in(2..=max_jump)
            } else {
                // Crisp adjacent or 2-icon playful bound
                rng.next_int_in(1..=2.min(max_jump))
            };

            // Guarantee back-and-forth play across the Dock by reversing every 2–3 hops.
            // (Short-circuit evaluation matches Swift exactly: `next_double()` is only drawn
            // when `same_dir_streak == 2`, keeping the PRNG stream identical.)
            if same_dir_streak >= 2 && (same_dir_streak >= 3 || rng.next_double() < 0.58) {
                direction = -direction;
                same_dir_streak = 0;
            }

            let mut candidate = current + direction * step_mag;
            if candidate < 0 || candidate >= icon_count {
                direction = -direction;
                same_dir_streak = 0;
                candidate = (current + direction * step_mag).max(0).min(icon_count - 1);
            }
            if candidate == current {
                candidate = if current + 1 < icon_count {
                    current + 1
                } else {
                    (current - 1).max(0)
                };
            }
            seq.push(candidate);
            current = candidate;
            same_dir_streak += 1;
        }
        seq
    }
}

// MARK: - Lightweight Deterministic PRNG

/// SplitMix64-inspired PRNG keeping Dock play organic at runtime and 100% deterministic in tests.
///
/// Swift `struct CornerPRNG: Sendable`. Deliberately **not** `Copy` (unlike plain data value
/// types): silently duplicating PRNG state on pass-by-value would be a hazard in Rust; all Swift
/// call sites use `inout`, which maps to `&mut self` here.
#[derive(Clone, Debug, PartialEq)]
pub struct CornerPRNG {
    state: u64,
}

impl CornerPRNG {
    pub fn new(seed: u64) -> CornerPRNG {
        CornerPRNG {
            state: if seed == 0 { 0x9E37_79B9_7F4A_7C15 } else { seed },
        }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn next_double(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) / ((1u64 << 53) as f64)
    }

    pub fn next_double_in(&mut self, range: std::ops::RangeInclusive<f64>) -> f64 {
        let (low, high) = range.into_inner();
        low + (high - low) * self.next_double()
    }

    pub fn next_int_in(&mut self, range: std::ops::RangeInclusive<i32>) -> i32 {
        let (low, high) = range.into_inner();
        let span = (high as i64) - (low as i64) + 1;
        if span <= 1 {
            return low;
        }
        low + ((self.next_u64() % (span as u64)) as i64) as i32
    }
}

// MARK: - Autonomous Corner Activity Scheduler

/// Swift `struct CornerActivityScheduler: Sendable`. Not `Copy` (stateful, mutating) — see
/// [`CornerPRNG`] for the rationale.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CornerActivityScheduler {
    plays_since_rest: i32,
}

impl CornerActivityScheduler {
    pub fn new() -> CornerActivityScheduler {
        CornerActivityScheduler::default()
    }

    pub fn reset(&mut self) {
        self.plays_since_rest = 0;
    }

    pub fn record_played(&mut self, activity: CornerActivityKind) {
        if activity == CornerActivityKind::Resting {
            self.plays_since_rest = 0;
        } else {
            self.plays_since_rest += 1;
        }
    }

    /// Alternates Dock icon hopping sessions with cozy corner rest/nap beats.
    /// Gracefully returns `.resting` when the Dock is hidden or occupied by the user's pointer.
    pub fn next_activity(
        &mut self,
        environment: &CornerEnvironment,
        pointer_position: Point,
        idle_sleep_enabled: bool,
    ) -> CornerActivityKind {
        let dock_eligible = environment.is_dock_visible()
            && environment.dock_icons.len() >= 2
            && !CornerPlayGeometry::is_pointer_over_dock(
                pointer_position,
                environment.dock_rect,
                22.0, // Swift default `margin: CGFloat = 22.0`
            );

        if !dock_eligible {
            return CornerActivityKind::Resting;
        }

        // After 2 Dock hopping sessions, enjoy a cozy rest/nap in the corner before hopping again
        if idle_sleep_enabled && self.plays_since_rest >= 2 {
            self.plays_since_rest = 0;
            return CornerActivityKind::Resting;
        }

        CornerActivityKind::DockHopping
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect::new(0.0, 0.0, 1920.0, 1080.0);

    fn assert_rect_approx(actual: Rect, expected: Rect) {
        let eps = 1e-9;
        assert!(
            (actual.x - expected.x).abs() < eps
                && (actual.y - expected.y).abs() < eps
                && (actual.width - expected.width).abs() < eps
                && (actual.height - expected.height).abs() < eps,
            "rect mismatch: {:?} vs {:?}",
            actual,
            expected
        );
    }

    fn icon(id: &str, frame: Rect) -> DockIconTarget {
        DockIconTarget::new(id, "App", frame)
    }

    #[test]
    fn serde_raw_values_match_swift() {
        assert_eq!(
            serde_json::to_string(&DockOrientation::Bottom).unwrap(),
            "\"bottom\""
        );
        assert_eq!(serde_json::to_string(&DockOrientation::Left).unwrap(), "\"left\"");
        assert_eq!(
            serde_json::to_string(&DockOrientation::Right).unwrap(),
            "\"right\""
        );
        assert_eq!(
            serde_json::to_string(&CornerActivityKind::Resting).unwrap(),
            "\"resting\""
        );
        assert_eq!(
            serde_json::to_string(&CornerActivityKind::DockHopping).unwrap(),
            "\"dockHopping\""
        );
        assert_eq!(
            serde_json::from_str::<CornerActivityKind>("\"dockHopping\"").unwrap(),
            CornerActivityKind::DockHopping
        );
        assert_eq!(
            serde_json::from_str::<DockOrientation>("\"left\"").unwrap(),
            DockOrientation::Left
        );
        assert!(serde_json::from_str::<DockOrientation>("\"top\"").is_err());
    }

    #[test]
    fn raw_value_roundtrips() {
        assert_eq!(DockOrientation::Bottom.as_str(), "bottom");
        assert_eq!(DockOrientation::from_raw("right"), Some(DockOrientation::Right));
        assert_eq!(DockOrientation::from_raw("top"), None);
        assert_eq!(CornerActivityKind::DockHopping.as_str(), "dockHopping");
        assert_eq!(CornerActivityKind::DockHopping.id(), "dockHopping");
        assert_eq!(
            CornerActivityKind::from_raw("resting"),
            Some(CornerActivityKind::Resting)
        );
        assert_eq!(CornerActivityKind::ALL.len(), 2);
        assert_eq!(DockOrientation::default(), DockOrientation::Bottom);
    }

    #[test]
    fn dock_icon_target_standardizes_frame() {
        let t = DockIconTarget::new("ax-0", "Terminal", Rect::new(10.0, 10.0, -5.0, -5.0));
        assert_eq!(t.id, "ax-0");
        assert_eq!(t.title, "Terminal");
        assert_eq!(t.frame, Rect::new(5.0, 5.0, 5.0, 5.0));
    }

    #[test]
    fn corner_environment_init_and_visibility() {
        let vis = Rect::new(0.0, 80.0, 1920.0, 1000.0);
        let env = CornerEnvironment::new(vis, None, DockOrientation::default(), None, Vec::new());
        assert_eq!(env.screen_visible_frame, vis);
        assert_eq!(env.screen_frame, vis); // screenFrame ?? vis
        assert_eq!(env.dock_orientation, DockOrientation::Bottom);
        assert!(!env.is_dock_visible());

        let icons = vec![
            icon("a", Rect::new(100.0, 0.0, 60.0, 60.0)),
            icon("b", Rect::new(170.0, 0.0, 60.0, 60.0)),
        ];
        let env2 = CornerEnvironment::new(
            vis,
            Some(Rect::new(0.0, 0.0, -1920.0, -1080.0)),
            DockOrientation::Left,
            Some(Rect::new(0.0, 0.0, 80.0, -1080.0)),
            icons,
        );
        assert_eq!(
            env2.screen_frame,
            Rect::new(-1920.0, -1080.0, 1920.0, 1080.0)
        );
        assert_eq!(env2.dock_rect, Some(Rect::new(0.0, -1080.0, 80.0, 1080.0)));
        assert!(env2.is_dock_visible());

        // dockRect set but no icons -> not visible.
        let env3 = CornerEnvironment::new(
            vis,
            None,
            DockOrientation::Bottom,
            Some(Rect::new(0.0, 0.0, 100.0, 80.0)),
            Vec::new(),
        );
        assert!(!env3.is_dock_visible());
    }

    #[test]
    fn dock_icon_perch_center_vectors() {
        // Generated from a line-by-line simulation of the Swift original.
        let bottom_icon = icon("b", Rect::new(100.0, 0.0, 60.0, 60.0));
        assert_eq!(
            CornerPlayGeometry::dock_icon_perch_center(
                &bottom_icon,
                DockOrientation::Bottom,
                SCREEN,
                100.0
            ),
            Point::new(130.0, 112.0)
        );
        // ppu clamped to >= 16.
        assert_eq!(
            CornerPlayGeometry::dock_icon_perch_center(
                &bottom_icon,
                DockOrientation::Bottom,
                SCREEN,
                8.0
            ),
            Point::new(130.0, 65.0)
        );
        let left_icon = icon("l", Rect::new(0.0, 300.0, 60.0, 60.0));
        assert_eq!(
            CornerPlayGeometry::dock_icon_perch_center(
                &left_icon,
                DockOrientation::Left,
                SCREEN,
                100.0
            ),
            Point::new(68.0, 412.0)
        );
        let right_icon = icon("r", Rect::new(1860.0, 300.0, 60.0, 60.0));
        assert_eq!(
            CornerPlayGeometry::dock_icon_perch_center(
                &right_icon,
                DockOrientation::Right,
                SCREEN,
                100.0
            ),
            Point::new(1852.0, 412.0)
        );
    }

    #[test]
    fn dock_launch_position_vectors() {
        let bottom_icon = icon("b", Rect::new(100.0, 0.0, 60.0, 60.0));
        let visible_bottom = Rect::new(0.0, 80.0, 1920.0, 1000.0);
        // Current position right of the icon -> launch spot to the right.
        assert_eq!(
            CornerPlayGeometry::dock_launch_position(
                &bottom_icon,
                DockOrientation::Bottom,
                visible_bottom,
                Point::new(500.0, 300.0),
                100.0
            ),
            Point::new(199.0, 207.0)
        );
        // Current position left of the icon -> side sign flips, clamped to safe.minX.
        assert_eq!(
            CornerPlayGeometry::dock_launch_position(
                &bottom_icon,
                DockOrientation::Bottom,
                visible_bottom,
                Point::new(50.0, 300.0),
                100.0
            ),
            Point::new(131.0, 207.0)
        );
        let left_icon = icon("l", Rect::new(0.0, 300.0, 60.0, 60.0));
        assert_eq!(
            CornerPlayGeometry::dock_launch_position(
                &left_icon,
                DockOrientation::Left,
                Rect::new(80.0, 0.0, 1840.0, 1080.0),
                Point::new(500.0, 300.0),
                100.0
            ),
            Point::new(225.0, 330.0)
        );
        let right_icon = icon("r", Rect::new(1860.0, 300.0, 60.0, 60.0));
        assert_eq!(
            CornerPlayGeometry::dock_launch_position(
                &right_icon,
                DockOrientation::Right,
                Rect::new(0.0, 0.0, 1840.0, 1080.0),
                Point::new(500.0, 300.0),
                100.0
            ),
            Point::new(1695.0, 330.0)
        );
    }

    #[test]
    fn is_pointer_over_dock_checks() {
        let dock = Some(Rect::new(0.0, 0.0, 500.0, 80.0));
        assert!(CornerPlayGeometry::is_pointer_over_dock(
            Point::new(250.0, 40.0),
            dock,
            22.0
        ));
        // Inside the 22pt margin below the Dock.
        assert!(CornerPlayGeometry::is_pointer_over_dock(
            Point::new(250.0, -10.0),
            dock,
            22.0
        ));
        assert!(!CornerPlayGeometry::is_pointer_over_dock(
            Point::new(250.0, 200.0),
            dock,
            22.0
        ));
        assert!(!CornerPlayGeometry::is_pointer_over_dock(
            Point::new(250.0, 40.0),
            None,
            22.0
        ));
    }

    #[test]
    fn build_estimated_dock_layout_bottom() {
        let (dock_rect, icons) = CornerPlayGeometry::build_estimated_dock_layout(
            SCREEN,
            Rect::new(0.0, 80.0, 1920.0, 1000.0),
            DockOrientation::Bottom,
            64.0,
            5,
        )
        .expect("layout expected");
        assert_rect_approx(dock_rect, Rect::new(774.0, 0.0, 372.0, 80.0));
        assert_eq!(icons.len(), 5);
        assert_eq!(icons[0].id, "est-bottom-0");
        assert_eq!(icons[0].title, "App 1");
        assert_rect_approx(icons[0].frame, Rect::new(788.0, 6.72, 64.0, 64.0));
        assert_rect_approx(icons[4].frame, Rect::new(1068.0, 6.72, 64.0, 64.0));
        assert_eq!(icons[4].id, "est-bottom-4");
        assert_eq!(icons[4].title, "App 5");
    }

    #[test]
    fn build_estimated_dock_layout_left() {
        let (dock_rect, icons) = CornerPlayGeometry::build_estimated_dock_layout(
            SCREEN,
            Rect::new(80.0, 0.0, 1840.0, 1080.0),
            DockOrientation::Left,
            64.0,
            4,
        )
        .expect("layout expected");
        assert_rect_approx(dock_rect, Rect::new(0.0, 389.0, 80.0, 302.0));
        assert_eq!(icons.len(), 4);
        assert_rect_approx(icons[0].frame, Rect::new(6.72, 613.0, 64.0, 64.0));
        assert_rect_approx(icons[3].frame, Rect::new(6.72, 403.0, 64.0, 64.0));
        assert_eq!(icons[2].id, "est-left-2");
    }

    #[test]
    fn build_estimated_dock_layout_right() {
        let (dock_rect, icons) = CornerPlayGeometry::build_estimated_dock_layout(
            SCREEN,
            Rect::new(0.0, 0.0, 1840.0, 1080.0),
            DockOrientation::Right,
            50.0,
            3,
        )
        .expect("layout expected");
        assert_rect_approx(dock_rect, Rect::new(1840.0, 445.0, 80.0, 190.0));
        assert_eq!(icons.len(), 3);
        assert_rect_approx(icons[0].frame, Rect::new(1852.6, 571.0, 50.0, 50.0));
        assert_rect_approx(icons[2].frame, Rect::new(1852.6, 459.0, 50.0, 50.0));
        assert_eq!(icons[1].id, "est-right-1");
    }

    #[test]
    fn build_estimated_dock_layout_hidden_dock_returns_none() {
        // visibleFrame == screenFrame -> no Dock inset.
        assert!(CornerPlayGeometry::build_estimated_dock_layout(
            SCREEN,
            SCREEN,
            DockOrientation::Bottom,
            64.0,
            5
        )
        .is_none());
        assert!(CornerPlayGeometry::build_estimated_dock_layout(
            SCREEN,
            SCREEN,
            DockOrientation::Left,
            64.0,
            5
        )
        .is_none());
        assert!(CornerPlayGeometry::build_estimated_dock_layout(
            SCREEN,
            SCREEN,
            DockOrientation::Right,
            64.0,
            5
        )
        .is_none());
    }

    #[test]
    fn build_estimated_dock_layout_clamps_tile_and_count() {
        let (dock_rect, icons) = CornerPlayGeometry::build_estimated_dock_layout(
            SCREEN,
            Rect::new(0.0, 80.0, 1920.0, 1000.0),
            DockOrientation::Bottom,
            200.0, // clamped to baseTile 86
            100,   // clamped to count 28
        )
        .expect("layout expected");
        assert_eq!(icons.len(), 28);
        assert_rect_approx(dock_rect, Rect::new(10.0, 0.0, 1900.0, 80.0));
        assert_rect_approx(
            icons[0].frame,
            Rect::new(24.0, 7.95, 61.07142857142857, 61.07142857142857),
        );
        // Tiny inputs clamp upward: count >= 3, tile >= 28-ish bounds.
        let (_, icons2) = CornerPlayGeometry::build_estimated_dock_layout(
            SCREEN,
            Rect::new(0.0, 80.0, 1920.0, 1000.0),
            DockOrientation::Bottom,
            1.0,
            0,
        )
        .expect("layout expected");
        assert_eq!(icons2.len(), 3);
    }

    #[test]
    fn corner_prng_deterministic_vectors() {
        // Vectors generated from a line-by-line BigInt simulation of the Swift original.
        let mut rng = CornerPRNG::new(0);
        assert_eq!(rng.next_u64(), 0x6E78_9E6A_A1B9_65F4);
        assert_eq!(rng.next_u64(), 0x06C4_5D18_8009_454F);
        assert_eq!(rng.next_u64(), 0xF88B_B8A8_724C_81EC);

        let mut rng = CornerPRNG::new(1);
        assert_eq!(rng.next_u64(), 0x910A_2DEC_8902_5CC1);
        assert_eq!(rng.next_u64(), 0xBEEB_8DA1_658E_EC67);
        assert_eq!(rng.next_u64(), 0xF893_A2EE_FB32_555E);

        let mut rng = CornerPRNG::new(42);
        assert_eq!(rng.next_u64(), 0xBDD7_3226_2FEB_6E95);
        assert_eq!(rng.next_u64(), 0x28EF_E333_B266_F103);
        assert_eq!(rng.next_u64(), 0x4752_6757_130F_9F52);

        let mut rng = CornerPRNG::new(12345);
        assert_eq!(rng.next_u64(), 0x2211_8258_A9D1_11A0);
        assert_eq!(rng.next_u64(), 0x346E_DCE5_F713_F8ED);
        assert_eq!(rng.next_u64(), 0x1E9A_57BC_80E6_721D);
    }

    #[test]
    fn corner_prng_doubles_and_ranges() {
        let mut rng = CornerPRNG::new(0);
        let d0 = rng.next_double();
        let d1 = rng.next_double();
        let d2 = rng.next_double();
        assert!((d0 - 0.43152799704850997).abs() < 1e-15);
        assert!((d1 - 0.026433771592597743).abs() < 1e-15);
        assert!((d2 - 0.9708819781538285).abs() < 1e-15);

        let mut rng = CornerPRNG::new(0);
        assert_eq!(
            [rng.next_int_in(1..=2), rng.next_int_in(1..=2), rng.next_int_in(1..=2), rng.next_int_in(1..=2)],
            [1, 2, 1, 2]
        );
        let mut rng = CornerPRNG::new(0);
        assert_eq!(
            [rng.next_int_in(4..=6), rng.next_int_in(4..=6), rng.next_int_in(4..=6)],
            [4, 5, 5]
        );
        let mut rng = CornerPRNG::new(0);
        assert_eq!(
            [rng.next_int_in(0..=2), rng.next_int_in(0..=2), rng.next_int_in(0..=2)],
            [0, 1, 1]
        );
        let mut rng = CornerPRNG::new(0);
        assert_eq!(
            [rng.next_int_in(2..=3), rng.next_int_in(2..=3), rng.next_int_in(2..=3)],
            [2, 3, 2]
        );
        // Degenerate single-value range always returns the lower bound without drawing.
        let mut rng = CornerPRNG::new(0);
        assert_eq!(rng.next_int_in(5..=5), 5);

        let mut rng = CornerPRNG::new(0);
        let r0 = rng.next_double_in(1.5..=2.5);
        let r1 = rng.next_double_in(1.5..=2.5);
        assert!((r0 - 1.93152799704851).abs() < 1e-12);
        assert!((r1 - 1.5264337715925977).abs() < 1e-12);

        // Same seed -> identical streams.
        let mut a = CornerPRNG::new(42);
        let mut b = CornerPRNG::new(42);
        for _ in 0..16 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
        // next_double stays in [0, 1).
        let mut rng = CornerPRNG::new(7);
        for _ in 0..100 {
            let d = rng.next_double();
            assert!((0.0..1.0).contains(&d));
        }
    }

    #[test]
    fn build_dock_hop_sequence_vectors() {
        // Vectors generated from a line-by-line simulation of the Swift original.
        let mut rng = CornerPRNG::new(12345);
        assert_eq!(
            CornerPlayGeometry::build_dock_hop_sequence(10, 4, 5, &mut rng),
            vec![4, 5, 7, 4, 2, 3]
        );
        let mut rng = CornerPRNG::new(999);
        assert_eq!(
            CornerPlayGeometry::build_dock_hop_sequence(10, 4, 5, &mut rng),
            vec![4, 5, 6, 4, 3, 5]
        );
        let mut rng = CornerPRNG::new(42);
        assert_eq!(
            CornerPlayGeometry::build_dock_hop_sequence(3, 0, 7, &mut rng),
            vec![0, 2, 0, 2, 1, 0, 2, 1]
        );
        let mut rng = CornerPRNG::new(7);
        assert_eq!(
            CornerPlayGeometry::build_dock_hop_sequence(2, 5, 3, &mut rng),
            vec![1, 0, 1, 0]
        );
        let mut rng = CornerPRNG::new(0);
        assert_eq!(
            CornerPlayGeometry::build_dock_hop_sequence(5, 2, 4, &mut rng),
            vec![2, 3, 1, 3, 1]
        );
        let mut rng = CornerPRNG::new(202405);
        assert_eq!(
            CornerPlayGeometry::build_dock_hop_sequence(8, 7, 6, &mut rng),
            vec![7, 6, 5, 7, 6, 5, 7]
        );
    }

    #[test]
    fn build_dock_hop_sequence_edge_cases() {
        let mut rng = CornerPRNG::new(3);
        // No icons -> empty.
        assert_eq!(
            CornerPlayGeometry::build_dock_hop_sequence(0, 0, 5, &mut rng),
            Vec::<i32>::new()
        );
        // Single icon -> just the clamped start.
        assert_eq!(
            CornerPlayGeometry::build_dock_hop_sequence(1, 0, 5, &mut rng),
            vec![0]
        );
        // Start index clamps into range; hop count clamps to 2...7.
        let mut rng = CornerPRNG::new(11);
        let seq = CornerPlayGeometry::build_dock_hop_sequence(6, 99, 100, &mut rng);
        assert_eq!(seq[0], 5);
        assert_eq!(seq.len(), 1 + 7);
        let mut rng = CornerPRNG::new(11);
        let seq2 = CornerPlayGeometry::build_dock_hop_sequence(6, -3, 0, &mut rng);
        assert_eq!(seq2[0], 0);
        assert_eq!(seq2.len(), 1 + 2);
        // All indices stay in range across many seeds.
        for seed in 0..50u64 {
            let mut rng = CornerPRNG::new(seed);
            let seq = CornerPlayGeometry::build_dock_hop_sequence(9, 4, 6, &mut rng);
            for &idx in &seq {
                assert!((0..9).contains(&idx));
            }
        }
    }

    fn make_env(with_dock: bool) -> CornerEnvironment {
        let icons: Vec<DockIconTarget> = if with_dock {
            (0..3)
                .map(|i| {
                    DockIconTarget::new(
                        format!("ax-{}", i),
                        format!("App {}", i + 1),
                        Rect::new(100.0 + (i as f64) * 70.0, 0.0, 60.0, 60.0),
                    )
                })
                .collect()
        } else {
            Vec::new()
        };
        CornerEnvironment::new(
            Rect::new(0.0, 80.0, 1920.0, 1000.0),
            Some(SCREEN),
            DockOrientation::Bottom,
            if with_dock {
                Some(Rect::new(0.0, 0.0, 1920.0, 80.0))
            } else {
                None
            },
            icons,
        )
    }

    #[test]
    fn scheduler_rests_when_dock_not_eligible() {
        let mut sched = CornerActivityScheduler::new();
        // No Dock at all.
        assert_eq!(
            sched.next_activity(&make_env(false), Point::new(960.0, 500.0), true),
            CornerActivityKind::Resting
        );
        // Pointer over the Dock -> cat yields.
        assert_eq!(
            sched.next_activity(&make_env(true), Point::new(960.0, 40.0), true),
            CornerActivityKind::Resting
        );
    }

    #[test]
    fn scheduler_alternates_hopping_and_rest() {
        let mut sched = CornerActivityScheduler::new();
        let env = make_env(true);
        let pointer = Point::new(960.0, 500.0);

        assert_eq!(
            sched.next_activity(&env, pointer, true),
            CornerActivityKind::DockHopping
        );
        sched.record_played(CornerActivityKind::DockHopping);
        assert_eq!(
            sched.next_activity(&env, pointer, true),
            CornerActivityKind::DockHopping
        );
        sched.record_played(CornerActivityKind::DockHopping);
        // After 2 hopping sessions with idle sleep enabled -> cozy rest, counter resets.
        assert_eq!(
            sched.next_activity(&env, pointer, true),
            CornerActivityKind::Resting
        );
        assert_eq!(
            sched.next_activity(&env, pointer, true),
            CornerActivityKind::DockHopping
        );

        // recording `.resting` resets the counter.
        let mut sched2 = CornerActivityScheduler::new();
        sched2.record_played(CornerActivityKind::DockHopping);
        sched2.record_played(CornerActivityKind::DockHopping);
        sched2.record_played(CornerActivityKind::Resting);
        assert_eq!(
            sched2.next_activity(&env, pointer, true),
            CornerActivityKind::DockHopping
        );

        // idle sleep disabled -> never forces a rest.
        let mut sched3 = CornerActivityScheduler::new();
        for _ in 0..5 {
            sched3.record_played(CornerActivityKind::DockHopping);
        }
        assert_eq!(
            sched3.next_activity(&env, pointer, false),
            CornerActivityKind::DockHopping
        );

        // reset() clears the counter.
        let mut sched4 = CornerActivityScheduler::new();
        sched4.record_played(CornerActivityKind::DockHopping);
        sched4.record_played(CornerActivityKind::DockHopping);
        sched4.reset();
        assert_eq!(
            sched4.next_activity(&env, pointer, true),
            CornerActivityKind::DockHopping
        );
    }
}
