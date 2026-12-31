//! Wayland layer-shell overlay for KDE Plasma 6 / KWin (docs/research-linux-wayland.md §1, §8).
//!
//! One fullscreen `zwlr_layer_shell_v1` surface per output on `Layer::Overlay`, anchored to all
//! four edges, `KeyboardInteractivity::None`, exclusive zone 0, and an **empty input region**
//! (click-through — the surface never receives pointer or keyboard events). Rendering is
//! CPU-side into `wl_shm` `Argb8888` double buffers from a `SlotPool`.
//!
//! ## Coordinate contract (catcore logical ↔ KWin global logical ↔ buffer pixels)
//!
//! - **catcore logical** (what `App`/`FrameImage` use): Cocoa style, Y **up**, origin =
//!   bottom-left of the *primary display*. On Linux the "primary display" is simplified to the
//!   **bounding box of all outputs** (union of the output geometries) — documented simplification
//!   vs. macOS's main screen.
//! - **KWin global logical** (what the bridge pushes): Y **down**, origin = top-left of the
//!   outputs bounding box. All bridge values (`cursorPos`, output rects, work areas) live here.
//! - **Buffer pixels**: Y down, origin = top-left of the output's surface, device pixels.
//!
//! Conversions (also documented at the call sites):
//!
//! ```text
//! logical_from_kwin(kx, ky) = Point(kx - bbox.min_x, bbox.max_y - ky)
//! kwin_from_logical(p)      = (p.x + bbox.min_x, bbox.max_y - p.y)
//! buffer_pos                = (kwin_from_logical(center) - output.origin) * output.dpr
//!                             - half the sprite device size
//! ```
//!
//! `FrameImage.logical_center` is the sprite **center**; `FrameImage.width/height` are the
//! sprite's device pixels (rendered by `App` at `scale_factor()`).
//!
//! ## Scaling model
//!
//! Buffers are sized `output_logical * dpr` with the **exact** dpr (bridge `devicePixelRatio`,
//! fractional included) and positioned with the same dpr — the formula above. To make the
//! compositor display a `logical * dpr` buffer at `logical` size, each surface gets a
//! **`wp_viewport`** object whose destination is set to the logical (configure) size, while the
//! wl_surface buffer scale stays 1 (the fractional-scale-v1 recommended pattern; KWin supports
//! viewporter). When `wp_viewporter` is not advertised by the compositor, the overlay falls back
//! to integer `wl_surface.set_buffer_scale(round(dpr))` with buffers sized `logical * round(dpr)`
//! and all position math using the rounded scale (consistent, slightly supersampled on
//! fractional setups). **[UNVERIFIED]** KWin's layer-shell configure sizes are assumed to be
//! surface-local *logical* units per the layer-shell spec; this could not be runtime-tested.
//!
//! ## Compositing model (`end_frame`)
//!
//! The latest cat frame + dot frame are kept as state. Each `end_frame`, per configured output
//! surface:
//! 1. compute the sprites' buffer-pixel rects (clipped to the buffer),
//! 2. pick the next free double-buffer slot (a slot whose buffer the compositor has released;
//!    if both are still busy the frame is skipped for that surface),
//! 3. clear the union of the slot's previous sprite rects and the new rects to transparent,
//! 4. alpha-blend the stored sprites (RGBA premultiplied → BGRA byte swizzle for Argb8888
//!    little-endian; premultiplied "over": `out = src + dst * (1 - src_a)`),
//! 5. damage the union of the previously committed rects (what is on screen) and the new
//!    rects — or the full buffer after a (re)configure,
//! 6. attach + commit.
//!
//! Per-slot clear rects keep every buffer slot internally consistent ("transparent except the
//! sprites last drawn into it"), so partial damage never uploads stale pixels.
//!
//! ## Event pumping
//!
//! `process_events` flushes outgoing requests, then loops `dispatch_pending` + non-blocking
//! `prepare_read().read()` until the socket would block. Configures are applied in the
//! `LayerShellHandler::configure` callback (SCTK auto-acks the configure serial); buffer
//! (re)creation is deferred to `end_frame`, where the conversion context is available.
//! Frame callbacks are **not** requested: the integrator's run loop paces presentation
//! (≈60 Hz), like the Windows platform.
//!
//! ## Context refresh
//!
//! `end_frame`/`present_*` have no bridge parameter, so the KWin↔logical conversion context
//! (bounding box, per-output origin/dpr, primary dpr) is cached in a `RefCell` and refreshed
//! whenever a bridge-taking method ([`WaylandOverlay::cursor_pos_logical`],
//! [`WaylandOverlay::work_area_logical`], [`WaylandOverlay::corner_environment`]) is called —
//! the run loop calls `cursor_pos_logical` every frame, so the cache is at most one frame stale.
//! When the bridge has not pushed any outputs yet, the context is built from the Wayland-side
//! output info (xdg-output logical position/size + integer wl_output scale) instead.
//!
//! ## Known limitations / [UNVERIFIED]
//!
//! - Mixed-dpr multi-monitor: sprites are rendered once at the primary dpr; on a secondary
//!   output with a different dpr the sprite keeps its device size while positions scale by that
//!   output's dpr (its logical size therefore differs). Same simplification as the coordinate
//!   contract formula.
//! - KWin output names are assumed to match wl_output/xdg-output names (both are connector
//!   names like `HDMI-A-1` on KWin) for bridging bridge↔Wayland output identity. With a single
//!   output the match degrades to "the only output".
//! - The bridge never reports removed outputs, so a hot-unplugged output can linger in the
//!   bridge list; the overlay cross-checks with its own wl_output list (surfaces are created /
//!   destroyed from Wayland events, not from the bridge).
//! - Output transforms other than `Normal` are not handled (KWin desktops are normally
//!   unrotated); `transform_changed` is a no-op.
//! - Cannot be runtime-tested on the build machine (no KDE Wayland session inside WSL).

use std::cell::RefCell;

use catcore::corner_play::{CornerEnvironment, CornerPlayGeometry, DockOrientation};
use catcore::geom::{Point, Rect};
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState, Region};
use smithay_client_toolkit::dispatch2::Dispatch2;
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shm::slot::{Buffer, SlotPool};
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_registry, registry_handlers};
use wayland_client::backend::WaylandError;
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::{wl_output, wl_shm, wl_surface};
use wayland_client::{Connection, EventQueue, QueueHandle};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};

use super::bridge::{KWinBridge, OutputInfo};
use crate::app::FrameImage;

/// Namespace of the layer surfaces (shown in compositor debug tooling).
const LAYER_NAMESPACE: &str = "cat-cursor";

// =====================================================================================
// Conversion context (KWin global logical space ↔ catcore logical space)
// =====================================================================================

