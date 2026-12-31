//! Platform-neutral application glue: owns settings, the behavior state machine and the
//! sound engine, and turns input events + a pointer position into renderable frames.
//!
//! Mirrors the Swift `AppDelegate.stepFrame()` + `CatOverlayWindow.update()` +
//! `PointerDotWindow.update()` + `CatOverlayCanvasView.draw()` pipeline:
//!
//! ```text
//! platform input events ──▶ App::handle_input ──▶ CatStateMachine handlers
//! pointer (logical Y-up) ──▶ App::step_frame ──▶ update_pointer → tick → sound → render
//!                                                      │
//!                                                      ▼
//!                                              FrameOutput { cat, dot }
//!                                                      │
//!                                                      ▼
//!                                              platform.present_*()
//! ```
//!
//! All screen positions are catcore **logical coordinates** (Cocoa style: origin
//! bottom-left of the primary display, Y up). Each platform module converts to/from its
//! physical OS coordinates internally.

use catcore::canvas::{CatCanvas, Color, LineCap};
use catcore::corner_play::CornerEnvironment;
use catcore::geom::{Point, Rect};
use catcore::renderer::{self, RenderOptions};
use catcore::settings::AppSettings;
use catcore::state_machine::{CatBehaviorConfig, CatStateMachine};
use catcore::types::{CatClip, CatSoundCue, CursorFollowMode, PointerDotStyle};

use crate::sound::SoundEngine;

/// `CatOverlayWindow.basePixelsPerUnit` (Swift: 46.0).
pub const BASE_PIXELS_PER_UNIT: f64 = 46.0;
/// `CatOverlayWindow` panel size in logical points (Swift: 260).
pub const BASE_PANEL_SIZE: f64 = 260.0;
/// `PointerDotWindow` size in logical points (Swift: 34).
pub const DOT_WINDOW_SIZE: f64 = 34.0;

/// Platform-neutral input events, produced by the OS-specific input source and consumed
/// by [`App::handle_input`]. Mirrors the Swift `InputMonitor` callbacks.
#[derive(Clone, Copy, Debug)]
pub enum InputEvent {
    /// Global left mouse button down. `None` = position unknown (use current pointer).
    LeftClick(Option<Point>),
    /// Global left drag (button held, pointer moved).
    LeftDrag(Point),
    /// Global left mouse button up.
    LeftUp,
    RightClick,
    MiddleClick,
    Scroll {
        delta_x: f64,
        delta_y: f64,
        is_precise: bool,
        is_momentum: bool,
    },
    /// A key was pressed while typing (drives typing-avoidance on platforms that can
    /// observe focused input; platforms without that capability simply never send this).
    TypingKeyDown,
    EscapeKeyDown,
    /// Global pause/resume hotkey (⌘⌥P on macOS; Ctrl+Alt+P here).
    TogglePauseHotkey,
    /// System output volume changed (polled by the platform at ~2-4 Hz).
    VolumeChanged { volume: f32, muted: bool },
}

/// A rendered sprite ready for presentation.
pub struct FrameImage {
    pub width: u32,
    pub height: u32,
    /// RGBA8 **premultiplied** pixels, top-down rows (tiny-skia native layout).
    /// Windows presenters swizzle to BGRA; Wayland wl_shm Argb8888 wants BGRA byte order
    /// on little-endian too.
    pub pixels: Vec<u8>,
    /// Logical (Y-up) screen position of the sprite **center**.
    pub logical_center: Point,
    /// Logical size of the sprite in points (width == height for both cat and dot).
    #[allow(dead_code)] // part of the presenter contract; platforms use width/height today
    pub logical_size: f64,
}

/// Lightweight frame-timing instrumentation (Windows and Linux run loops).
/// Enabled per run with the `CATCURSOR_PERF=1` environment variable; reports to stderr.
#[derive(Default)]
pub struct PerfStats {
    frames: u32,
    window_ns: u128,
    sim_ns: u128,
    present_ns: u128,
}

impl PerfStats {
    pub fn enabled() -> bool {
        std::env::var("CATCURSOR_PERF").map(|v| v != "0").unwrap_or(false)
    }

