//! Screen-space geometry types replacing `CGPoint` / `CGSize` / `CGRect`.
//!
//! **Coordinate system: Cocoa-style logical coordinates — origin bottom-left of the
//! primary display, Y axis pointing UP.** This matches the Swift original exactly.
//! Conversion to/from physical OS coordinates (Y-down) happens only in the platform
//! layer of the `catcursor` binary crate.

/// A point in logical screen space (Y-up).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub const ZERO: Point = Point { x: 0.0, y: 0.0 };

    #[inline(always)]
    pub const fn new(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    #[inline(always)]
    pub fn distance_to(self, other: Point) -> f64 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        (dx * dx + dy * dy).sqrt()
    }

    #[inline(always)]
    pub fn offset(self, dx: f64, dy: f64) -> Point {
        Point::new(self.x + dx, self.y + dy)
    }
}

impl std::ops::Add for Point {
    type Output = Point;
    #[inline(always)]
    fn add(self, rhs: Point) -> Point {
        Point::new(self.x + rhs.x, self.y + rhs.y)
    }
}

impl std::ops::Sub for Point {
    type Output = Point;
    #[inline(always)]
    fn sub(self, rhs: Point) -> Point {
        Point::new(self.x - rhs.x, self.y - rhs.y)
    }
}

/// A size in logical screen units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

impl Size {
    pub const ZERO: Size = Size { width: 0.0, height: 0.0 };

    #[inline(always)]
    pub const fn new(width: f64, height: f64) -> Size {
        Size { width, height }
    }
}

/// A rectangle in logical screen space (Y-up): `(x, y)` is the **bottom-left** corner,
/// matching `CGRect` semantics in the Swift original.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub const ZERO: Rect = Rect { x: 0.0, y: 0.0, width: 0.0, height: 0.0 };

    #[inline(always)]
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect { x, y, width, height }
    }

    /// Bottom-left corner (the `origin` of a `CGRect`).
    #[inline(always)]
    pub fn origin(self) -> Point {
        Point::new(self.x, self.y)
    }

    #[inline(always)]
    pub fn size(self) -> Size {
        Size::new(self.width, self.height)
    }

    #[inline(always)]
    pub fn min_x(self) -> f64 {
        self.x
    }

    #[inline(always)]
    pub fn max_x(self) -> f64 {
        self.x + self.width
    }

    #[inline(always)]
    pub fn min_y(self) -> f64 {
        self.y
    }

    #[inline(always)]
    pub fn max_y(self) -> f64 {
        self.y + self.height
    }

    #[inline(always)]
    pub fn mid_x(self) -> f64 {
        self.x + self.width * 0.5
    }

    #[inline(always)]
    pub fn mid_y(self) -> f64 {
        self.y + self.height * 0.5
    }

    #[inline(always)]
    pub fn center(self) -> Point {
        Point::new(self.mid_x(), self.mid_y())
    }

    #[inline(always)]
    pub fn is_empty(self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }

    /// Equivalent of `CGRect.standardized`: normalizes negative width/height so that
    /// `width >= 0` and `height >= 0`, adjusting the origin accordingly.
    #[inline(always)]
    pub fn standardized(self) -> Rect {
        let mut r = self;
        if r.width < 0.0 {
            r.x += r.width;
            r.width = -r.width;
        }
        if r.height < 0.0 {
            r.y += r.height;
            r.height = -r.height;
        }
        r
    }

    #[inline(always)]
    pub fn contains_point(self, p: Point) -> bool {
        let r = self.standardized();
        p.x >= r.min_x() && p.x <= r.max_x() && p.y >= r.min_y() && p.y <= r.max_y()
    }

    #[inline(always)]
    pub fn intersects(self, other: Rect) -> bool {
        let a = self.standardized();
        let b = other.standardized();
        a.min_x() < b.max_x() && a.max_x() > b.min_x() && a.min_y() < b.max_y() && a.max_y() > b.min_y()
    }

    /// Equivalent of `CGRect.intersection`: returns `None` when the rectangles do not intersect.
    pub fn intersection(self, other: Rect) -> Option<Rect> {
        let a = self.standardized();
        let b = other.standardized();
        let x0 = a.min_x().max(b.min_x());
        let y0 = a.min_y().max(b.min_y());
        let x1 = a.max_x().min(b.max_x());
        let y1 = a.max_y().min(b.max_y());
        if x1 <= x0 || y1 <= y0 {
            None
        } else {
            Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
        }
    }

    /// Equivalent of `CGRect.union`.
    pub fn union(self, other: Rect) -> Rect {
        let a = self.standardized();
        let b = other.standardized();
        let x0 = a.min_x().min(b.min_x());
        let y0 = a.min_y().min(b.min_y());
        let x1 = a.max_x().max(b.max_x());
        let y1 = a.max_y().max(b.max_y());
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// Equivalent of `CGRect.insetBy(dx:dy:)`.
    #[inline(always)]
    pub fn inset(self, dx: f64, dy: f64) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.width - 2.0 * dx, self.height - 2.0 * dy)
    }

    /// Returns a copy offset by `(dx, dy)`.
    #[inline(always)]
    pub fn offset_by(self, dx: f64, dy: f64) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.width, self.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standardized_flips_negative_size() {
        let r = Rect::new(10.0, 10.0, -4.0, -6.0).standardized();
        assert_eq!(r, Rect::new(6.0, 4.0, 4.0, 6.0));
    }

    #[test]
    fn intersection_basic() {
        let a = Rect::new(0.0, 0.0, 10.0, 10.0);
        let b = Rect::new(5.0, 5.0, 10.0, 10.0);
        assert_eq!(a.intersection(b), Some(Rect::new(5.0, 5.0, 5.0, 5.0)));
        assert_eq!(a.intersection(Rect::new(20.0, 20.0, 1.0, 1.0)), None);
    }
}
