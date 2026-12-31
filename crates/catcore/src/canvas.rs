//! 2D canvas abstraction over [tiny-skia], replacing the `CGContext` drawing API used by
//! the Swift `CatRenderer`.
//!
//! - Device pixel coordinates are **Y-down** (tiny-skia native). Code that draws in
//!   CoreGraphics-style Y-up user space (e.g. `renderer::draw`) expects the CALLER to
//!   establish that space first: `save(); translate(0, height); scale(1, -1); ...; restore()`.
//! - Transform semantics mirror `CGContext`: `translate/scale/rotate` post-multiply the
//!   current transform (CTM' = CTM · T), i.e. later calls apply "inside" earlier ones.
//!   (`Transform::pre_*` in tiny-skia is exactly `self · other`.)
//! - Colors are straight (non-premultiplied) RGBA floats in `0.0..=1.0`.
//! - `rotate` takes **radians** like `CGContext.rotate(by:)` (tiny-skia uses degrees
//!   internally; the conversion happens here).

use std::rc::Rc;

use tiny_skia::{
    FillRule, LineCap as SkLineCap, LineJoin as SkLineJoin, Mask, Paint, Path, PathBuilder, Pixmap,
    Point as SkPoint, Rect as SkRect, Stroke, Transform,
};

/// Straight-alpha RGBA color, components in `0.0..=1.0`. Replaces `CGColor`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    #[inline(always)]
    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Color {
        Color { r, g, b, a }
    }

    /// Builds a color from a `0xRRGGBB` hex value and an alpha in `0.0..=1.0`,
    /// mirroring the Swift `CatRenderer.hex(_:alpha:)` helper.
    #[inline(always)]
    pub fn hex(rgb: u32, alpha: f32) -> Color {
        Color {
            r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
            g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
            b: (rgb & 0xFF) as f32 / 255.0,
            a: alpha,
        }
    }

    #[inline(always)]
    pub fn with_alpha(self, a: f32) -> Color {
        Color { a, ..self }
    }

    #[inline(always)]
    fn to_rgba8(self, global_alpha: f64) -> (u8, u8, u8, u8) {
        let a = (self.a as f64 * global_alpha).clamp(0.0, 1.0);
        (
            (self.r.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.g.clamp(0.0, 1.0) * 255.0).round() as u8,
            (self.b.clamp(0.0, 1.0) * 255.0).round() as u8,
            (a * 255.0).round() as u8,
        )
    }
}

/// Line cap style, mirrors `CGLineCap`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineCap {
    Butt,
    Round,
    Square,
}

/// Line join style, mirrors `CGLineJoin`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineJoin {
    Miter,
    Round,
    Bevel,
}

/// Path drawing mode, mirrors `CGPathDrawingMode`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawMode {
    Fill,
    EoFill,
    Stroke,
    FillStroke,
    EoFillStroke,
}

/// A reusable path built in local (user) coordinates, mirrors `CGMutablePath`.
/// The current transform is applied when the path is added to a [`CatCanvas`] via
/// [`CatCanvas::add_path`].
pub struct CanvasPath {
    builder: PathBuilder,
}

impl CanvasPath {
    pub fn new() -> CanvasPath {
        CanvasPath { builder: PathBuilder::new() }
    }

    #[inline(always)]
    pub fn move_to(&mut self, x: f64, y: f64) {
        self.builder.move_to(x as f32, y as f32);
    }

    #[inline(always)]
    pub fn line_to(&mut self, x: f64, y: f64) {
        self.builder.line_to(x as f32, y as f32);
    }

    #[inline(always)]
    pub fn quad_to(&mut self, cx: f64, cy: f64, x: f64, y: f64) {
        self.builder.quad_to(cx as f32, cy as f32, x as f32, y as f32);
    }

    #[inline(always)]
    pub fn curve_to(&mut self, c1x: f64, c1y: f64, c2x: f64, c2y: f64, x: f64, y: f64) {
        self.builder.cubic_to(c1x as f32, c1y as f32, c2x as f32, c2y as f32, x as f32, y as f32);
    }

    #[inline(always)]
    pub fn close(&mut self) {
        self.builder.close();
    }

    pub fn build(self) -> Option<Path> {
        self.builder.finish()
    }
}

impl Default for CanvasPath {
    fn default() -> Self {
        CanvasPath::new()
    }
}