    /// Records one frame and returns a report string every 300 frames (~5 s at 60 Hz).
    pub fn record(&mut self, frame_ns: u128, sim_ns: u128, present_ns: u128) -> Option<String> {
        self.frames += 1;
        self.window_ns += frame_ns;
        self.sim_ns += sim_ns;
        self.present_ns += present_ns;
        if self.frames < 300 {
            return None;
        }
        let f = self.frames as f64;
        let avg_frame_ms = self.window_ns as f64 / f / 1e6;
        let msg = format!(
            "perf: {} frames | avg frame {:.2} ms (sim {:.2} ms, present {:.2} ms) | {:.1} fps",
            self.frames,
            avg_frame_ms,
            self.sim_ns as f64 / f / 1e6,
            self.present_ns as f64 / f / 1e6,
            1000.0 / avg_frame_ms
        );
        self.frames = 0;
        self.window_ns = 0;
        self.sim_ns = 0;
        self.present_ns = 0;
        Some(msg)
    }
}

/// Per-frame render output.
pub struct FrameOutput {
    /// `None` when the cat is disabled/hidden — the platform should hide its overlay.
    pub cat: Option<FrameImage>,
    /// Pointer dot sprite, or `None` when the dot is off/hidden.
    pub dot: Option<FrameImage>,
}

pub struct App {
    pub settings: AppSettings,
    pub state_machine: CatStateMachine,
    pub sound: SoundEngine,
    /// Rolling / trailing animation state for the yarn-ball pointer dot.
    pub dot_anim: PointerDotAnim,
    last_settings_generation: u64,
}

impl App {
    /// `work_area` is the primary display work area in logical coordinates (used for the
    /// corner-rest anchor). `initial_pointer` is the current cursor position (logical).
    pub fn new(
        settings: AppSettings,
        initial_pointer: Point,
        work_area: Rect,
        corner_environment: Option<CornerEnvironment>,
    ) -> App {
        let ppu = BASE_PIXELS_PER_UNIT * settings.size_scale;
        let corner_anchor = CatStateMachine::corner_anchor(work_area, ppu);
        let initial_position = if settings.follow_mode == CursorFollowMode::CornerRest {
            corner_anchor
        } else {
            initial_pointer
        };
        let config = CatBehaviorConfig::new(
            settings.react_to_volume,
            settings.react_to_shake,
            settings.react_to_scroll,
            settings.idle_sleep_enabled,
            settings.avoid_typing_input,
            settings.corner_play_enabled,
        );
        let mut sound = SoundEngine::new();
        sound.set_coat(settings.coat);
        sound.set_master_volume(settings.sound_volume as f32);
        sound.set_sound_policy(settings.sound_policy());
        let state_machine = CatStateMachine::new(
            initial_position,
            config,
            settings.follow_mode,
            ppu,
            Some(corner_anchor),
            corner_environment,
            None,
        );
        let last_settings_generation = settings.generation;
        App {
            settings,
            state_machine,
            sound,
            dot_anim: PointerDotAnim::default(),
            last_settings_generation,
        }
    }

    /// Pushes current settings into the subsystems (sound engine, state machine config).
    /// Mirrors the Swift `syncSettingsToSubsystems()`.
    pub fn sync_settings(&mut self, work_area: Rect) {
        self.last_settings_generation = self.settings.generation;
        let ppu = BASE_PIXELS_PER_UNIT * self.settings.size_scale;
        let corner_anchor = CatStateMachine::corner_anchor(work_area, ppu);
        self.state_machine.corner_anchor = corner_anchor;
        self.sound.set_coat(self.settings.coat);
        self.sound.set_master_volume(self.settings.sound_volume as f32);
        self.sound.set_sound_policy(self.settings.sound_policy());
        self.state_machine.config = CatBehaviorConfig::new(
            self.settings.react_to_volume,
            self.settings.react_to_shake,
            self.settings.react_to_scroll,
            self.settings.idle_sleep_enabled,
            self.settings.avoid_typing_input,
            self.settings.corner_play_enabled,
        );
        if !self.settings.is_enabled || !self.settings.avoid_typing_input {
            self.state_machine.clear_typing_avoidance();
        }
        if !self.settings.is_enabled {
            self.sound.stop_all();
        }
    }

