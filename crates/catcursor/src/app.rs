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

use catcore::canvas::{CatCanvas, Color};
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
        App { settings, state_machine, sound, last_settings_generation }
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
        let dot = if self.settings.pointer_dot_style != PointerDotStyle::Off
            && self.settings.follow_mode.follows_cursor()
            && !snapshot.is_avoiding_typing_input
        {
            Some(render_pointer_dot(self.settings.pointer_dot_style, pointer, scale))
        } else {
            None
        };

        FrameOutput { cat: Some(cat), dot }
    }
}

/// Renders the pointer dot sprite (`PointerDotView.draw` port) centered on `center`
/// (logical). The laser halo radial gradient is approximated with concentric alpha rings.
fn render_pointer_dot(style: PointerDotStyle, center: Point, scale: f64) -> FrameImage {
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