/// Per-output geometry in KWin global logical space (Y down).
#[derive(Clone, Debug)]
struct CtxOutput {
    name: String,
    /// Output origin (top-left) in KWin global logical px.
    origin: (f64, f64),
    /// Output logical size.
    size: (f64, f64),
    /// Exact device-pixel ratio.
    dpr: f64,
    /// Work area `(x, y, w, h)` in KWin space; `None` when unknown (Wayland-only fallback).
    work_area: Option<(f64, f64, f64, f64)>,
}

impl CtxOutput {
    fn area(&self) -> f64 {
        self.size.0 * self.size.1
    }
}

/// Cached conversion context. Refreshed from the bridge (preferred) or Wayland output info.
#[derive(Clone, Debug)]
struct ConvertContext {
    /// Bounding box of all outputs in KWin space: `(min_x, min_y, max_x, max_y)`.
    bbox: (f64, f64, f64, f64),
    outputs: Vec<CtxOutput>,
    /// dpr of the primary output (largest area; ties keep the first).
    primary_dpr: f64,
    /// Index of the primary output within `outputs`.
    primary: usize,
    /// False when no output geometry is known at all.
    valid: bool,
}

impl ConvertContext {
    fn invalid() -> ConvertContext {
        ConvertContext {
            bbox: (0.0, 0.0, 0.0, 0.0),
            outputs: Vec::new(),
            primary_dpr: 1.0,
            primary: 0,
            valid: false,
        }
    }

    fn finish(outputs: Vec<CtxOutput>) -> ConvertContext {
        if outputs.is_empty() {
            return ConvertContext::invalid();
        }
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for o in &outputs {
            min_x = min_x.min(o.origin.0);
            min_y = min_y.min(o.origin.1);
            max_x = max_x.max(o.origin.0 + o.size.0);
            max_y = max_y.max(o.origin.1 + o.size.1);
        }
        // Primary = largest area; strictly-greater comparison keeps the first on ties.
        let mut primary = 0;
        for (i, o) in outputs.iter().enumerate() {
            if o.area() > outputs[primary].area() {
                primary = i;
            }
        }
        let primary_dpr = outputs[primary].dpr;
        ConvertContext {
            bbox: (min_x, min_y, max_x, max_y),
            outputs,
            primary_dpr,
            primary,
            valid: true,
        }
    }

    /// Builds the context from bridge-pushed output geometries (preferred source: exact dpr and
    /// work areas).
    fn from_bridge(outputs: &[OutputInfo]) -> ConvertContext {
        let ctx_outputs: Vec<CtxOutput> = outputs
            .iter()
            .map(|o| CtxOutput {
                name: o.name.clone(),
                origin: (o.output_rect.0, o.output_rect.1),
                size: (o.output_rect.2, o.output_rect.3),
                dpr: o.dpr,
                work_area: Some(o.work_area),
            })
            .collect();
        ConvertContext::finish(ctx_outputs)
    }

    /// Builds the context from Wayland-side output info (fallback when the bridge has not
    /// pushed anything yet). Work areas are unknown here (`None`).
    fn from_wayland(output_state: &OutputState) -> ConvertContext {
        let mut ctx_outputs = Vec::new();
        for wl in output_state.outputs() {
            let Some(info) = output_state.info(&wl) else {
                continue;
            };
            let (Some(pos), Some(size)) = (info.logical_position, info.logical_size) else {
                continue;
            };
            ctx_outputs.push(CtxOutput {
                name: info.name.clone().unwrap_or_default(),
                origin: (pos.0 as f64, pos.1 as f64),
                size: (size.0 as f64, size.1 as f64),
                dpr: (info.scale_factor.max(1)) as f64,
                work_area: None,
            });
        }
        ConvertContext::finish(ctx_outputs)
    }

    fn primary_output(&self) -> Option<&CtxOutput> {
        if self.valid {
            self.outputs.get(self.primary)
        } else {
            None
        }
    }

    /// Finds the context output for a surface: by name, else the single output when there is
    /// exactly one (order-independent), else `None`.
    fn output_for(&self, name: &str) -> Option<&CtxOutput> {
        if !self.valid {
            return None;
        }
        if let Some(o) = self.outputs.iter().find(|o| o.name == name) {
            return Some(o);
        }
        if self.outputs.len() == 1 {
            return self.outputs.first();
        }
        None
    }
}

/// Converts a KWin-space rect `(x, y, w, h)` (Y down) to a catcore logical `Rect` (Y up),
/// given the outputs bounding box `(min_x, min_y, max_x, max_y)` in KWin space.
fn kwin_rect_to_logical(r: (f64, f64, f64, f64), bbox: (f64, f64, f64, f64)) -> Rect {
    // KWin (x, y) is the top-left; in logical Y-up space the rect's bottom edge is
    // bbox.max_y - (y + h) and its left edge is x - bbox.min_x.
    Rect::new(r.0 - bbox.0, bbox.3 - (r.1 + r.3), r.2, r.3)
}

// =====================================================================================
// Overlay state (Wayland event handler state)
// =====================================================================================

/// A stored sprite frame (copy of the relevant `FrameImage` fields).
struct StoredFrame {
    width: u32,
    height: u32,
    /// RGBA8 premultiplied, top-down rows (tiny-skia layout).
    pixels: Vec<u8>,
    /// Sprite center in catcore logical coordinates (Y up).
    logical_center: Point,
}

impl StoredFrame {
    fn from_image(frame: &FrameImage) -> StoredFrame {
        StoredFrame {
            width: frame.width,
            height: frame.height,
            pixels: frame.pixels.clone(),
            logical_center: frame.logical_center,
        }
    }
}

/// A device-pixel rect in surface-local buffer coordinates (Y down).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DevRect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl DevRect {
    fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    /// Intersects with the buffer bounds `(0, 0, buf_w, buf_h)`.
    fn clipped(&self, buf_w: i32, buf_h: i32) -> DevRect {
        let x0 = self.x.max(0);
        let y0 = self.y.max(0);
        let x1 = (self.x + self.w).min(buf_w);
        let y1 = (self.y + self.h).min(buf_h);
        DevRect { x: x0, y: y0, w: (x1 - x0).max(0), h: (y1 - y0).max(0) }
    }
}

/// One fullscreen layer surface per output.
struct OutputSurface {
    output: wl_output::WlOutput,
    /// wl_output/xdg-output name, used to match bridge `OutputInfo` entries.
    output_name: String,
    layer: LayerSurface,
    /// `wp_viewport` for exact fractional-dpr rendering; `None` → integer buffer-scale fallback.
    viewport: Option<wp_viewport::WpViewport>,
    /// Kept alive so the empty input region object is not destroyed prematurely.
    _input_region: Option<Region>,
    pool: Option<SlotPool>,
    buffers: [Option<Buffer>; 2],
    next_buffer: usize,
    /// Configure size in surface-local **logical** units.
    logical_w: u32,
    logical_h: u32,
    /// Buffer pixels per logical unit currently used for the buffers.
    render_scale: f64,
    /// Current buffer device-pixel size.
    buf_w: i32,
    buf_h: i32,
    configured: bool,
    /// Set when the pool/buffers must be (re)created in `end_frame`.
    buffers_dirty: bool,
    needs_full_damage: bool,
    /// Sprite rects drawn in the last committed frame (what is on screen).
    screen_rects: Vec<DevRect>,
    /// Sprite rects last drawn into each buffer slot.
    slot_rects: [Vec<DevRect>; 2],
}