    /// Routes one platform input event into the state machine / settings.
    /// Mirrors the Swift `InputMonitor` callback wiring in `AppDelegate.setupMonitors()`.
    pub fn handle_input(&mut self, ev: InputEvent) {
        // The pause hotkey works even while disabled.
        if let InputEvent::TogglePauseHotkey = ev {
            self.settings.is_enabled = !self.settings.is_enabled;
            self.settings.mark_changed();
            return;
        }
        if !self.settings.is_enabled {
            return;
        }
        match ev {
            InputEvent::LeftClick(point) => self.state_machine.handle_left_click(point),
            InputEvent::LeftDrag(point) => self.state_machine.handle_left_drag(point),
            InputEvent::LeftUp => self.state_machine.handle_left_up(),
            InputEvent::RightClick => self.state_machine.handle_right_click(),
            InputEvent::MiddleClick => self.state_machine.handle_middle_click(),
            InputEvent::Scroll { delta_x, delta_y, is_precise, is_momentum } => {
                self.state_machine.handle_scroll(delta_x, delta_y, is_precise, is_momentum)
            }
            InputEvent::TypingKeyDown => {
                // Focused-input tracking (Accessibility on macOS) has no cross-platform
                // equivalent yet; platforms may synthesize TypingAvoidanceZone events
                // directly via `handle_typing_avoidance_zone` below.
            }
            InputEvent::EscapeKeyDown => self.state_machine.clear_typing_avoidance(),
            InputEvent::TogglePauseHotkey => unreachable!(),
            InputEvent::VolumeChanged { volume, muted } => {
                self.state_machine.handle_volume_change(volume, muted)
            }
        }
    }

    /// Direct typing-avoidance zone injection (for platforms that can observe the focused
    /// input field, e.g. via accessibility APIs).
    #[allow(dead_code)] // no platform can observe focused input yet; kept as the API point
    pub fn handle_typing_avoidance_zone(&mut self, zone: catcore::typing_avoidance::TypingAvoidanceZone) {
        if self.settings.is_enabled && self.settings.avoid_typing_input {
            self.state_machine.handle_typing_avoidance(zone);
        }
    }

    pub fn trigger_manual_clip(&mut self, clip: CatClip) {
        if !self.settings.is_enabled {
            self.settings.is_enabled = true;
            self.settings.mark_changed();
        }
        self.state_machine.trigger_manual_clip(clip);
    }

    /// Advances one frame. `pointer` and `work_area` are logical (Y-up); `scale_factor`
    /// is the platform backing scale (device pixels per logical point, e.g. 1.0/1.25/2.0).
    /// Mirrors `AppDelegate.stepFrame()` + the overlay/dot window updates.
    pub fn step_frame(
        &mut self,
        dt: f64,
        pointer: Point,
        work_area: Rect,
        scale_factor: f64,
    ) -> FrameOutput {
        if self.settings.generation != self.last_settings_generation {
            self.sync_settings(work_area);
        }

        if !self.settings.is_enabled {
            self.sound.sync_state(CatClip::Idle, self.settings.coat, dt, false);
            return FrameOutput { cat: None, dot: None };
        }

        let ppu = BASE_PIXELS_PER_UNIT * self.settings.size_scale;
        let corner_anchor = CatStateMachine::corner_anchor(work_area, ppu);
        self.state_machine
            .update_pointer(pointer, self.settings.follow_mode, ppu, Some(corner_anchor));

        let snapshot = self.state_machine.tick(dt);

        // Corner-shake recall: activate cursor following like the Swift app delegate.
        if snapshot.did_activate_follow_from_corner && !self.settings.follow_mode.follows_cursor() {
            self.settings.activate_cursor_follow();
            self.settings.mark_changed();
            self.state_machine.update_pointer(
                pointer,
                self.settings.follow_mode,
                ppu,
                Some(corner_anchor),
            );
        }

        // Audio: state-driven loops + edge cues (meow/pawTap/wakeStretch are played
        // directly; purr/spinDizzy/rollWhoosh are driven by sync_state), exactly like
        // the Swift stepFrame.
        self.sound.sync_state(snapshot.clip, self.settings.coat, dt, true);
        for cue in snapshot.sound_cues.iter().copied() {
            match cue {
                CatSoundCue::Meow { .. } | CatSoundCue::PawTap { .. } | CatSoundCue::WakeStretch => {
                    self.sound.play(cue);
                }
                _ => {}
            }
        }

        // ----- render the cat sprite -----
        let panel_size = (BASE_PANEL_SIZE * self.settings.size_scale.max(0.75)).ceil();
        let scale = scale_factor.max(0.5);
        let dev = (panel_size * scale).ceil().max(1.0) as u32;
        let mut canvas = CatCanvas::new(dev, dev);
        canvas.clear();
        // Establish a CoreGraphics-style Y-up user space in logical points:
        // user (0,0) = bottom-left of the panel, user (panel_size, panel_size) = top-right.
        canvas.scale(scale, scale);
        canvas.translate(0.0, panel_size);
        canvas.scale(1.0, -1.0);
        let options = RenderOptions {
            coat: self.settings.coat,
            show_bones: self.settings.show_bones,
            show_shadow: true,
            show_platform: false,
            ..Default::default()
        };
        renderer::draw(
            &mut canvas,
            Rect::new(0.0, 0.0, panel_size, panel_size),
            &snapshot.pose,
            snapshot.yaw,
            ppu,
            &options,
        );
        let pixmap = canvas.into_pixmap();
        let cat = FrameImage {
            width: dev,
            height: dev,
            pixels: pixmap.data().to_vec(),
            logical_center: snapshot.position,
            logical_size: panel_size,
        };

        // ----- render the pointer dot -----
        self.dot_anim.update(pointer, dt);
        let dot = if self.settings.pointer_dot_style != PointerDotStyle::Off
            && self.settings.follow_mode.follows_cursor()
            && !snapshot.is_avoiding_typing_input
        {
            Some(render_pointer_dot(
                self.settings.pointer_dot_style,
                pointer,
                scale,
                &self.dot_anim,
            ))
        } else {
            None
        };

        FrameOutput { cat: Some(cat), dot }
    }
}