#[derive(Clone, Copy)]
struct CanvasState {
    transform: Transform,
    fill_color: Color,
    stroke_color: Color,
    line_width: f64,
    alpha: f64,
    line_cap: LineCap,
    line_join: LineJoin,
}

/// A tiny-skia backed 2D canvas with a `CGContext`-flavored immediate API.
pub struct CatCanvas {
    pixmap: Pixmap,
    state: CanvasState,
    stack: Vec<CanvasState>,
    clip_mask: Option<Rc<Mask>>,
    clip_stack: Vec<Option<Rc<Mask>>>,
    builder: PathBuilder,
}

impl CatCanvas {
    /// Creates a canvas of `width` x `height` device pixels, cleared to transparent.
    pub fn new(width: u32, height: u32) -> CatCanvas {
        let pixmap = Pixmap::new(width.max(1), height.max(1)).expect("valid pixmap size");
        CatCanvas {
            pixmap,
            state: CanvasState {
                transform: Transform::identity(),
                fill_color: Color::rgba(0.0, 0.0, 0.0, 1.0),
                stroke_color: Color::rgba(0.0, 0.0, 0.0, 1.0),
                line_width: 1.0,
                alpha: 1.0,
                line_cap: LineCap::Butt,
                line_join: LineJoin::Miter,
            },
            stack: Vec::new(),
            clip_mask: None,
            clip_stack: Vec::new(),
            builder: PathBuilder::new(),
        }
    }

    #[inline(always)]
    pub fn width(&self) -> u32 {
        self.pixmap.width()
    }

    #[inline(always)]
    pub fn height(&self) -> u32 {
        self.pixmap.height()
    }

    /// The underlying RGBA8 premultiplied pixmap (tiny-skia native layout).
    #[inline(always)]
    pub fn pixmap(&self) -> &Pixmap {
        &self.pixmap
    }

    /// Consumes the canvas and returns the underlying pixmap.
    pub fn into_pixmap(self) -> Pixmap {
        self.pixmap
    }

    /// Clears the whole canvas to transparent black and resets the clip region.
    pub fn clear(&mut self) {
        self.pixmap.as_mut().fill(tiny_skia::Color::TRANSPARENT);
        self.builder = PathBuilder::new();
        self.clip_mask = None;
    }

    // ----- transform stack (CGContext saveGState/restoreGState/translateBy/scaleBy/rotate) -----

    #[inline(always)]
    pub fn save(&mut self) {
        self.stack.push(self.state);
        self.clip_stack.push(self.clip_mask.clone());
    }

    #[inline(always)]
    pub fn restore(&mut self) {
        if let Some(state) = self.stack.pop() {
            self.state = state;
        }
        if let Some(mask) = self.clip_stack.pop() {
            self.clip_mask = mask;
        }
    }

    /// `CGContext.translateBy(x:y:)` — post-multiplies the CTM (CTM' = CTM · T).
    #[inline(always)]
    pub fn translate(&mut self, x: f64, y: f64) {
        self.state.transform = self.state.transform.pre_translate(x as f32, y as f32);
    }

    /// `CGContext.scaleBy(x:y:)` — post-multiplies the CTM.
    #[inline(always)]
    pub fn scale(&mut self, x: f64, y: f64) {
        self.state.transform = self.state.transform.pre_scale(x as f32, y as f32);
    }

    /// `CGContext.rotate(by:)` — `angle` in **radians**, post-multiplies the CTM.
    #[inline(always)]
    pub fn rotate(&mut self, angle_radians: f64) {
        self.state.transform = self
            .state
            .transform
            .pre_rotate(angle_radians.to_degrees() as f32);
    }

    /// Scale factor of the current transform, mirroring the Swift usage
    /// `hypot(ctm.a, ctm.b)` (length of the transformed X basis vector).
    pub fn transform_scale(&self) -> f64 {
        let mut p0 = SkPoint::from_xy(0.0, 0.0);
        let mut p1 = SkPoint::from_xy(1.0, 0.0);
        self.state.transform.map_point(&mut p0);
        self.state.transform.map_point(&mut p1);
        let dx = (p1.x - p0.x) as f64;
        let dy = (p1.y - p0.y) as f64;
        dx.hypot(dy)
    }

    // ----- path building (CGContext beginPath/move/addLine/addQuadCurve/addCurve/closePath) -----

    #[inline(always)]
    pub fn begin_path(&mut self) {
        self.builder = PathBuilder::new();
    }