impl OutputSurface {
    fn new(
        output: wl_output::WlOutput,
        output_name: String,
        layer: LayerSurface,
        viewport: Option<wp_viewport::WpViewport>,
        input_region: Option<Region>,
    ) -> OutputSurface {
        OutputSurface {
            output,
            output_name,
            layer,
            viewport,
            _input_region: input_region,
            pool: None,
            buffers: [None, None],
            next_buffer: 0,
            logical_w: 0,
            logical_h: 0,
            render_scale: 1.0,
            buf_w: 0,
            buf_h: 0,
            configured: false,
            buffers_dirty: true,
            needs_full_damage: true,
            screen_rects: Vec::new(),
            slot_rects: [Vec::new(), Vec::new()],
        }
    }

    /// (Re)creates the slot pool and the two Argb8888 buffers at
    /// `logical * render_scale` device pixels.
    fn recreate_buffers(&mut self, shm: &Shm) -> Result<(), String> {
        let scale = if self.render_scale.is_finite() && self.render_scale > 0.0 {
            self.render_scale
        } else {
            1.0
        };
        let buf_w = ((self.logical_w as f64 * scale).round() as i32).max(1);
        let buf_h = ((self.logical_h as f64 * scale).round() as i32).max(1);
        let bytes_per_buffer = buf_w as usize * buf_h as usize * 4;
        // Two buffers plus a little headroom: slot allocations are rounded up to 64 bytes.
        let mut pool = SlotPool::new((bytes_per_buffer + 64) * 2, shm)
            .map_err(|e| format!("failed to create wl_shm pool: {e}"))?;
        let mut buffers: [Option<Buffer>; 2] = [None, None];
        for slot in buffers.iter_mut() {
            let (buffer, _canvas) = pool
                .create_buffer(buf_w, buf_h, buf_w * 4, wl_shm::Format::Argb8888)
                .map_err(|e| format!("failed to create wl_shm buffer: {e}"))?;
            *slot = Some(buffer);
        }
        self.pool = Some(pool);
        self.buffers = buffers;
        self.buf_w = buf_w;
        self.buf_h = buf_h;
        self.next_buffer = 0;
        self.screen_rects.clear();
        self.slot_rects = [Vec::new(), Vec::new()];
        self.needs_full_damage = true;
        self.buffers_dirty = false;
        Ok(())
    }
}

/// The Wayland event-handler state (single threaded; driven by `process_events`).
struct OverlayState {
    registry_state: RegistryState,
    output_state: OutputState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    viewporter: Option<wp_viewporter::WpViewporter>,
    surfaces: Vec<OutputSurface>,
    cat: Option<StoredFrame>,
    dot: Option<StoredFrame>,
    cat_visible: bool,
    dot_visible: bool,
    /// Set when the Wayland connection failed (dispatch/read error).
    closed: bool,
}

impl OverlayState {
    /// Creates the per-output layer surface. Called from `OutputHandler::new_output` (initial
    /// outputs during the startup roundtrips, and hotplugged outputs later).
    fn add_output_surface(&mut self, qh: &QueueHandle<OverlayState>, output: wl_output::WlOutput) {
        if self.surfaces.iter().any(|s| s.output == output) {
            return;
        }
        let info = self.output_state.info(&output);
        let output_name = info
            .as_ref()
            .and_then(|i| i.name.clone())
            .unwrap_or_default();

        let wl_surface = self.compositor.create_surface(qh);
        let layer = self.layer_shell.create_layer_surface(
            qh,
            wl_surface,
            Layer::Overlay,
            Some(LAYER_NAMESPACE),
            Some(&output),
        );
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        layer.set_exclusive_zone(0);
        // Hint the output's logical size when known; 0 + full anchor also lets the compositor
        // fill the output (the configure handler copes with either).
        match info.as_ref().and_then(|i| i.logical_size) {
            Some((w, h)) if w > 0 && h > 0 => layer.set_size(w as u32, h as u32),
            _ => layer.set_size(0, 0),
        }

        // Click-through: an empty input region (no rectangles added) means the surface never
        // receives pointer/keyboard events; clicks pass through to windows below.
        let input_region = Region::new(&self.compositor).ok().map(|region| {
            layer.set_input_region(Some(region.wl_region()));
            region
        });

        // Exact fractional-dpr rendering path (buffer = logical * dpr, destination = logical).
        let viewport = self
            .viewporter
            .as_ref()
            .map(|vp| vp.get_viewport(layer.wl_surface(), qh, ViewportData));

        // Initial commit with no buffer → the compositor responds with a configure.
        layer.commit();

        self.surfaces.push(OutputSurface::new(output, output_name, layer, viewport, input_region));
    }
}

// =====================================================================================
// SCTK handler trait implementations
// =====================================================================================

impl CompositorHandler for OverlayState {
    fn scale_factor_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_factor: i32,
    ) {
        // The exact per-output dpr comes from the bridge (devicePixelRatio); the integer
        // wl_output scale event is not used for rendering.
    }

    fn transform_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_transform: wl_output::Transform,
    ) {
        // Output transforms other than Normal are not handled (see module docs).
    }

    fn frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
        // Frame callbacks are not requested; the run loop paces presentation.
    }

    fn surface_enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for OverlayState {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        self.add_output_surface(qh, output);
    }

    fn update_output(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _output: wl_output::WlOutput,
    ) {
        // Resolution/scale changes arrive as new layer-surface configures and bridge pushes;
        // both are handled at those sites.
    }

    fn output_destroyed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        output: wl_output::WlOutput,
    ) {
        // Dropping the LayerSurface sends zwlr_layer_surface_v1.destroy (SCTK's LayerSurfaceInner
        // Drop impl); KWin also tears down the output's layer surfaces server-side.
        self.surfaces.retain(|s| s.output != output);
    }
}