/// Per-frame animation state for the yarn-ball pointer dot: rolling angle plus a
/// two-stage lag (fast "trail" for the thread root, slower "trail_lag" for the tip)
/// so the loose end whips behind the ball and sags when the cursor stops.
#[derive(Clone, Copy, Debug, Default)]
pub struct PointerDotAnim {
    prev_pointer: Option<Point>,
    /// Accumulated rolling rotation of the wound threads, radians (wrapped to [0, TAU)).
    pub roll_angle: f64,
    /// Fast-lag trail offset in points (points opposite to the cursor velocity).
    pub trail: Point,
    /// Slow-lag trail offset in points, used for the thread tip (the "dragged" feel).
    pub trail_lag: Point,
}

impl PointerDotAnim {
    const ROLL_RADIUS: f64 = 6.4;
    const TRAIL_TAU_FAST: f64 = 0.085;
    const TRAIL_TAU_SLOW: f64 = 0.24;
    const TRAIL_CAP: f64 = 6.5;
    const LAG_CAP: f64 = 10.5;

    /// Advances the animation with the latest pointer position and frame dt.
    pub fn update(&mut self, pointer: Point, dt: f64) {
        let dt = dt.clamp(0.0, 0.1);
        if let Some(prev) = self.prev_pointer {
            if dt > 1e-4 {
                let vx = (pointer.x - prev.x) / dt;
                let vy = (pointer.y - prev.y) / dt;
                // Rolling: horizontal travel (plus a dash of vertical) over the radius.
                let roll = (pointer.x - prev.x) + (pointer.y - prev.y) * 0.35;
                self.roll_angle = (self.roll_angle + roll / Self::ROLL_RADIUS)
                    .rem_euclid(std::f64::consts::TAU);
                // Trail target points opposite to the velocity, with gravity sag at rest.
                let k = 0.020;
                let mut tx = -vx * k;
                let mut ty = -vy * k;
                let mag = (tx * tx + ty * ty).sqrt();
                if mag > Self::TRAIL_CAP {
                    tx *= Self::TRAIL_CAP / mag;
                    ty *= Self::TRAIL_CAP / mag;
                }
                if mag < 0.35 {
                    ty -= 1.1; // idle sag
                }
                let a_fast = 1.0 - (-dt / Self::TRAIL_TAU_FAST).exp();
                let a_slow = 1.0 - (-dt / Self::TRAIL_TAU_SLOW).exp();
                self.trail.x += (tx - self.trail.x) * a_fast;
                self.trail.y += (ty - self.trail.y) * a_fast;
                let lag_cap = Self::LAG_CAP;
                let lmag = (self.trail.x * self.trail.x + self.trail.y * self.trail.y).sqrt();
                let (lx, ly) = if lmag > 1e-6 {
                    let scaled = (lmag * 1.6).min(lag_cap);
                    (self.trail.x / lmag * scaled, self.trail.y / lmag * scaled)
                } else {
                    (0.0, -0.6)
                };
                self.trail_lag.x += (lx - self.trail_lag.x) * a_slow;
                self.trail_lag.y += (ly - self.trail_lag.y) * a_slow;
            }
        }
        self.prev_pointer = Some(pointer);
    }
}

