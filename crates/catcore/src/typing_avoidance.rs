//! Port of `CatCursorCore/Core/TypingAvoidance.swift` — screen-space typing-avoidance geometry.
//!
//! Coordinate system: Cocoa logical coordinates (origin bottom-left of the primary display,
//! +Y up), exactly like the Swift original; see [`crate::geom`].
//!
//! Mapping notes:
//! - `CGFloat` → `f64` (matching [`crate::geom::Point`] / [`crate::geom::Rect`]).
//! - `CGRect.intersection` returning `CGRect.null` → [`Rect::intersection`] returning
//!   `Option<Rect>` (`None` corresponds to `.isNull`).
//! - Swift `enum TypingAvoidanceGeometry` (static-only namespace) → unit struct with
//!   associated functions; the nested type `TypingAvoidanceGeometry.CatFootprint` becomes the
//!   top-level [`CatFootprint`] (Rust has no nested types).

use crate::geom::{Point, Rect};
use crate::state_machine::CatStateMachine;

// Mirrors `CatStateMachine.canonicalRestYaw` (`-.pi / 4.0`, CatStateMachine.swift:186).
// (Originally a local TODO const; now wired to the state machine's associated const.)
const CANONICAL_REST_YAW: f64 = CatStateMachine::CANONICAL_REST_YAW;

/// Screen-space typing avoidance region in Cocoa coordinates (origin bottom-left, +Y up).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypingAvoidanceZone {
    /// Exclusion rectangle covering either a compact input box or the active caret typing corridor.
    pub exclusion_rect: Rect,
    /// Visible frame of the display containing `exclusion_rect` (used to keep the cat on-screen).
    pub screen_visible_frame: Rect,
    /// Anchor point (caret or input center) that the perched cat can glance toward while waiting.
    pub focus_point: Point,
}

impl TypingAvoidanceZone {
    /// Swift default `focusPoint: CGPoint? = nil` → pass `None`; the focus then defaults to the
    /// mid-point of the standardized `exclusion_rect`.
    pub fn new(
        exclusion_rect: Rect,
        screen_visible_frame: Rect,
        focus_point: Option<Point>,
    ) -> TypingAvoidanceZone {
        let normalized = exclusion_rect.standardized();
        TypingAvoidanceZone {
            exclusion_rect: normalized,
            screen_visible_frame: screen_visible_frame.standardized(),
            focus_point: focus_point
                .unwrap_or_else(|| Point::new(normalized.mid_x(), normalized.mid_y())),
        }
    }
}

/// Visual footprint margins around `CatStateMachine.position` (in points) for a given render scale.
///
/// Swift: nested type `TypingAvoidanceGeometry.CatFootprint`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CatFootprint {
    pub half_width: f64,
    pub bottom_extent: f64,
    pub top_extent: f64,
}

/// Pure geometric helpers for macOS Accessibility-to-Cocoa conversion, input-box vs editor-corridor
/// exclusion resolution, and IME-aware, hysteresis-stabilized refuge placement.
///
/// Swift: `enum TypingAvoidanceGeometry` (static namespace) → unit struct + associated functions.
pub struct TypingAvoidanceGeometry;

impl TypingAvoidanceGeometry {
    /// Converts an Accessibility / Quartz rect (origin top-left of primary display, +Y down)
    /// into Cocoa screen coordinates (origin bottom-left of primary display, +Y up).
    /// Works across arbitrary multi-display layouts when passed `primary_screen_height` from `NSScreen.screens[0]`.
    pub fn ax_rect_to_cocoa(ax_rect: Rect, primary_screen_height: f64) -> Rect {
        let r = ax_rect.standardized();
        Rect::new(
            r.x,
            primary_screen_height - r.y - r.height,
            r.width,
            r.height,
        )
    }

    /// Returns the cat's visual footprint half-extents in screen points for `pixels_per_unit`.
    pub fn cat_footprint(pixels_per_unit: f64) -> CatFootprint {
        let ppu = 16.0_f64.max(pixels_per_unit);
        CatFootprint {
            half_width: ppu * 1.15 + 12.0,
            bottom_extent: ppu * 0.95 + 10.0,
            top_extent: ppu * 1.05 + 10.0,
        }
    }