impl LayerShellHandler for OverlayState {
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, layer: &LayerSurface) {
        // The compositor closed this layer surface (e.g. its output went away). Drop it but keep
        // running: a hotplugged output arriving later creates a fresh surface via `new_output`.
        // Only an actual connection failure sets `closed`.
        self.surfaces.retain(|s| &s.layer != layer);
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        let Some(idx) = self.surfaces.iter().position(|s| &s.layer == layer) else {
            return;
        };
        let (mut w, mut h) = configure.new_size;
        if w == 0 || h == 0 {
            // The compositor lets us choose: fall back to the output's logical size.
            if let Some(info) = self.output_state.info(&self.surfaces[idx].output) {
                if let Some((lw, lh)) = info.logical_size {
                    w = lw.max(0) as u32;
                    h = lh.max(0) as u32;
                }
            }
        }
        if w == 0 || h == 0 {
            return; // still unknown; a later configure will retry
        }
        let surface = &mut self.surfaces[idx];
        if surface.configured && surface.logical_w == w && surface.logical_h == h {
            return;
        }
        surface.logical_w = w;
        surface.logical_h = h;
        surface.configured = true;
        surface.buffers_dirty = true;
        surface.needs_full_damage = true;
        surface.screen_rects.clear();
        surface.slot_rects = [Vec::new(), Vec::new()];
        // Viewport destination = logical size (buffer scale stays 1 on this path).
        if let Some(vp) = &surface.viewport {
            vp.set_destination(w as i32, h as i32);
        }
        // Buffer (re)creation is deferred to end_frame, where the conversion context (and thus
        // the exact dpr) is available.
    }
}

impl ShmHandler for OverlayState {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

// =====================================================================================
// udata types for the viewporter globals (no events on either interface)
// =====================================================================================

struct ViewporterGlobalData;

impl Dispatch2<wp_viewporter::WpViewporter, OverlayState> for ViewporterGlobalData {
    fn event(
        &self,
        _state: &mut OverlayState,
        _proxy: &wp_viewporter::WpViewporter,
        _event: wp_viewporter::Event,
        _conn: &Connection,
        _qh: &QueueHandle<OverlayState>,
    ) {
        // wp_viewporter has no events.
    }
}

struct ViewportData;

impl Dispatch2<wp_viewport::WpViewport, OverlayState> for ViewportData {
    fn event(
        &self,
        _state: &mut OverlayState,
        _proxy: &wp_viewport::WpViewport,
        _event: wp_viewport::Event,
        _conn: &Connection,
        _qh: &QueueHandle<OverlayState>,
    ) {
        // wp_viewport has no events.
    }
}

// =====================================================================================
// Public overlay type
// =====================================================================================

/// The Wayland layer-shell overlay. See the module docs for the coordinate contract, scaling
/// model and compositing model.
pub struct WaylandOverlay {
    conn: Connection,
    event_queue: EventQueue<OverlayState>,
    state: OverlayState,
    /// Cached conversion context; refreshed by the bridge-taking methods (they take `&self`).
    ctx: RefCell<ConvertContext>,
}

impl WaylandOverlay {
    /// Connects to the Wayland compositor, binds the needed globals, creates one layer surface
    /// per output, and performs the startup roundtrips so initial configures are processed.
    ///
    /// Fails with a clear error on non-Wayland sessions or compositors without
    /// `zwlr_layer_shell_v1` (KWin ≥ Plasma 5.25; all Plasma 6 versions qualify).
    pub fn new(bridge: &KWinBridge) -> Result<WaylandOverlay, String> {
        let conn = Connection::connect_to_env().map_err(|e| {
            format!("cannot connect to the Wayland compositor (is this a Wayland session? \
                     WAYLAND_DISPLAY / XDG_RUNTIME_DIR set?): {e}")
        })?;
        let (globals, mut event_queue) = registry_queue_init(&conn)
            .map_err(|e| format!("failed to initialize the Wayland registry: {e}"))?;
        let qh = event_queue.handle();

        let compositor = CompositorState::bind(&globals, &qh)
            .map_err(|e| format!("wl_compositor is not available: {e}"))?;
        let layer_shell = LayerShell::bind(&globals, &qh).map_err(|_| {
            "zwlr_layer_shell_v1 is not available — the overlay requires KWin (Plasma 5.25+) \
             or another layer-shell compositor"
                .to_string()
        })?;
        let shm =
            Shm::bind(&globals, &qh).map_err(|e| format!("wl_shm is not available: {e}"))?;
        // Optional: exact fractional-dpr rendering via wp_viewport.
        let viewporter: Option<wp_viewporter::WpViewporter> =
            globals.bind(&qh, 1..=1, ViewporterGlobalData).ok();
        let output_state = OutputState::new(&globals, &qh);
        let registry_state = RegistryState::new(&globals);

        let mut state = OverlayState {
            registry_state,
            output_state,
            compositor,
            layer_shell,
            shm,
            viewporter,
            surfaces: Vec::new(),
            cat: None,
            dot: None,
            cat_visible: false,
            dot_visible: false,
            closed: false,
        };

        // Roundtrip 1: receive globals + output info; `new_output` fires per output and creates
        // + initially commits the layer surfaces. Roundtrip 2: receive the resulting configures.
        event_queue
            .roundtrip(&mut state)
            .map_err(|e| format!("Wayland roundtrip failed during startup: {e}"))?;
        event_queue
            .roundtrip(&mut state)
            .map_err(|e| format!("Wayland roundtrip failed during startup: {e}"))?;

        if state.surfaces.is_empty() {
            return Err("no Wayland outputs were advertised by the compositor".to_string());
        }

        let ctx = build_context(bridge, &state.output_state);
        Ok(WaylandOverlay {
            conn,
            event_queue,
            state,
            ctx: RefCell::new(ctx),
        })
    }

    /// Device pixels per logical point of the primary (largest-area) output — the scale the
    /// `App` renders sprites at. Returns 1.0 when no output geometry is known yet.
    ///
    /// On the `wp_viewport` path this is the exact (fractional) dpr — matching the buffer
    /// sizing and position math in [`Self::end_frame`]. Without `wp_viewporter` the overlay
    /// falls back to integer buffer scales, so this returns the matching rounded scale to keep
    /// sprite size and buffer scale consistent.
    pub fn scale_factor(&self) -> f64 {
        let ctx = self.ctx.borrow();
        if !ctx.valid {
            return 1.0;
        }
        if self.state.viewporter.is_some() {
            ctx.primary_dpr
        } else {
            ctx.primary_dpr.round().max(1.0)
        }
    }

    /// Latest global cursor position in catcore logical coordinates (Y up).
    ///
    /// Also refreshes the cached conversion context from the bridge (see module docs).
    pub fn cursor_pos_logical(&self, bridge: &KWinBridge) -> Point {
        self.refresh_context(bridge);
        let (kx, ky) = bridge.cursor_pos_kwin();
        let ctx = self.ctx.borrow();
        if !ctx.valid {
            // No output geometry known yet: return the raw KWin coordinates as a best effort.
            return Point::new(kx as f64, ky as f64);
        }
        // logical_from_kwin(kx, ky) = (kx - bbox.min_x, bbox.max_y - ky)
        Point::new(kx as f64 - ctx.bbox.0, ctx.bbox.3 - ky as f64)
    }