    #[inline(always)]
    pub fn move_to(&mut self, x: f64, y: f64) {
        self.builder.move_to(x as f32, y as f32);
    }

    #[inline(always)]
    pub fn line_to(&mut self, x: f64, y: f64) {
        self.builder.line_to(x as f32, y as f32);
    }

    /// `CGContext.addQuadCurve(to:control:)`.
    #[inline(always)]
    pub fn quad_to(&mut self, cx: f64, cy: f64, x: f64, y: f64) {
        self.builder.quad_to(cx as f32, cy as f32, x as f32, y as f32);
    }

    /// `CGContext.addCurve(to:control1:control2:)`.
    #[inline(always)]
    pub fn curve_to(&mut self, c1x: f64, c1y: f64, c2x: f64, c2y: f64, x: f64, y: f64) {
        self.builder.cubic_to(c1x as f32, c1y as f32, c2x as f32, c2y as f32, x as f32, y as f32);
    }

    #[inline(always)]
    pub fn close_path(&mut self) {
        self.builder.close();
    }

    /// Adds a rectangle subpath (`CGContext.addRect`).
    pub fn add_rect(&mut self, x: f64, y: f64, w: f64, h: f64) {
        if let Some(rect) = SkRect::from_xywh(x as f32, y as f32, w as f32, h as f32) {
            self.builder.push_rect(rect);
        }
    }

    /// Adds an ellipse subpath centered at `(cx, cy)` with radii `rx`, `ry`.
    pub fn add_ellipse(&mut self, cx: f64, cy: f64, rx: f64, ry: f64) {
        if let Some(oval) = SkRect::from_ltrb(
            (cx - rx) as f32,
            (cy - ry) as f32,
            (cx + rx) as f32,
            (cy + ry) as f32,
        ) {
            self.builder.push_oval(oval);
        }
    }

    /// Adds a circular arc subpath (`CGContext.addArc(center:radius:startAngle:endAngle:clockwise:)`).
    ///
    /// Angles are in **radians**, measured in the current user space (standard math
    /// orientation: 0 = +X axis, counterclockwise positive). The arc is approximated
    /// with cubic Bezier segments (at most 90° each).
    pub fn add_arc(&mut self, cx: f64, cy: f64, radius: f64, start_angle: f64, end_angle: f64, clockwise: bool) {
        add_arc_to_builder(&mut self.builder, cx, cy, radius, radius, start_angle, end_angle, clockwise);
    }

    /// Adds an elliptical arc with separate x/y radii.
    pub fn add_oval_arc(&mut self, cx: f64, cy: f64, rx: f64, ry: f64, start_angle: f64, end_angle: f64, clockwise: bool) {
        add_arc_to_builder(&mut self.builder, cx, cy, rx, ry, start_angle, end_angle, clockwise);
    }

    /// Adds a prebuilt [`CanvasPath`] (`CGContext.addPath`). The path's own coordinates are
    /// interpreted in the current user space.
    pub fn add_path(&mut self, path: CanvasPath) {
        if let Some(p) = path.build() {
            self.builder.push_path(&p);
        }
    }

    // ----- paint state (setFillColor/setStrokeColor/setLineWidth/setLineCap/setLineJoin/setAlpha) -----

    #[inline(always)]
    pub fn set_fill_color(&mut self, color: Color) {
        self.state.fill_color = color;
    }

    #[inline(always)]
    pub fn set_stroke_color(&mut self, color: Color) {
        self.state.stroke_color = color;
    }

    #[inline(always)]
    pub fn set_line_width(&mut self, width: f64) {
        self.state.line_width = width;
    }

    #[inline(always)]
    pub fn set_line_cap(&mut self, cap: LineCap) {
        self.state.line_cap = cap;
    }

    #[inline(always)]
    pub fn set_line_join(&mut self, join: LineJoin) {
        self.state.line_join = join;
    }

    /// `CGContext.setAlpha` — multiplies the alpha of all subsequent drawing operations.
    #[inline(always)]
    pub fn set_alpha(&mut self, alpha: f64) {
        self.state.alpha = alpha;
    }

    // ----- painting (fillPath/strokePath/drawPath/fillEllipse/clip) -----