    /// Expands `exclusion_rect` into the forbidden region for the cat's body-center coordinate so that
    /// any body center outside this rect keeps ears, paws, tail, sticker outline, and shadow clear of `exclusion_rect`.
    ///
    /// Swift argument label `for exclusionRect:` dropped (`for` is a Rust keyword).
    pub fn forbidden_body_center_rect(exclusion_rect: Rect, pixels_per_unit: f64) -> Rect {
        let r = exclusion_rect.standardized();
        let fp = Self::cat_footprint(pixels_per_unit);
        // Cocoa +Y is up:
        // - Cat BELOW box has its ears at `cat.y + topExtent`, so `cat.y <= r.minY - topExtent`.
        // - Cat ABOVE box has its paws/shadow at `cat.y - bottomExtent`, so `cat.y >= r.maxY + bottomExtent`.
        Rect::new(
            r.min_x() - fp.half_width,
            r.min_y() - fp.top_extent,
            r.width + fp.half_width * 2.0,
            r.height + fp.top_extent + fp.bottom_extent,
        )
    }

    /// Returns the safe screen bounds for the cat's body-center inside `visible_frame`.
    ///
    /// Swift argument label `in visibleFrame:` dropped (`in` is a Rust keyword).
    pub fn safe_screen_bounds(visible_frame: Rect, pixels_per_unit: f64) -> Rect {
        let frame = visible_frame.standardized();
        let ppu = 16.0_f64.max(pixels_per_unit);
        let margin_x = ppu * 1.15 + 16.0;
        let margin_bottom = ppu * 1.05 + 12.0;
        let margin_top = ppu * 1.05 + 12.0;

        let (min_x, max_x) = if frame.width <= margin_x * 2.0 {
            (frame.mid_x(), frame.mid_x())
        } else {
            (frame.min_x() + margin_x, frame.max_x() - margin_x)
        };

        let (min_y, max_y) = if frame.height <= margin_bottom + margin_top {
            (frame.mid_y(), frame.mid_y())
        } else {
            (frame.min_y() + margin_bottom, frame.max_y() - margin_top)
        };

        Rect::new(
            min_x,
            min_y,
            0.0_f64.max(max_x - min_x),
            0.0_f64.max(max_y - min_y),
        )
    }