/// Renders the pointer dot sprite (`PointerDotView.draw` port) centered on `center`
/// (logical). The laser halo radial gradient is approximated with concentric alpha rings.
fn render_pointer_dot(
    style: PointerDotStyle,
    center: Point,
    scale: f64,
    anim: &PointerDotAnim,
) -> FrameImage {
    let size = DOT_WINDOW_SIZE;
    let dev = (size * scale).ceil().max(1.0) as u32;
    let mut canvas = CatCanvas::new(dev, dev);
    canvas.clear();
    canvas.scale(scale, scale);
    canvas.translate(0.0, size);
    canvas.scale(1.0, -1.0);

    let c = Point::new(size * 0.5, size * 0.5); // center in Y-up user space

    match style {
        PointerDotStyle::Off => {}
        PointerDotStyle::Classic => {
            // Crisp #050505 circle with bright white rim + subtle drop shadow.
            let r = 5.4;
            canvas.set_fill_color(Color::rgba(0.0, 0.0, 0.0, 0.14));
            canvas.fill_ellipse(Rect::new(
                c.x - r - 2.4,
                c.y - r - 3.2,
                (r + 2.4) * 2.0,
                (r + 2.4) * 2.0,
            ));
            let dot = Rect::new(c.x - r, c.y - r, r * 2.0, r * 2.0);
            canvas.set_fill_color(Color::rgba(0.02, 0.02, 0.02, 0.98));
            canvas.set_stroke_color(Color::rgba(1.0, 1.0, 1.0, 0.98));
            canvas.set_line_width(2.6);
            canvas.fill_ellipse(dot);
            canvas.begin_path();
            canvas.add_ellipse(dot.mid_x(), dot.mid_y(), dot.width * 0.5, dot.height * 0.5);
            canvas.stroke_path();
        }
        PointerDotStyle::Yarn => {
            // A little ball of yarn the cat chases. Port extension (not in the Swift
            // original): the coral ball's wound threads ROLL with the cursor travel, and
            // the loose end is DRAGGED behind the ball via a two-stage lag (see
            // PointerDotAnim). Shadow and white rim stay rotation-invariant.
            let r = 6.4;
            let bcx = c.x - 1.2;
            let bcy = c.y + 2.6;

            // Soft drop shadow, same treatment as the classic dot.
            canvas.set_fill_color(Color::rgba(0.0, 0.0, 0.0, 0.12));
            canvas.fill_ellipse(Rect::new(
                bcx - r - 1.6,
                bcy - r - 3.2,
                (r + 1.6) * 2.0,
                (r + 1.6) * 2.0,
            ));

            // Ball body.
            canvas.set_fill_color(Color::hex(0xE2575E, 1.0));
            canvas.fill_ellipse(Rect::new(bcx - r, bcy - r, r * 2.0, r * 2.0));

            // Wound threads, clipped to the ball and rotated by the rolling angle.
            canvas.save();
            canvas.begin_path();
            canvas.add_ellipse(bcx, bcy, r, r);
            canvas.clip();
            canvas.translate(bcx, bcy);
            canvas.rotate(anim.roll_angle);
            canvas.translate(-bcx, -bcy);

            canvas.set_line_cap(LineCap::Round);
            // Shallow wraps across the ball (alternating curvature = wound look).
            let wraps: [(f64, f64, bool); 3] = [(-2.9, 3.2, false), (0.6, 3.8, true), (3.9, 2.8, false)];
            for (dy, bulge, flip) in wraps {
                canvas.set_stroke_color(Color::hex(0xA83C44, 0.92));
                canvas.set_line_width(1.15);
                canvas.begin_path();
                canvas.move_to(bcx - r, bcy + dy);
                let cy = if flip { bcy + dy - bulge } else { bcy + dy + bulge };
                canvas.quad_to(bcx, cy, bcx + r, bcy + dy - 0.9);
                canvas.stroke_path();

                canvas.set_stroke_color(Color::hex(0xF2909A, 0.75));
                canvas.set_line_width(0.8);
                canvas.begin_path();
                canvas.move_to(bcx - r, bcy + dy + 1.1);
                let cy2 = if flip { bcy + dy + 1.1 - bulge * 0.8 } else { bcy + dy + 1.1 + bulge * 0.8 };
                canvas.quad_to(bcx, cy2, bcx + r, bcy + dy + 0.2);
                canvas.stroke_path();
            }
            // Two steeper crossing threads near the top to break the parallel look.
            for (sx, ex) in [(-4.6_f64, 3.6_f64), (-3.0, 4.4)] {
                canvas.set_stroke_color(Color::hex(0xB8434B, 0.85));
                canvas.set_line_width(1.0);
                canvas.begin_path();
                canvas.move_to(bcx + sx, bcy - r);
                canvas.quad_to(bcx + sx + 5.2, bcy + 1.5, bcx + ex, bcy + r);
                canvas.stroke_path();
            }
            canvas.restore();

            // White die-cut rim, consistent with the cat sticker aesthetic.
            canvas.set_stroke_color(Color::rgba(1.0, 1.0, 1.0, 0.92));
            canvas.set_line_width(1.15);
            canvas.begin_path();
            canvas.add_ellipse(bcx, bcy, r, r);
            canvas.stroke_path();

            // Loose end: root anchored on the rim toward the fast trail direction,
            // tip driven by the slower lag so it whips behind and sags at rest.
            let (mut tdx, mut tdy) = (anim.trail.x, anim.trail.y);
            let tmag = (tdx * tdx + tdy * tdy).sqrt();
            if tmag > 1e-6 {
                tdx /= tmag;
                tdy /= tmag;
            } else {
                tdx = 0.0;
                tdy = -1.0;
            }
            let root_x = bcx + tdx * (r - 0.8);
            let root_y = bcy + tdy * (r - 0.8);

            let (lx, ly) = (anim.trail_lag.x, anim.trail_lag.y);
            let lmag = (lx * lx + ly * ly).sqrt();
            let (nx, ny) = if lmag > 1e-6 { (lx / lmag, ly / lmag) } else { (0.0, -1.0) };
            let tip_dist = (r + 1.6 + lmag).min(16.0);
            let tip_x = bcx + nx * tip_dist;
            let tip_y = bcy + ny * tip_dist;

            // Whip bend: push the control point perpendicular to the root→tip chord.
            let mid_x = (root_x + tip_x) * 0.5;
            let mid_y = (root_y + tip_y) * 0.5;
            let (px, py) = (-(tip_y - root_y), tip_x - root_x);
            let plen = (px * px + py * py).sqrt().max(1e-6);
            let bend = (lmag * 0.18).min(2.0);
            let ctrl_x = mid_x + px / plen * bend;
            let ctrl_y = mid_y + py / plen * bend;

            canvas.set_stroke_color(Color::hex(0xD6535B, 1.0));
            canvas.set_line_width(1.3);
            canvas.begin_path();
            canvas.move_to(root_x, root_y);
            canvas.quad_to(ctrl_x, ctrl_y, tip_x, tip_y);
            canvas.stroke_path();

            // Tiny curl at the tip so the loose end reads as yarn, not a wire.
            canvas.set_line_width(0.9);
            canvas.begin_path();
            canvas.add_ellipse(tip_x, tip_y, 1.0, 1.0);
            canvas.stroke_path();
        }
        PointerDotStyle::Laser => {
            // Glowing red laser dot: radial-gradient halo (approximated with rings),
            // red core with white rim, tiny specular highlight.
            let halo_inner = 2.0;
            let halo_outer = 14.5;
            let rings = 24;
            for i in 0..rings {
                // Paint from outside in; alpha rises toward the center.
                let t = i as f64 / (rings - 1) as f64; // 0 = outermost
                let r = halo_outer + (halo_inner - halo_outer) * t;
                let alpha = 0.52 * t;
                canvas.set_fill_color(Color::rgba(0.98, 0.22, 0.22, alpha as f32));
                canvas.begin_path();
                canvas.add_ellipse(c.x, c.y, r, r);
                canvas.fill_path();
            }
            let r = 5.0;
            let dot = Rect::new(c.x - r, c.y - r, r * 2.0, r * 2.0);
            canvas.set_fill_color(Color::rgba(0.96, 0.19, 0.22, 1.0));
            canvas.set_stroke_color(Color::rgba(1.0, 1.0, 1.0, 0.95));
            canvas.set_line_width(2.0);
            canvas.fill_ellipse(dot);
            canvas.begin_path();
            canvas.add_ellipse(dot.mid_x(), dot.mid_y(), dot.width * 0.5, dot.height * 0.5);
            canvas.stroke_path();

            let cr = 1.9;
            canvas.set_fill_color(Color::rgba(1.0, 0.92, 0.92, 0.95));
            canvas.fill_ellipse(Rect::new(c.x - cr, c.y - cr, cr * 2.0, cr * 2.0));
        }
    }

    let pixmap = canvas.into_pixmap();
    FrameImage {
        width: dev,
        height: dev,
        pixels: pixmap.data().to_vec(),
        logical_center: center,
        logical_size: size,
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn has_visible_pixel(frame: &FrameImage) -> bool {
        frame.pixels.chunks_exact(4).any(|px| px[3] > 0)
    }

    #[test]
    fn yarn_dot_renders_visible_pixels() {
        let frame = render_pointer_dot(
            PointerDotStyle::Yarn,
            Point::new(500.0, 300.0),
            1.0,
            &PointerDotAnim::default(),
        );
        assert_eq!(frame.width, DOT_WINDOW_SIZE as u32);
        assert_eq!(frame.height, DOT_WINDOW_SIZE as u32);
        assert!(has_visible_pixel(&frame), "yarn dot should draw something");
        // The ball should be coral-red: some pixel must have r > b noticeably.
        assert!(frame
            .pixels
            .chunks_exact(4)
            .any(|px| px[3] > 128 && px[0] as i32 > px[2] as i32 + 20));
    }

    #[test]
    fn yarn_rolls_with_horizontal_travel() {
        let mut anim = PointerDotAnim::default();
        anim.update(Point::new(100.0, 100.0), 0.016);
        let before = anim.roll_angle;
        anim.update(Point::new(110.0, 100.0), 0.016); // 10 pt to the right
        assert!(anim.roll_angle > before, "moving right should roll forward");
        // 10 pt / 6.4 radius ≈ 1.56 rad
        let delta = anim.roll_angle - before;
        assert!((delta - 10.0 / 6.4).abs() < 1e-6);
        let before_left = anim.roll_angle;
        anim.update(Point::new(90.0, 100.0), 0.016); // 20 pt back to the left
        assert!(anim.roll_angle != before_left, "moving left should change the angle");
    }

    #[test]
    fn yarn_thread_trails_behind_motion_and_sags_at_rest() {
        let mut anim = PointerDotAnim::default();
        // Move right quickly for a few frames: the trail must point LEFT (negative x).
        let mut x = 100.0;
        for _ in 0..8 {
            x += 25.0;
            anim.update(Point::new(x, 100.0), 0.016);
        }
        assert!(anim.trail.x < -1.0, "trail should lag opposite to motion, got {:?}", anim.trail);
        assert!(anim.trail_lag.x < -1.0, "slow lag should also trail behind");
        // Now hold still: both offsets relax and sag downward.
        for _ in 0..40 {
            anim.update(Point::new(x, 100.0), 0.016);
        }
        assert!(anim.trail.x.abs() < 0.5, "trail should relax when idle");
        assert!(anim.trail.y < -0.3, "thread should sag downward at rest, got {:?}", anim.trail);
    }

    #[test]
    fn classic_and_laser_dots_render() {
        for style in [PointerDotStyle::Classic, PointerDotStyle::Laser] {
            let frame = render_pointer_dot(style, Point::ZERO, 2.0, &PointerDotAnim::default());
            assert_eq!(frame.width, (DOT_WINDOW_SIZE * 2.0) as u32);
            assert!(has_visible_pixel(&frame), "{style:?} should draw something");
        }
        let off = render_pointer_dot(
            PointerDotStyle::Off,
            Point::ZERO,
            1.0,
            &PointerDotAnim::default(),
        );
        assert!(!has_visible_pixel(&off), "off style must be fully transparent");
    }
}