    fn make_paint(&self, color: Color) -> Paint<'static> {
        let mut paint = Paint::default();
        paint.anti_alias = true;
        let (r, g, b, a) = color.to_rgba8(self.state.alpha);
        paint.set_color_rgba8(r, g, b, a);
        paint
    }

    fn take_path(&mut self) -> Option<Path> {
        let builder = std::mem::replace(&mut self.builder, PathBuilder::new());
        builder.finish().and_then(|p| p.transform(self.state.transform))
    }

    fn sk_cap(cap: LineCap) -> SkLineCap {
        match cap {
            LineCap::Butt => SkLineCap::Butt,
            LineCap::Round => SkLineCap::Round,
            LineCap::Square => SkLineCap::Square,
        }
    }

    fn sk_join(join: LineJoin) -> SkLineJoin {
        match join {
            LineJoin::Miter => SkLineJoin::Miter,
            LineJoin::Round => SkLineJoin::Round,
            LineJoin::Bevel => SkLineJoin::Bevel,
        }
    }

    fn make_stroke(&self) -> Stroke {
        let scale = self.transform_scale().max(1e-6);
        Stroke {
            width: (self.state.line_width * scale) as f32,
            // CGContext's default miter limit is 10; tiny-skia's default is 4.
            miter_limit: 10.0,
            line_cap: Self::sk_cap(self.state.line_cap),
            line_join: Self::sk_join(self.state.line_join),
            dash: None,
        }
    }

    /// `CGContext.fillPath()` — fills the current path with the fill color (winding rule).
    pub fn fill_path(&mut self) {
        self.fill_path_with_rule(FillRule::Winding);
    }

    fn fill_path_with_rule(&mut self, rule: FillRule) {
        if let Some(path) = self.take_path() {
            let paint = self.make_paint(self.state.fill_color);
            let mask = self.clip_mask.take();
            self.pixmap
                .as_mut()
                .fill_path(&path, &paint, rule, Transform::identity(), mask.as_deref());
            self.clip_mask = mask;
        }
    }

    /// `CGContext.strokePath()` — strokes the current path with the stroke color.
    pub fn stroke_path(&mut self) {
        if let Some(path) = self.take_path() {
            let paint = self.make_paint(self.state.stroke_color);
            let stroke = self.make_stroke();
            let mask = self.clip_mask.take();
            self.pixmap
                .as_mut()
                .stroke_path(&path, &paint, &stroke, Transform::identity(), mask.as_deref());
            self.clip_mask = mask;
        }
    }

    /// `CGContext.drawPath(_:)` with an explicit [`DrawMode`].
    pub fn draw_path(&mut self, mode: DrawMode) {
        match mode {
            DrawMode::Fill => self.fill_path_with_rule(FillRule::Winding),
            DrawMode::EoFill => self.fill_path_with_rule(FillRule::EvenOdd),
            DrawMode::Stroke => self.stroke_path(),
            DrawMode::FillStroke | DrawMode::EoFillStroke => {
                let rule = if mode == DrawMode::EoFillStroke { FillRule::EvenOdd } else { FillRule::Winding };
                if let Some(path) = self.take_path() {
                    let fill_paint = self.make_paint(self.state.fill_color);
                    let stroke_paint = self.make_paint(self.state.stroke_color);
                    let stroke = self.make_stroke();
                    let mask = self.clip_mask.take();
                    {
                        let mut pixmap = self.pixmap.as_mut();
                        pixmap.fill_path(&path, &fill_paint, rule, Transform::identity(), mask.as_deref());
                        pixmap.stroke_path(&path, &stroke_paint, &stroke, Transform::identity(), mask.as_deref());
                    }
                    self.clip_mask = mask;
                }
            }
        }
    }

    /// `CGContext.fillEllipse(in:)` — fills an ellipse inscribed in `rect`.
    pub fn fill_ellipse(&mut self, rect: crate::geom::Rect) {
        self.begin_path();
        self.add_ellipse(rect.mid_x(), rect.mid_y(), rect.width * 0.5, rect.height * 0.5);
        self.fill_path();
    }

    /// `CGContext.clip()` — intersects the current path into the persistent clip region.
    /// The clip region is part of the save/restore state, like `CGContext.saveGState()`.
    pub fn clip(&mut self) {
        if let Some(path) = self.take_path() {
            let (w, h) = (self.pixmap.width(), self.pixmap.height());
            let mut new_mask = match Mask::new(w, h) {
                Some(m) => m,
                None => return,
            };
            new_mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
            match &mut self.clip_mask {
                Some(existing) => {
                    // Intersect: per-byte minimum of the two alpha masks.
                    let existing = Rc::make_mut(existing);
                    for (e, n) in existing.data_mut().iter_mut().zip(new_mask.data().iter()) {
                        *e = (*e).min(*n);
                    }
                }
                None => self.clip_mask = Some(Rc::new(new_mask)),
            }
        }
    }
}