    /// Primary output work area in catcore logical coordinates (excludes panels/struts when the
    /// bridge has pushed work areas; falls back to the full output rect otherwise).
    pub fn work_area_logical(&self, bridge: &KWinBridge) -> Rect {
        self.refresh_context(bridge);
        let ctx = self.ctx.borrow();
        let Some(primary) = ctx.primary_output() else {
            return Rect::ZERO;
        };
        let wa = primary.work_area.unwrap_or((
            primary.origin.0,
            primary.origin.1,
            primary.size.0,
            primary.size.1,
        ));
        kwin_rect_to_logical(wa, ctx.bbox)
    }

    /// Desktop/panel environment for corner-rest mode, derived from the primary output's
    /// geometry vs. work-area difference (research §8). Returns `None` when the bridge has not
    /// pushed output geometries yet (work areas are only known from the bridge).
    ///
    /// Dock icons are **estimated** via `CornerPlayGeometry::build_estimated_dock_layout` with
    /// the panel thickness as the tile-size hint and 6 icons — Linux has no Accessibility-style
    /// API to query real panel launcher icons, so this is a documented estimate (the function
    /// returns `None` for hidden/auto-hidden panels, degrading to no dock icons).
    pub fn corner_environment(&self, bridge: &KWinBridge) -> Option<CornerEnvironment> {
        self.refresh_context(bridge);
        let ctx = self.ctx.borrow();
        let primary = ctx.primary_output()?;
        let wa = primary.work_area?;
        let out = (primary.origin.0, primary.origin.1, primary.size.0, primary.size.1);

        // Panel insets in KWin space (Y down): positive value = panel on that edge.
        let inset_top = wa.1 - out.1;
        let inset_bottom = (out.1 + out.3) - (wa.1 + wa.3);
        let inset_left = wa.0 - out.0;
        let inset_right = (out.0 + out.2) - (wa.0 + wa.2);

        // Pick the largest inset (KDE setups typically have exactly one panel). Ties resolve in
        // the order bottom > left > right > top. A top panel maps to `DockOrientation::Bottom`
        // because the macOS-derived enum has no Top case; the estimated layout then finds no
        // bottom inset and degrades to no dock icons (documented).
        let (orientation, inset) = pick_panel_edge(inset_bottom, inset_left, inset_right, inset_top);

        let screen_frame = kwin_rect_to_logical(out, ctx.bbox);
        let visible_frame = kwin_rect_to_logical(wa, ctx.bbox);

        let (dock_rect, dock_icons) = match CornerPlayGeometry::build_estimated_dock_layout(
            screen_frame,
            visible_frame,
            orientation,
            inset, // tile-size hint = panel thickness
            6,     // estimated icon count
        ) {
            Some((rect, icons)) => (Some(rect), icons),
            None => (None, Vec::new()),
        };

        Some(CornerEnvironment::new(
            visible_frame,
            Some(screen_frame),
            orientation,
            dock_rect,
            dock_icons,
        ))
    }

    /// Stores the latest cat frame for presentation at the next `end_frame`.
    pub fn present_cat(&mut self, frame: &FrameImage) {
        self.state.cat = Some(StoredFrame::from_image(frame));
        self.state.cat_visible = true;
    }

    /// Hides the cat at the next `end_frame`.
    pub fn hide_cat(&mut self) {
        self.state.cat_visible = false;
        self.state.cat = None;
    }

    /// Stores the latest pointer-dot frame for presentation at the next `end_frame`.
    pub fn present_dot(&mut self, frame: &FrameImage) {
        self.state.dot = Some(StoredFrame::from_image(frame));
        self.state.dot_visible = true;
    }

    /// Hides the pointer dot at the next `end_frame`.
    pub fn hide_dot(&mut self) {
        self.state.dot_visible = false;
        self.state.dot = None;
    }

    /// Non-blocking Wayland event pump: flushes outgoing requests, then dispatches pending
    /// events and reads the socket until it would block. Applies layer-surface configures and
    /// output hotplug via the handler callbacks.
    pub fn process_events(&mut self) {
        if self.state.closed {
            return;
        }
        let _ = self.conn.flush();
        loop {
            match self.event_queue.dispatch_pending(&mut self.state) {
                Ok(_) => {}
                Err(_) => {
                    self.state.closed = true;
                    return;
                }
            }
            let Some(guard) = self.conn.prepare_read() else {
                break;
            };
            match guard.read() {
                Ok(_) => continue,
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(_) => {
                    self.state.closed = true;
                    return;
                }
            }
        }
    }

    /// Recomposites the damaged regions of every configured output surface and attaches +
    /// commits the double buffers. See the module docs for the compositing model.
    pub fn end_frame(&mut self) {
        if self.state.closed {
            return;
        }
        let ctx = self.ctx.borrow().clone();
        if !ctx.valid {
            return;
        }
        let state = &mut self.state;
        let OverlayState {
            surfaces,
            cat,
            dot,
            cat_visible,
            dot_visible,
            shm,
            ..
        } = state;
        let cat = if *cat_visible { cat.as_ref() } else { None };
        let dot = if *dot_visible { dot.as_ref() } else { None };
        for surface in surfaces.iter_mut() {
            composite_surface(surface, shm, cat, dot, &ctx);
        }
    }

    /// True when the Wayland connection failed (dispatch/read error) and the overlay can no
    /// longer present anything. (Additive helper for the integrator's run loop; not part of the
    /// required API.)
    pub fn is_closed(&self) -> bool {
        self.state.closed
    }

    /// Refreshes the cached conversion context from the bridge (preferred) or Wayland output
    /// info (fallback). Called by every bridge-taking method.
    fn refresh_context(&self, bridge: &KWinBridge) {
        let ctx = build_context(bridge, &self.state.output_state);
        *self.ctx.borrow_mut() = ctx;
    }
}

/// Builds the conversion context: from the bridge when it has pushed outputs, else from
/// Wayland-side output info.
fn build_context(bridge: &KWinBridge, output_state: &OutputState) -> ConvertContext {
    let bridge_outputs = bridge.outputs();
    if bridge_outputs.is_empty() {
        ConvertContext::from_wayland(output_state)
    } else {
        ConvertContext::from_bridge(&bridge_outputs)
    }
}

/// Picks the panel edge from the four KWin-space insets. Returns the orientation and the inset
/// (panel thickness in logical px). Ties resolve bottom > left > right > top; a top panel maps
/// to `DockOrientation::Bottom` (the enum has no Top case) and degrades gracefully downstream.
fn pick_panel_edge(
    bottom: f64,
    left: f64,
    right: f64,
    top: f64,
) -> (DockOrientation, f64) {
    let mut best = (DockOrientation::Bottom, bottom);
    if left > best.1 {
        best = (DockOrientation::Left, left);
    }
    if right > best.1 {
        best = (DockOrientation::Right, right);
    }
    if top > best.1 {
        best = (DockOrientation::Bottom, top); // no Top case; see corner_environment docs
    }
    best
}

// =====================================================================================
// Per-surface compositing
// =====================================================================================

/// One sprite placement: the frame to blend plus its buffer-pixel geometry.
struct Placement<'a> {
    frame: &'a StoredFrame,
    /// Unclipped top-left in buffer px (rounded).
    raw_x: i32,
    raw_y: i32,
    /// Clipped to the buffer bounds.
    rect: DevRect,
}