    /// Resolves the screen-space typing exclusion zone from raw Accessibility element bounds,
    /// caret bounds, and/or fallback pointer coordinates (all in Cocoa coordinates).
    ///
    /// - Compact input boxes (search bars, URL bars, chat inputs, Spotlight) avoid the entire box.
    /// - Large multi-line editors (VS Code, Xcode, Notes, Terminal) avoid an IME-aware corridor around the caret.
    /// - Non-AX fallback builds a conservative local box around the stationary pointer during continuous typing.
    pub fn resolve_zone(
        raw_element: Option<Rect>,
        raw_caret: Option<Rect>,
        fallback_pointer: Option<Point>,
        raw_screen: Rect,
    ) -> Option<TypingAvoidanceZone> {
        let screen = raw_screen.standardized();
        if !is_finite_rect(screen) || screen.width < 40.0 || screen.height < 40.0 {
            return None;
        }
        let screen_area = screen.width * screen.height;

        let valid_element: Option<Rect> = (|| {
            let r = raw_element?.standardized();
            if !is_finite_rect(r) || r.width < 12.0 || r.height < 10.0 {
                return None;
            }
            let clipped = r.intersection(screen)?;
            if clipped.width < 12.0 || clipped.height < 10.0 {
                return None;
            }
            Some(clipped)
        })();

        let valid_caret: Option<Rect> = (|| {
            let r = raw_caret?.standardized();
            if !is_finite_rect(r)
                || r.height < 4.0
                || r.height > 320.0
                || r.width < 0.0
                || r.width > 1600.0
            {
                return None;
            }
            let normalized = Rect::new(r.x, r.y, 2.0_f64.max(r.width), r.height);
            if !screen.inset(-80.0, -80.0).intersects(normalized) {
                return None;
            }
            Some(normalized)
        })();

        // 1. Compact input box -> avoid the entire input box (plus caret if nearby)
        if let Some(element) = valid_element {
            let area = element.width * element.height;
            let is_compact =
                element.width <= 960.0 && element.height <= 260.0 && area <= screen_area * 0.42;
            if is_compact {
                let mut rect = element;
                if let Some(caret) = valid_caret {
                    if element.inset(-24.0, -24.0).intersects(caret) {
                        rect = rect.union(caret);
                    }
                }
                let final_rect = match rect.intersection(screen) {
                    Some(clipped) => clipped,
                    None => rect,
                };
                let focus = valid_caret
                    .map(|c| Point::new(c.mid_x(), c.mid_y()))
                    .unwrap_or_else(|| Point::new(final_rect.mid_x(), final_rect.mid_y()));
                return Some(TypingAvoidanceZone::new(final_rect, screen, Some(focus)));
            }

            // 2. Large editor / multi-line text area -> prefer IME-aware typing corridor around caret
            if let Some(caret) = valid_caret {
                let corridor = Self::make_caret_corridor(caret, Some(element), screen);
                return Some(TypingAvoidanceZone::new(
                    corridor,
                    screen,
                    Some(Point::new(caret.mid_x(), caret.mid_y())),
                ));
            }

            // 2b. Large text area without caret: if it still leaves ample room outside, avoid the element;
            //     if it fills nearly the entire screen, avoid around the pointer where the user is working.
            let fills_screen = area >= screen_area * 0.65
                || (element.width >= screen.width * 0.85
                    && element.height >= screen.height * 0.80);
            if !fills_screen {
                let focus = match fallback_pointer {
                    Some(ptr) if element.contains_point(ptr) => ptr,
                    _ => Point::new(element.mid_x(), element.mid_y()),
                };
                return Some(TypingAvoidanceZone::new(element, screen, Some(focus)));
            } else if let Some(ptr) = fallback_pointer.filter(|p| is_finite_point(*p)) {
                let corridor = Self::make_pointer_fallback_corridor(ptr, screen, true);
                return Some(TypingAvoidanceZone::new(corridor, screen, Some(ptr)));
            } else {
                return Some(TypingAvoidanceZone::new(
                    element,
                    screen,
                    Some(Point::new(element.mid_x(), element.mid_y())),
                ));
            }
        }

        // 3. Valid caret without element bounds (e.g. WebKit marker range only)
        if let Some(caret) = valid_caret {
            let corridor = Self::make_caret_corridor(caret, None, screen);
            return Some(TypingAvoidanceZone::new(
                corridor,
                screen,
                Some(Point::new(caret.mid_x(), caret.mid_y())),
            ));
        }

        // 4. Conservative burst-typing pointer fallback when AX cannot read a custom app's input element
        if let Some(ptr) = fallback_pointer.filter(|p| is_finite_point(*p)) {
            let corridor = Self::make_pointer_fallback_corridor(ptr, screen, false);
            return Some(TypingAvoidanceZone::new(corridor, screen, Some(ptr)));
        }

        None
    }