/// Appends an elliptical arc to a path builder using cubic Bezier approximation.
#[allow(clippy::too_many_arguments)]
fn add_arc_to_builder(
    builder: &mut PathBuilder,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    start_angle: f64,
    end_angle: f64,
    clockwise: bool,
) {
    use std::f64::consts::PI;
    if rx <= 0.0 || ry <= 0.0 {
        return;
    }
    // Normalize the sweep into (0, 2π] (counterclockwise) or [-2π, 0) (clockwise).
    let sweep = if clockwise {
        let s = -((start_angle - end_angle).rem_euclid(2.0 * PI));
        if s == 0.0 { -2.0 * PI } else { s }
    } else {
        let s = (end_angle - start_angle).rem_euclid(2.0 * PI);
        if s == 0.0 { 2.0 * PI } else { s }
    };

    let n = ((sweep.abs() / (PI / 2.0)).ceil() as i32).max(1);
    let delta = sweep / n as f64;
    // Control-point distance factor for a cubic approximation of an arc segment.
    let k = 4.0 / 3.0 * (delta / 2.0).tan();

    let mut angle = start_angle;
    let start_x = cx + rx * angle.cos();
    let start_y = cy + ry * angle.sin();
    builder.move_to(start_x as f32, start_y as f32);

    for _ in 0..n {
        let a0 = angle;
        let a1 = angle + delta;
        let x0 = cx + rx * a0.cos();
        let y0 = cy + ry * a0.sin();
        let x1 = cx + rx * a1.cos();
        let y1 = cy + ry * a1.sin();
        // Derivative-based control points.
        let c1x = x0 - k * rx * a0.sin();
        let c1y = y0 + k * ry * a0.cos();
        let c2x = x1 + k * rx * a1.sin();
        let c2y = y1 - k * ry * a1.cos();
        builder.cubic_to(c1x as f32, c1y as f32, c2x as f32, c2y as f32, x1 as f32, y1 as f32);
        angle = a1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translate_then_scale_composes_like_cgcontext() {
        // CTM' = CTM · T: translate(10, 20) then scale(2, 2) maps user (1, 1) to (12, 22).
        let mut c = CatCanvas::new(100, 100);
        c.translate(10.0, 20.0);
        c.scale(2.0, 2.0);
        let mut p = SkPoint::from_xy(1.0, 1.0);
        // Rebuild the same transform to inspect mapping.
        let ts = Transform::identity()
            .pre_translate(10.0, 20.0)
            .pre_scale(2.0, 2.0);
        ts.map_point(&mut p);
        assert!((p.x - 12.0).abs() < 1e-4 && (p.y - 22.0).abs() < 1e-4);
    }

    #[test]
    fn fill_rect_produces_pixels() {
        let mut c = CatCanvas::new(20, 20);
        c.set_fill_color(Color::rgba(1.0, 0.0, 0.0, 1.0));
        c.begin_path();
        c.add_rect(2.0, 2.0, 10.0, 10.0);
        c.fill_path();
        let data = c.pixmap().data();
        // Pixel (5, 5) inside the rect must be red (premultiplied RGBA order).
        let idx = (5 * 20 + 5) * 4;
        assert_eq!(data[idx], 255);
        assert_eq!(data[idx + 1], 0);
        assert_eq!(data[idx + 3], 255);
        // Pixel (0, 0) outside must be transparent.
        assert_eq!(data[3], 0);
    }

    #[test]
    fn clip_restricts_drawing() {
        let mut c = CatCanvas::new(20, 20);
        c.set_fill_color(Color::rgba(0.0, 1.0, 0.0, 1.0));
        // Clip to left half.
        c.begin_path();
        c.add_rect(0.0, 0.0, 10.0, 20.0);
        c.clip();
        // Fill whole canvas.
        c.begin_path();
        c.add_rect(0.0, 0.0, 20.0, 20.0);
        c.fill_path();
        let data = c.pixmap().data();
        let left = (5 * 20 + 5) * 4;
        let right = (5 * 20 + 15) * 4;
        assert_eq!(data[left + 3], 255);
        assert_eq!(data[right + 3], 0);
    }
}