/// Computes the buffer-pixel placement of a sprite on one output surface.
///
/// ```text
/// buffer_pos = (kwin_from_logical(center) - output.origin) * dpr - half sprite device size
/// ```
fn place_frame<'a>(
    frame: &'a StoredFrame,
    out: &CtxOutput,
    bbox: (f64, f64, f64, f64),
    render_scale: f64,
    buf_w: i32,
    buf_h: i32,
) -> Option<Placement<'a>> {
    // kwin_from_logical(p) = (p.x + bbox.min_x, bbox.max_y - p.y)
    let kx = frame.logical_center.x + bbox.0;
    let ky = bbox.3 - frame.logical_center.y;
    // Surface-local logical = KWin global - output origin; buffer px = logical * scale.
    let center_x = (kx - out.origin.0) * render_scale;
    let center_y = (ky - out.origin.1) * render_scale;
    let raw_x = (center_x - frame.width as f64 * 0.5).round() as i32;
    let raw_y = (center_y - frame.height as f64 * 0.5).round() as i32;
    let rect = DevRect {
        x: raw_x,
        y: raw_y,
        w: frame.width as i32,
        h: frame.height as i32,
    }
    .clipped(buf_w, buf_h);
    if rect.is_empty() {
        return None;
    }
    Some(Placement { frame, raw_x, raw_y, rect })
}

/// Composites one output surface for this frame: clear old+new sprite rects, blend the stored
/// sprites, damage, attach + commit.
fn composite_surface(
    surface: &mut OutputSurface,
    shm: &Shm,
    cat: Option<&StoredFrame>,
    dot: Option<&StoredFrame>,
    ctx: &ConvertContext,
) {
    if !surface.configured || surface.logical_w == 0 || surface.logical_h == 0 {
        return;
    }
    let Some(out) = ctx.output_for(&surface.output_name) else {
        return; // no geometry for this output yet; skip this frame
    };

    // Effective render scale: exact dpr on the viewporter path, rounded integer scale on the
    // buffer-scale fallback path (kept consistent with the buffer sizing and position math).
    let desired_scale = if surface.viewport.is_some() {
        out.dpr
    } else {
        out.dpr.round().max(1.0)
    };
    let scale_changed = (desired_scale - surface.render_scale).abs() > f64::EPSILON;
    if surface.buffers_dirty || scale_changed || surface.pool.is_none() {
        surface.render_scale = desired_scale;
        surface.buffers_dirty = true;
        if let Err(e) = surface.recreate_buffers(shm) {
            eprintln!("catcursor: failed to (re)create overlay buffers: {e}");
            return;
        }
        // Keep the compositor-facing scale state consistent with the new buffers.
        if let Some(vp) = &surface.viewport {
            vp.set_destination(surface.logical_w as i32, surface.logical_h as i32);
        } else {
            let _ = surface
                .layer
                .set_buffer_scale(desired_scale.round().max(1.0) as u32);
        }
    }
    let (buf_w, buf_h) = (surface.buf_w, surface.buf_h);
    if buf_w <= 0 || buf_h <= 0 {
        return;
    }
    let render_scale = surface.render_scale;

    // ----- compute new sprite placements -----
    let mut placements: Vec<Placement<'_>> = Vec::with_capacity(2);
    for frame in [cat, dot].into_iter().flatten() {
        if let Some(p) = place_frame(frame, out, ctx.bbox, render_scale, buf_w, buf_h) {
            placements.push(p);
        }
    }
    let new_rects: Vec<DevRect> = placements.iter().map(|p| p.rect).collect();

    // ----- pick a free buffer slot -----
    // (`surface.buffers[i]` and `surface.pool` are disjoint fields, so the borrows coexist.)
    let first = surface.next_buffer % 2;
    let mut slot: Option<usize> = None;
    for i in [first, 1 - first] {
        let available = match (surface.buffers[i].as_ref(), surface.pool.as_mut()) {
            (Some(buffer), Some(pool)) => buffer.canvas(pool).is_some(),
            _ => false,
        };
        if available {
            slot = Some(i);
            break;
        }
    }
    let Some(slot) = slot else {
        return; // both buffers still busy with the compositor; skip this frame
    };

    // ----- clear union(slot's previous rects, new rects), then blend the sprites -----
    // Scoped so the buffer/pool borrows end before the damage + commit section.
    {
        let OutputSurface { buffers, pool, slot_rects, .. } = &mut *surface;
        let Some(pool) = pool.as_mut() else {
            return;
        };
        let Some(buffer) = buffers[slot].as_ref() else {
            return;
        };
        let Some(canvas) = buffer.canvas(pool) else {
            return; // lost the race with the compositor; skip
        };
        for rect in slot_rects[slot].iter().chain(new_rects.iter()) {
            clear_rect(canvas, buf_w, *rect);
        }
        for placement in &placements {
            blend_frame(canvas, buf_w, buf_h, placement);
        }
    }

    // ----- damage union(screen rects, new rects), or the full buffer after reconfigure -----
    let wl_surface = surface.layer.wl_surface();
    if surface.needs_full_damage {
        wl_surface.damage_buffer(0, 0, buf_w, buf_h);
        surface.needs_full_damage = false;
    } else {
        for rect in surface.screen_rects.iter().chain(new_rects.iter()) {
            if !rect.is_empty() {
                wl_surface.damage_buffer(rect.x, rect.y, rect.w, rect.h);
            }
        }
    }

    // ----- attach + commit -----
    {
        let Some(buffer) = surface.buffers[slot].as_ref() else {
            return;
        };
        if buffer.attach_to(wl_surface).is_err() {
            return;
        }
    }
    surface.layer.commit();

    // ----- update damage tracking -----
    surface.slot_rects[slot] = new_rects.clone();
    surface.screen_rects = new_rects;
    surface.next_buffer = 1 - slot;
}

/// Zeroes a (pre-clipped) rect in an Argb8888 buffer.
fn clear_rect(canvas: &mut [u8], buf_w: i32, rect: DevRect) {
    if rect.is_empty() {
        return;
    }
    let stride = buf_w as usize * 4;
    for row in rect.y..rect.y + rect.h {
        if row < 0 {
            continue;
        }
        let start = row as usize * stride + rect.x.max(0) as usize * 4;
        let len = rect.w.max(0) as usize * 4;
        if start + len <= canvas.len() {
            canvas[start..start + len].fill(0);
        }
    }
}