    /// Computes a safe body-center refuge outside `forbidden_body_center_rect`, staying inside `screen_visible_frame`.
    /// Returns `None` when both `desired_center` and `current_position` are already clear of the exclusion zone.
    pub fn compute_safe_avoidance_anchor(
        desired_center: Point,
        current_position: Point,
        current_avoidance_anchor: Option<Point>,
        exclusion_rect: Rect,
        screen_visible_frame: Rect,
        pixels_per_unit: f64,
    ) -> Option<Point> {
        let forbidden = Self::forbidden_body_center_rect(exclusion_rect, pixels_per_unit);
        let desired_blocked = forbidden.contains_point(desired_center);
        let current_blocked = forbidden.contains_point(current_position);
        if !desired_blocked && !current_blocked {
            return None;
        }

        let safe_screen = Self::safe_screen_bounds(screen_visible_frame, pixels_per_unit);
        let safe_screen_check = safe_screen.inset(-0.5, -0.5);

        // Hysteresis: keep existing refuge locked while typing as long as it remains clear & on-screen.
        if let Some(existing) = current_avoidance_anchor {
            if safe_screen_check.contains_point(existing) && !forbidden.contains_point(existing) {
                return Some(existing);
            }
        }

        // (`ref` is a Rust keyword, so the Swift local `ref` is named `ref_point` here.)
        let ref_point = if current_blocked {
            current_position
        } else {
            desired_center
        };
        let clamped_x = clamp(ref_point.x, safe_screen.min_x(), safe_screen.max_x());
        let clamped_y = clamp(ref_point.y, safe_screen.min_y(), safe_screen.max_y());
        let edge_pad: f64 = 1.5;

        // Prefer Above > Right / Left > Below so the cat avoids Chinese IME candidate bars & URL dropdowns.
        let candidates: [(Point, f64); 12] = [
            // Direct side projections
            (Point::new(clamped_x, forbidden.max_y() + edge_pad), 0.0), // Above
            (Point::new(forbidden.max_x() + edge_pad, clamped_y), 18.0), // Right
            (Point::new(forbidden.min_x() - edge_pad, clamped_y), 18.0), // Left
            (Point::new(clamped_x, forbidden.min_y() - edge_pad), 96.0), // Below
            // Outer corners (helpful when direct projection falls outside one screen edge)
            (
                Point::new(forbidden.max_x() + edge_pad, forbidden.max_y() + edge_pad),
                14.0,
            ), // Top-Right
            (
                Point::new(forbidden.min_x() - edge_pad, forbidden.max_y() + edge_pad),
                14.0,
            ), // Top-Left
            (
                Point::new(forbidden.max_x() + edge_pad, forbidden.min_y() - edge_pad),
                104.0,
            ), // Bottom-Right
            (
                Point::new(forbidden.min_x() - edge_pad, forbidden.min_y() - edge_pad),
                104.0,
            ), // Bottom-Left
            // Screen-edge corners as broader valid refuges
            (Point::new(safe_screen.max_x(), safe_screen.max_y()), 40.0),
            (Point::new(safe_screen.min_x(), safe_screen.max_y()), 44.0),
            (Point::new(safe_screen.max_x(), safe_screen.min_y()), 64.0),
            (Point::new(safe_screen.min_x(), safe_screen.min_y()), 72.0),
        ];

        let mut best_point: Option<Point> = None;
        let mut best_score = f64::MAX; // Double.greatestFiniteMagnitude
        for (pt, penalty) in candidates {
            if !safe_screen_check.contains_point(pt) || forbidden.contains_point(pt) {
                continue;
            }
            let dist = (pt.x - ref_point.x).hypot(pt.y - ref_point.y);
            let score = dist + penalty;
            if score < best_score {
                best_score = score;
                best_point = Some(pt);
            }
        }

        if let Some(best_point) = best_point {
            // Swift `.rounded()` (toNearestOrAwayFromZero) == Rust `f64::round`.
            let rounded = Point::new(best_point.x.round(), best_point.y.round());
            if safe_screen_check.contains_point(rounded) && !forbidden.contains_point(rounded) {
                return Some(rounded);
            }
            return Some(best_point);
        }

        // Final fallback if the exclusion rect covers virtually the entire screen:
        // retreat to the safe screen corner farthest from the exclusion center.
        // Swift `corners.max { a, b in ... }` keeps the FIRST maximal element on ties; this
        // manual loop reproduces that (Rust's `Iterator::max_by` would keep the last).
        let excl_center = Point::new(exclusion_rect.mid_x(), exclusion_rect.mid_y());
        let corners = [
            Point::new(safe_screen.max_x(), safe_screen.max_y()),
            Point::new(safe_screen.max_x(), safe_screen.min_y()),
            Point::new(safe_screen.min_x(), safe_screen.max_y()),
            Point::new(safe_screen.min_x(), safe_screen.min_y()),
        ];
        let mut farthest: Option<Point> = None;
        for c in corners {
            let replace = match farthest {
                None => true,
                Some(f) => {
                    (c.x - excl_center.x).hypot(c.y - excl_center.y)
                        > (f.x - excl_center.x).hypot(f.y - excl_center.y)
                }
            };
            if replace {
                farthest = Some(c);
            }
        }
        let farthest = farthest.unwrap_or(Point::new(safe_screen.max_x(), safe_screen.min_y()));

        Some(Point::new(farthest.x.round(), farthest.y.round()))
    }

    /// Computes a gentle watching yaw facing from the cat's refuge toward the active typing focus point.
    ///
    /// Swift labels `from catPos:` / `toward focusPoint:` dropped (not valid Rust syntax).
    pub fn watching_yaw(cat_pos: Point, focus_point: Point) -> f64 {
        let dx = focus_point.x - cat_pos.x;
        let dy = focus_point.y - cat_pos.y;
        // Swift `guard hypot(dx, dy) >= 8.0 else { ... }` — written as a negated `>=` so NaN
        // fails the check exactly like the Swift guard (a plain `< 8.0` would not).
        if !(dx.hypot(dy) >= 8.0) {
            return CANONICAL_REST_YAW;
        }
        let raw = dx.atan2(-dy);
        // Avoid turning pure back-of-head toward the viewer when perched directly below a top URL bar
        if raw.abs() > 2.40 {
            return if raw >= 0.0 { 2.20 } else { -2.20 };
        }
        raw
    }