/// Alpha-blends one sprite into the canvas.
///
/// `FrameImage` pixels are RGBA8 **premultiplied**, top-down rows; the wl_shm Argb8888 canvas on
/// little-endian wants bytes `[B, G, R, A]` per pixel. Blending is premultiplied "over":
/// `out = src + dst * (1 - src_a)` per channel (including alpha), which reduces to a plain copy
/// over transparent destination pixels and correctly layers the dot over the cat on overlap.
fn blend_frame(canvas: &mut [u8], buf_w: i32, buf_h: i32, placement: &Placement<'_>) {
    let frame = placement.frame;
    let rect = placement.rect;
    if rect.is_empty() {
        return;
    }
    let stride = buf_w as usize * 4;
    let src_stride = frame.width as usize * 4;
    // Source pixel offset of the clipped rect's top-left within the frame.
    let src_off_x = rect.x - placement.raw_x;
    let src_off_y = rect.y - placement.raw_y;
    for dy in 0..rect.h {
        let dst_y = rect.y + dy;
        let src_y = src_off_y + dy;
        if dst_y < 0 || dst_y >= buf_h || src_y < 0 || src_y >= frame.height as i32 {
            continue;
        }
        for dx in 0..rect.w {
            let dst_x = rect.x + dx;
            let src_x = src_off_x + dx;
            if dst_x < 0 || dst_x >= buf_w || src_x < 0 || src_x >= frame.width as i32 {
                continue;
            }
            let si = src_y as usize * src_stride + src_x as usize * 4;
            let di = dst_y as usize * stride + dst_x as usize * 4;
            if si + 4 > frame.pixels.len() || di + 4 > canvas.len() {
                continue;
            }
            let src = &frame.pixels[si..si + 4]; // [R, G, B, A] premultiplied
            let a = src[3] as u32;
            if a == 0 {
                continue; // fully transparent source pixel
            }
            let dst = &mut canvas[di..di + 4]; // [B, G, R, A]
            let inv = 255 - a;
            // out = src + (dst * inv + 127) / 255, per channel; canvas order B, G, R, A.
            dst[0] = (src[2] as u32 + (dst[0] as u32 * inv + 127) / 255) as u8; // B
            dst[1] = (src[1] as u32 + (dst[1] as u32 * inv + 127) / 255) as u8; // G
            dst[2] = (src[0] as u32 + (dst[2] as u32 * inv + 127) / 255) as u8; // R
            dst[3] = (a + (dst[3] as u32 * inv + 127) / 255) as u8; // A
        }
    }
}

// =====================================================================================
// Dispatch wiring (SCTK 0.21: delegate_registry! + delegate_dispatch2!)
// =====================================================================================

delegate_registry!(OverlayState);

impl ProvidesRegistryState for OverlayState {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }

    registry_handlers![OutputState];
}

smithay_client_toolkit::delegate_dispatch2!(OverlayState);