    // MARK: - Private Helpers

    fn make_caret_corridor(caret: Rect, element: Option<Rect>, screen: Rect) -> Rect {
        // Horizontal: protect typed text to left (-140pt) and upcoming text/autocomplete to right (+220pt).
        // Vertical (Cocoa +Y up): protect IME candidate window below caret (-68pt) and line above (+36pt).
        let mut min_x = caret.min_x() - 140.0;
        let mut max_x = caret.max_x() + 220.0;
        let min_y = caret.min_y() - 68.0;
        let max_y = caret.max_y() + 36.0;

        if let Some(element) = element {
            let elem_pad = element.inset(-16.0, 0.0);
            min_x = min_x.max(elem_pad.min_x());
            max_x = max_x.min(elem_pad.max_x());
            if max_x - min_x < 80.0 {
                min_x = caret.min_x() - 40.0;
                max_x = caret.max_x() + 40.0;
            }
        }

        let raw = Rect::new(
            min_x,
            min_y,
            40.0_f64.max(max_x - min_x),
            40.0_f64.max(max_y - min_y),
        );
        match raw.intersection(screen) {
            Some(clipped) => clipped,
            None => raw,
        }
    }

    fn make_pointer_fallback_corridor(ptr: Point, screen: Rect, wide: bool) -> Rect {
        let left: f64 = if wide { 160.0 } else { 140.0 };
        let right: f64 = if wide { 200.0 } else { 180.0 };
        let below: f64 = if wide { 76.0 } else { 72.0 };
        let above: f64 = if wide { 72.0 } else { 64.0 };
        let raw = Rect::new(ptr.x - left, ptr.y - below, left + right, below + above);
        match raw.intersection(screen) {
            Some(clipped) => clipped,
            None => raw,
        }
    }
}

#[inline(always)]
fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    v.max(lo).min(hi)
}

#[inline(always)]
fn is_finite_point(p: Point) -> bool {
    p.x.is_finite() && p.y.is_finite()
}