// =====================================================================================
// Tests (pure helpers only; the Wayland/D-Bus paths need a live KDE session)
// =====================================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kwin_rect_to_logical_flips_y() {
        // Single 1920x1080 output at KWin origin (0, 0): bbox = (0, 0, 1920, 1080).
        let bbox = (0.0, 0.0, 1920.0, 1080.0);
        // Full output -> logical (0, 0, 1920, 1080).
        assert_eq!(
            kwin_rect_to_logical((0.0, 0.0, 1920.0, 1080.0), bbox),
            Rect::new(0.0, 0.0, 1920.0, 1080.0)
        );
        // Bottom panel work area: KWin y=0..1000 (panel occupies y 1000..1080, Y down).
        // Logical: bottom edge = 1080 - 1080 = 0, top edge = 1080 - 0 = 1080 -> wait:
        // work area (0, 0, 1920, 1000) -> logical y = 1080 - (0 + 1000) = 80, height 1000.
        assert_eq!(
            kwin_rect_to_logical((0.0, 0.0, 1920.0, 1000.0), bbox),
            Rect::new(0.0, 80.0, 1920.0, 1000.0)
        );
        // Top panel work area: KWin y=80..1080 -> logical y = 1080 - 1080 = 0, height 1000.
        assert_eq!(
            kwin_rect_to_logical((0.0, 80.0, 1920.0, 1000.0), bbox),
            Rect::new(0.0, 0.0, 1920.0, 1000.0)
        );
    }

    #[test]
    fn kwin_rect_to_logical_with_offset_bbox() {
        // Two outputs side by side: left at KWin x=-1920, right at x=0; bbox min_x=-1920.
        let bbox = (-1920.0, 0.0, 1920.0, 1080.0);
        // Right output full rect -> logical x = 0 - (-1920) = 1920.
        assert_eq!(
            kwin_rect_to_logical((0.0, 0.0, 1920.0, 1080.0), bbox),
            Rect::new(1920.0, 0.0, 1920.0, 1080.0)
        );
    }

    #[test]
    fn pick_panel_edge_prefers_largest_inset() {
        assert_eq!(
            pick_panel_edge(48.0, 0.0, 0.0, 0.0),
            (DockOrientation::Bottom, 48.0)
        );
        assert_eq!(
            pick_panel_edge(0.0, 64.0, 0.0, 0.0),
            (DockOrientation::Left, 64.0)
        );
        assert_eq!(
            pick_panel_edge(0.0, 0.0, 32.0, 0.0),
            (DockOrientation::Right, 32.0)
        );
        // Top panel maps to Bottom (no Top case in the enum).
        assert_eq!(
            pick_panel_edge(0.0, 0.0, 0.0, 40.0),
            (DockOrientation::Bottom, 40.0)
        );
        // Larger wins regardless of edge.
        assert_eq!(
            pick_panel_edge(30.0, 0.0, 0.0, 50.0),
            (DockOrientation::Bottom, 50.0)
        );
        // No panel at all.
        assert_eq!(pick_panel_edge(0.0, 0.0, 0.0, 0.0), (DockOrientation::Bottom, 0.0));
    }

    #[test]
    fn dev_rect_clipping() {
        let r = DevRect { x: -10, y: -5, w: 100, h: 50 };
        assert_eq!(
            r.clipped(1920, 1080),
            DevRect { x: 0, y: 0, w: 90, h: 45 }
        );
        // Fully outside -> empty.
        let outside = DevRect { x: 5000, y: 0, w: 10, h: 10 };
        assert!(outside.clipped(1920, 1080).is_empty());
        // Fully inside -> unchanged.
        let inside = DevRect { x: 10, y: 10, w: 100, h: 100 };
        assert_eq!(inside.clipped(1920, 1080), inside);
    }

    #[test]
    fn blend_over_transparent_is_a_swizzled_copy() {
        // 1x1 buffer; sprite pixel = 50% premultiplied red: RGBA (128, 0, 0, 128).
        let mut canvas = vec![0u8; 4];
        let frame = StoredFrame {
            width: 1,
            height: 1,
            pixels: vec![128, 0, 0, 128],
            logical_center: Point::ZERO,
        };
        let placement = Placement {
            frame: &frame,
            raw_x: 0,
            raw_y: 0,
            rect: DevRect { x: 0, y: 0, w: 1, h: 1 },
        };
        blend_frame(&mut canvas, 1, 1, &placement);
        // Argb8888 LE byte order [B, G, R, A]; over transparent dst the result is the src.
        assert_eq!(canvas, vec![0, 0, 128, 128]);
    }

    #[test]
    fn blend_over_opaque_uses_premultiplied_over() {
        // dst = opaque white [B=255, G=255, R=255, A=255]; src = 50% red (128, 0, 0, 128).
        let mut canvas = vec![255u8, 255, 255, 255];
        let frame = StoredFrame {
            width: 1,
            height: 1,
            pixels: vec![128, 0, 0, 128],
            logical_center: Point::ZERO,
        };
        let placement = Placement {
            frame: &frame,
            raw_x: 0,
            raw_y: 0,
            rect: DevRect { x: 0, y: 0, w: 1, h: 1 },
        };
        blend_frame(&mut canvas, 1, 1, &placement);
        // inv = 127; out_c = src_c + (dst_c * 127 + 127) / 255
        // B: 0 + (255*127+127)/255 = 127 ; G: 127 ; R: 128 + 127 = 255 ; A: 128 + 127 = 255
        assert_eq!(canvas, vec![127, 127, 255, 255]);
    }

    #[test]
    fn blend_skips_fully_transparent_source_pixels() {
        let mut canvas = vec![9u8, 9, 9, 9];
        let frame = StoredFrame {
            width: 1,
            height: 1,
            pixels: vec![0, 0, 0, 0],
            logical_center: Point::ZERO,
        };
        let placement = Placement {
            frame: &frame,
            raw_x: 0,
            raw_y: 0,
            rect: DevRect { x: 0, y: 0, w: 1, h: 1 },
        };
        blend_frame(&mut canvas, 1, 1, &placement);
        assert_eq!(canvas, vec![9, 9, 9, 9]);
    }

    #[test]
    fn clear_rect_zeroes_only_the_rect() {
        let mut canvas = vec![0xFFu8; 4 * 4 * 4]; // 4x4 buffer
        clear_rect(&mut canvas, 4, DevRect { x: 1, y: 1, w: 2, h: 2 });
        for y in 0..4 {
            for x in 0..4 {
                let i = (y * 4 + x) * 4;
                let expected = if (1..3).contains(&x) && (1..3).contains(&y) { 0 } else { 0xFF };
                assert_eq!(canvas[i], expected, "pixel ({x}, {y})");
            }
        }
    }

    #[test]
    fn context_from_bridge_computes_bbox_and_primary() {
        let outputs = vec![
            OutputInfo {
                name: "HDMI-A-1".to_string(),
                output_rect: (0.0, 0.0, 1920.0, 1080.0),
                work_area: (0.0, 0.0, 1920.0, 1040.0),
                dpr: 1.0,
            },
            OutputInfo {
                name: "DP-1".to_string(),
                output_rect: (1920.0, 0.0, 1280.0, 1024.0),
                work_area: (1920.0, 0.0, 1280.0, 1024.0),
                dpr: 2.0,
            },
        ];
        let ctx = ConvertContext::from_bridge(&outputs);
        assert!(ctx.valid);
        assert_eq!(ctx.bbox, (0.0, 0.0, 3200.0, 1080.0));
        // Primary = largest area = HDMI-A-1 (1920*1080 > 1280*1024).
        assert_eq!(ctx.primary_dpr, 1.0);
        assert_eq!(ctx.outputs[ctx.primary].name, "HDMI-A-1");
        assert_eq!(ctx.output_for("DP-1").map(|o| o.dpr), Some(2.0));
        // With two outputs a name mismatch cannot be resolved.
        assert!(ctx.output_for("nope").is_none());
    }

    #[test]
    fn context_output_for_falls_back_to_single_output() {
        let outputs = vec![OutputInfo {
            name: "eDP-1".to_string(),
            output_rect: (0.0, 0.0, 1920.0, 1080.0),
            work_area: (0.0, 0.0, 1920.0, 1080.0),
            dpr: 1.5,
        }];
        let ctx = ConvertContext::from_bridge(&outputs);
        // Name mismatch still resolves when there is exactly one output.
        assert_eq!(ctx.output_for("unknown").map(|o| o.dpr), Some(1.5));
        assert_eq!(ctx.primary_dpr, 1.5);
    }

    #[test]
    fn place_frame_uses_the_coordinate_contract() {
        // Single 1920x1080 output at KWin (0,0), dpr 1; bbox (0,0,1920,1080).
        let out = CtxOutput {
            name: "HDMI-A-1".to_string(),
            origin: (0.0, 0.0),
            size: (1920.0, 1080.0),
            dpr: 1.0,
            work_area: None,
        };
        let bbox = (0.0, 0.0, 1920.0, 1080.0);
        // Sprite center at logical (960, 540) = screen center; 100x50 sprite.
        let frame = StoredFrame {
            width: 100,
            height: 50,
            pixels: vec![0; 100 * 50 * 4],
            logical_center: Point::new(960.0, 540.0),
        };
        let p = place_frame(&frame, &out, bbox, 1.0, 1920, 1080).expect("placement");
        // kwin center = (960 + 0, 1080 - 540) = (960, 540); top-left = (960-50, 540-25).
        assert_eq!((p.raw_x, p.raw_y), (910, 515));
        assert_eq!(p.rect, DevRect { x: 910, y: 515, w: 100, h: 50 });

        // Logical Y-up: logical y=1080 (top of screen) -> KWin y=0 -> buffer y = -h/2.
        let frame_top = StoredFrame {
            width: 100,
            height: 50,
            pixels: vec![0; 100 * 50 * 4],
            logical_center: Point::new(960.0, 1080.0),
        };
        let p = place_frame(&frame_top, &out, bbox, 1.0, 1920, 1080).expect("placement");
        assert_eq!((p.raw_x, p.raw_y), (910, -25));
        // Clipped at the top edge.
        assert_eq!(p.rect, DevRect { x: 910, y: 0, w: 100, h: 25 });
    }

    #[test]
    fn place_frame_scales_by_dpr() {
        let out = CtxOutput {
            name: "HDMI-A-1".to_string(),
            origin: (0.0, 0.0),
            size: (1920.0, 1080.0),
            dpr: 2.0,
            work_area: None,
        };
        let bbox = (0.0, 0.0, 1920.0, 1080.0);
        let frame = StoredFrame {
            width: 200,
            height: 100,
            pixels: vec![0; 200 * 100 * 4],
            logical_center: Point::new(960.0, 540.0),
        };
        // Buffer is 3840x2160 (logical * dpr); center in buffer px = (960*2, 540*2).
        let p = place_frame(&frame, &out, bbox, 2.0, 3840, 2160).expect("placement");
        assert_eq!((p.raw_x, p.raw_y), (1920 - 100, 1080 - 50));
    }
}