#[inline(always)]
fn is_finite_rect(r: Rect) -> bool {
    // `geom::Rect` has no null/infinite sentinel like `CGRect`; the component-wise finite
    // check subsumes Swift's `!r.isNull && !r.isInfinite` (a null/infinite CGRect always has
    // a non-finite origin or size component).
    r.x.is_finite() && r.y.is_finite() && r.width.is_finite() && r.height.is_finite()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Rect = Rect::new(0.0, 0.0, 1920.0, 1080.0);

    #[allow(dead_code)] // kept for symmetry with assert_point_approx_yaw; used by older tests
    fn assert_point_approx(actual: Point, expected: Point) {
        let eps = 1e-9;
        assert!(
            (actual.x - expected.x).abs() < eps && (actual.y - expected.y).abs() < eps,
            "point mismatch: {:?} vs {:?}",
            actual,
            expected
        );
    }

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

    #[test]
    fn zone_init_standardizes_and_defaults_focus() {
        let z = TypingAvoidanceZone::new(
            Rect::new(100.0, 100.0, -40.0, -20.0),
            Rect::new(0.0, 0.0, -1920.0, -1080.0),
            None,
        );
        assert_eq!(z.exclusion_rect, Rect::new(60.0, 80.0, 40.0, 20.0));
        assert_eq!(
            z.screen_visible_frame,
            Rect::new(-1920.0, -1080.0, 1920.0, 1080.0)
        );
        assert_eq!(z.focus_point, Point::new(80.0, 90.0));

        let z2 = TypingAvoidanceZone::new(
            Rect::new(10.0, 10.0, 100.0, 50.0),
            SCREEN,
            Some(Point::new(1.0, 2.0)),
        );
        assert_eq!(z2.focus_point, Point::new(1.0, 2.0));
    }

    #[test]
    fn ax_rect_to_cocoa_flips_y() {
        let ax = Rect::new(100.0, 50.0, 200.0, 30.0);
        assert_eq!(
            TypingAvoidanceGeometry::ax_rect_to_cocoa(ax, 1080.0),
            Rect::new(100.0, 1000.0, 200.0, 30.0)
        );
        // Negative-size AX rects are standardized first:
        // (100, 50, -200, -30) -> (-100, 20, 200, 30) -> y = 1080 - 20 - 30 = 1030.
        let ax_neg = Rect::new(100.0, 50.0, -200.0, -30.0);
        assert_eq!(
            TypingAvoidanceGeometry::ax_rect_to_cocoa(ax_neg, 1080.0),
            Rect::new(-100.0, 1030.0, 200.0, 30.0)
        );
    }

    #[test]
    fn cat_footprint_values_and_min_ppu_clamp() {
        let fp = TypingAvoidanceGeometry::cat_footprint(100.0);
        assert_rect_approx(
            Rect::new(fp.half_width, fp.bottom_extent, fp.top_extent, 0.0),
            Rect::new(127.0, 105.0, 115.0, 0.0),
        );
        // ppu clamped to >= 16
        let fp_min = TypingAvoidanceGeometry::cat_footprint(8.0);
        let fp_16 = TypingAvoidanceGeometry::cat_footprint(16.0);
        assert_eq!(fp_min, fp_16);
    }

    #[test]
    fn forbidden_body_center_rect_expands_by_footprint() {
        let r = TypingAvoidanceGeometry::forbidden_body_center_rect(
            Rect::new(100.0, 100.0, 200.0, 50.0),
            100.0,
        );
        // Approx: `100.0 * 1.15 + 12.0` is not exactly 127.0 in f64 (same rounding Swift gets).
        assert_rect_approx(r, Rect::new(-27.0, -15.0, 454.0, 270.0));
    }

    #[test]
    fn safe_screen_bounds_normal_and_degenerate() {
        assert_eq!(
            TypingAvoidanceGeometry::safe_screen_bounds(SCREEN, 100.0),
            Rect::new(131.0, 117.0, 1658.0, 846.0)
        );
        // Too narrow -> collapse X to midX, width 0.
        assert_eq!(
            TypingAvoidanceGeometry::safe_screen_bounds(Rect::new(0.0, 0.0, 200.0, 1080.0), 100.0),
            Rect::new(100.0, 117.0, 0.0, 846.0)
        );
        // Too short -> collapse Y to midY, height 0.
        assert_eq!(
            TypingAvoidanceGeometry::safe_screen_bounds(Rect::new(0.0, 0.0, 1920.0, 200.0), 100.0),
            Rect::new(131.0, 100.0, 1658.0, 0.0)
        );
    }

    #[test]
    fn resolve_zone_compact_element_with_nearby_caret() {
        let zone = TypingAvoidanceGeometry::resolve_zone(
            Some(Rect::new(500.0, 500.0, 400.0, 60.0)),
            Some(Rect::new(600.0, 520.0, 2.0, 20.0)),
            None,
            SCREEN,
        )
        .expect("zone expected");
        assert_eq!(zone.exclusion_rect, Rect::new(500.0, 500.0, 400.0, 60.0));
        assert_eq!(zone.screen_visible_frame, SCREEN);
        assert_eq!(zone.focus_point, Point::new(601.0, 530.0));
    }

    #[test]
    fn resolve_zone_compact_element_with_far_caret_keeps_caret_focus() {
        // Caret is valid but not near enough to union; focus still follows the caret (Swift quirk).
        let zone = TypingAvoidanceGeometry::resolve_zone(
            Some(Rect::new(500.0, 500.0, 400.0, 60.0)),
            Some(Rect::new(1500.0, 900.0, 2.0, 20.0)),
            None,
            SCREEN,
        )
        .expect("zone expected");
        assert_eq!(zone.exclusion_rect, Rect::new(500.0, 500.0, 400.0, 60.0));
        assert_eq!(zone.focus_point, Point::new(1501.0, 910.0));
    }

    #[test]
    fn resolve_zone_large_editor_uses_caret_corridor() {
        let zone = TypingAvoidanceGeometry::resolve_zone(
            Some(Rect::new(100.0, 100.0, 1700.0, 900.0)),
            Some(Rect::new(300.0, 400.0, 2.0, 20.0)),
            None,
            SCREEN,
        )
        .expect("zone expected");
        assert_eq!(zone.exclusion_rect, Rect::new(160.0, 332.0, 362.0, 124.0));
        assert_eq!(zone.focus_point, Point::new(301.0, 410.0));
    }

    #[test]
    fn resolve_zone_narrow_element_constrains_corridor() {
        let zone = TypingAvoidanceGeometry::resolve_zone(
            Some(Rect::new(100.0, 100.0, 200.0, 800.0)),
            Some(Rect::new(150.0, 400.0, 2.0, 20.0)),
            None,
            SCREEN,
        )
        .expect("zone expected");
        assert_eq!(zone.exclusion_rect, Rect::new(84.0, 332.0, 232.0, 124.0));
        assert_eq!(zone.focus_point, Point::new(151.0, 410.0));
    }

    #[test]
    fn resolve_zone_caret_only() {
        let zone = TypingAvoidanceGeometry::resolve_zone(
            None,
            Some(Rect::new(300.0, 400.0, 2.0, 20.0)),
            None,
            SCREEN,
        )
        .expect("zone expected");
        assert_eq!(zone.exclusion_rect, Rect::new(160.0, 332.0, 362.0, 124.0));
        assert_eq!(zone.focus_point, Point::new(301.0, 410.0));
    }

    #[test]
    fn resolve_zone_fills_screen_uses_wide_pointer_corridor() {
        let zone = TypingAvoidanceGeometry::resolve_zone(
            Some(Rect::new(0.0, 0.0, 1920.0, 1080.0)),
            None,
            Some(Point::new(500.0, 500.0)),
            SCREEN,
        )
        .expect("zone expected");
        assert_eq!(zone.exclusion_rect, Rect::new(340.0, 424.0, 360.0, 148.0));
        assert_eq!(zone.focus_point, Point::new(500.0, 500.0));
    }

    #[test]
    fn resolve_zone_fills_screen_without_pointer_avoids_element() {
        let zone = TypingAvoidanceGeometry::resolve_zone(
            Some(Rect::new(0.0, 0.0, 1920.0, 1080.0)),
            None,
            None,
            SCREEN,
        )
        .expect("zone expected");
        assert_eq!(zone.exclusion_rect, Rect::new(0.0, 0.0, 1920.0, 1080.0));
        assert_eq!(zone.focus_point, Point::new(960.0, 540.0));
    }

    #[test]
    fn resolve_zone_large_not_filling_element() {
        // Pointer inside element -> focus follows pointer.
        let zone = TypingAvoidanceGeometry::resolve_zone(
            Some(Rect::new(100.0, 100.0, 1000.0, 700.0)),
            None,
            Some(Point::new(500.0, 500.0)),
            SCREEN,
        )
        .expect("zone expected");
        assert_eq!(zone.exclusion_rect, Rect::new(100.0, 100.0, 1000.0, 700.0));
        assert_eq!(zone.focus_point, Point::new(500.0, 500.0));

        // Pointer outside element -> focus is element mid.
        let zone2 = TypingAvoidanceGeometry::resolve_zone(
            Some(Rect::new(100.0, 100.0, 1000.0, 700.0)),
            None,
            Some(Point::new(5000.0, 5000.0)),
            SCREEN,
        )
        .expect("zone expected");
        assert_eq!(zone2.exclusion_rect, Rect::new(100.0, 100.0, 1000.0, 700.0));
        assert_eq!(zone2.focus_point, Point::new(600.0, 450.0));
    }

    #[test]
    fn resolve_zone_pointer_only_fallback() {
        let zone = TypingAvoidanceGeometry::resolve_zone(
            None,
            None,
            Some(Point::new(300.0, 300.0)),
            SCREEN,
        )
        .expect("zone expected");
        assert_eq!(zone.exclusion_rect, Rect::new(160.0, 228.0, 320.0, 136.0));
        assert_eq!(zone.focus_point, Point::new(300.0, 300.0));
    }

    #[test]
    fn resolve_zone_rejects_invalid_inputs() {
        // Screen too small.
        assert_eq!(
            TypingAvoidanceGeometry::resolve_zone(None, None, None, Rect::new(0.0, 0.0, 30.0, 30.0)),
            None
        );
        // Element too small, nothing else.
        assert_eq!(
            TypingAvoidanceGeometry::resolve_zone(
                Some(Rect::new(0.0, 0.0, 5.0, 5.0)),
                None,
                None,
                SCREEN
            ),
            None
        );
        // Caret too far from the screen.
        assert_eq!(
            TypingAvoidanceGeometry::resolve_zone(
                None,
                Some(Rect::new(5000.0, 5000.0, 2.0, 20.0)),
                None,
                SCREEN
            ),
            None
        );
        // Nothing at all.
        assert_eq!(TypingAvoidanceGeometry::resolve_zone(None, None, None, SCREEN), None);
    }

    #[test]
    fn compute_safe_avoidance_anchor_top_bar() {
        let anchor = TypingAvoidanceGeometry::compute_safe_avoidance_anchor(
            Point::new(960.0, 1000.0),
            Point::new(960.0, 500.0),
            None,
            Rect::new(760.0, 900.0, 400.0, 100.0),
            SCREEN,
            100.0,
        );
        assert_eq!(anchor, Some(Point::new(960.0, 784.0)));
    }

    #[test]
    fn compute_safe_avoidance_anchor_hysteresis_keeps_existing() {
        let anchor = TypingAvoidanceGeometry::compute_safe_avoidance_anchor(
            Point::new(960.0, 1000.0),
            Point::new(960.0, 500.0),
            Some(Point::new(200.0, 200.0)),
            Rect::new(760.0, 900.0, 400.0, 100.0),
            SCREEN,
            100.0,
        );
        assert_eq!(anchor, Some(Point::new(200.0, 200.0)));
    }

    #[test]
    fn compute_safe_avoidance_anchor_ignores_blocked_existing() {
        let anchor = TypingAvoidanceGeometry::compute_safe_avoidance_anchor(
            Point::new(960.0, 1000.0),
            Point::new(960.0, 500.0),
            Some(Point::new(960.0, 1000.0)),
            Rect::new(760.0, 900.0, 400.0, 100.0),
            SCREEN,
            100.0,
        );
        assert_eq!(anchor, Some(Point::new(960.0, 784.0)));
    }

    #[test]
    fn compute_safe_avoidance_anchor_none_when_clear() {
        let anchor = TypingAvoidanceGeometry::compute_safe_avoidance_anchor(
            Point::new(100.0, 100.0),
            Point::new(200.0, 200.0),
            None,
            Rect::new(760.0, 900.0, 400.0, 100.0),
            SCREEN,
            100.0,
        );
        assert_eq!(anchor, None);
    }

    #[test]
    fn compute_safe_avoidance_anchor_full_screen_fallback() {
        // Exclusion covers everything; all candidates invalid -> farthest safe corner.
        // All four corners tie on distance; Swift's `max(by:)` keeps the FIRST, i.e. maxX/maxY.
        let anchor = TypingAvoidanceGeometry::compute_safe_avoidance_anchor(
            Point::new(960.0, 540.0),
            Point::new(960.0, 540.0),
            None,
            Rect::new(0.0, 0.0, 1920.0, 1080.0),
            SCREEN,
            100.0,
        );
        assert_eq!(anchor, Some(Point::new(1789.0, 963.0)));
    }

    #[test]
    fn compute_safe_avoidance_anchor_mid_screen_prefers_above() {
        let anchor = TypingAvoidanceGeometry::compute_safe_avoidance_anchor(
            Point::new(960.0, 500.0),
            Point::new(960.0, 520.0),
            None,
            Rect::new(760.0, 400.0, 400.0, 200.0),
            SCREEN,
            100.0,
        );
        assert_eq!(anchor, Some(Point::new(960.0, 707.0)));
    }

    #[test]
    fn watching_yaw_vectors() {
        // Too close -> canonical rest yaw (-pi/4).
        assert_eq!(
            TypingAvoidanceGeometry::watching_yaw(Point::new(0.0, 0.0), Point::new(3.0, 3.0)),
            -std::f64::consts::FRAC_PI_4
        );
        // Directly above -> clamped to +2.20 (avoid pure back-of-head).
        assert_eq!(
            TypingAvoidanceGeometry::watching_yaw(Point::new(0.0, 0.0), Point::new(0.0, 100.0)),
            2.20
        );
        // To the right -> atan2(dx, -dy) = pi/2.
        assert_point_approx_yaw(
            TypingAvoidanceGeometry::watching_yaw(Point::new(0.0, 0.0), Point::new(100.0, 0.0)),
            std::f64::consts::FRAC_PI_2,
        );
        // Directly below -> 0.
        assert_eq!(
            TypingAvoidanceGeometry::watching_yaw(Point::new(0.0, 0.0), Point::new(0.0, -100.0)),
            0.0
        );
        // Diagonal.
        assert_point_approx_yaw(
            TypingAvoidanceGeometry::watching_yaw(Point::new(100.0, 100.0), Point::new(200.0, 50.0)),
            1.1071487177940904,
        );
    }

    fn assert_point_approx_yaw(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-12,
            "yaw mismatch: {} vs {}",
            actual,
            expected
        );
    }
}
