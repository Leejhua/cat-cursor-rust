//! Port of `CatCursorCore/Core/CatStateMachine.swift` — the real-time behavior state machine.
//!
//! Translates desktop cursor events, drags, teasing/shakes, scroll physics, system volume,
//! and idle durations into smooth 17-clip animations and sound cues.
//!
//! Mapping notes (see PORTING.md):
//! - Swift `final class CatStateMachine` → struct with `&mut self` methods;
//!   `public private(set)` properties → `pub` fields documented read-only by convention;
//!   computed properties → methods.
//! - Types nested inside the Swift class → module-private items (Rust has no nested types).
//! - `CGPoint`/`CGRect`/`CGFloat` → [`Point`]/[`Rect`]/`f64`; labeled tuples `(x:z:)` → the
//!   module-private [`GroundPoint`] struct; `CGVector` → `(f64, f64)` pairs.
//! - Swift default arguments → explicit parameters at call sites, plus `*_default` convenience
//!   functions where the Swift default value is used repeatedly.
//! - Swift `Array.removeAll(keepingCapacity: true)` → `Vec::clear()` (keeps capacity);
//!   `let emitted = pendingCues; pendingCues.removeAll(keepingCapacity: true)` →
//!   `mem::replace` with a fresh `Vec::with_capacity` so the buffer is reused like Swift.
//! - Where Swift holds a class reference to `cornerEnvironment` across `&mut self` calls, the
//!   Rust port takes the environment out of `self` (`Option::take`) for the duration of the
//!   call and restores it unchanged afterwards; no code path mutates it while it is taken.
//! - Swift `min(max(v, lo), hi)` → the module-private [`clamp`] helper built on
//!   `f64::max`/`f64::min`, which (like Swift's `FloatingPoint.max`/`min`) ignore NaN operands.
//! - Swift guard conditions that must also fail on NaN (e.g. `guard dist > 1.5 else`) are
//!   written as negated comparisons (`if !(dist > 1.5)`) exactly like the Swift guard.

use std::cmp::Ordering;

use crate::animations::CatAnimations;
use crate::corner_play::{
    CornerActivityKind, CornerActivityScheduler, CornerEnvironment, CornerPRNG, CornerPlayGeometry,
    DockOrientation,
};
use crate::geom::{Point, Rect};
use crate::pose::{CatPose, LegTarget, DEG};
use crate::skeleton::{CatProjection, CatRigSpec};
use crate::typing_avoidance::{TypingAvoidanceGeometry, TypingAvoidanceZone};
use crate::types::{CatClip, CatSoundCue, CursorFollowMode, Vec3};

/// Swift `min(max(v, lo), hi)`. `f64::max`/`min` ignore NaN operands exactly like Swift's
/// `FloatingPoint.max`/`min`, so NaN behavior matches the original.
#[inline(always)]
fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    v.max(lo).min(hi)
}

// MARK: - Configuration & Frame Snapshot

/// Configuration knobs passed into [`CatStateMachine`] from `AppSettings`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CatBehaviorConfig {
    pub react_to_volume: bool,
    pub react_to_shake: bool,
    pub react_to_scroll: bool,
    pub idle_sleep_enabled: bool,
    pub avoid_typing_input: bool,
    pub corner_play_enabled: bool,
}

impl CatBehaviorConfig {
    /// Swift memberwise init; every argument defaults to `true` in Swift — see [`Default`].
    pub fn new(
        react_to_volume: bool,
        react_to_shake: bool,
        react_to_scroll: bool,
        idle_sleep_enabled: bool,
        avoid_typing_input: bool,
        corner_play_enabled: bool,
    ) -> CatBehaviorConfig {
        CatBehaviorConfig {
            react_to_volume,
            react_to_shake,
            react_to_scroll,
            idle_sleep_enabled,
            avoid_typing_input,
            corner_play_enabled,
        }
    }
}

impl Default for CatBehaviorConfig {
    /// Swift `CatBehaviorConfig()` — all knobs default to `true`.
    fn default() -> Self {
        CatBehaviorConfig::new(true, true, true, true, true, true)
    }
}

/// Output snapshot produced each tick for the renderer and overlay window.
#[derive(Clone, Debug)]
pub struct CatFrameSnapshot {
    pub position: Point,
    pub yaw: f64,
    pub clip: CatClip,
    pub progress: f64,
    pub pose: CatPose,
    pub sound_cues: Vec<CatSoundCue>,
    /// One-frame pulse emitted when fast wide-range shaking in `.cornerRest` completes
    /// head-tracking and requests activating cursor-following mode.
    pub did_activate_follow_from_corner: bool,
    /// True while the cat is actively holding a safe refuge outside a focused typing input box.
    pub is_avoiding_typing_input: bool,
    /// Current autonomous corner activity while in `.cornerRest` mode.
    pub corner_activity: CornerActivityKind,
}

impl CatFrameSnapshot {
    /// Swift memberwise init; the last three arguments default to
    /// `false` / `false` / `.resting` in Swift and are explicit here.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        position: Point,
        yaw: f64,
        clip: CatClip,
        progress: f64,
        pose: CatPose,
        sound_cues: Vec<CatSoundCue>,
        did_activate_follow_from_corner: bool,
        is_avoiding_typing_input: bool,
        corner_activity: CornerActivityKind,
    ) -> CatFrameSnapshot {
        CatFrameSnapshot {
            position,
            yaw,
            clip,
            progress,
            pose,
            sound_cues,
            did_activate_follow_from_corner,
            is_avoiding_typing_input,
            corner_activity,
        }
    }
}

// MARK: - Private Nested Types (Swift types nested inside `CatStateMachine`)

#[derive(Clone, Copy, Debug)]
struct MotionSample {
    time: f64,
    position: Point,
    #[allow(dead_code)] // Recorded like the Swift original; never read back by the analyzers.
    speed: f64,
}

#[derive(Clone, Copy, Debug)]
struct MotionWindowStats {
    reversals: i32,
    total_path: f64,
    avg_speed: f64,
    osc_span: f64,
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
}

#[derive(Clone, Copy, Debug)]
struct PendingClick {
    clip: CatClip,
    tap_intensity: f32,
    elapsed: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum PerchState {
    None,
    Dwell(f64),
    WalkingToPerch,
    Settled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RollStage {
    Inactive,
    Rolling,
    Settling,
    Uncurling,
}

#[derive(Clone, Copy, Debug)]
struct JumpMotion {
    start_pos: Point,
    end_pos: Point,
    duration: f64,
    peak_height: f64,
    mirror_lead: bool,
    start_progress: f64,
    end_progress: f64,
    elapsed: f64,
}

#[derive(Clone, Copy, Debug)]
enum DockPerchAction {
    QuickBounce { facing_yaw: f64 },
    LookAround { facing_yaw: f64 },
    SitProudly { facing_yaw: f64 },
    PawSwat { clip: CatClip, fired: bool, facing_yaw: f64 },
}

#[derive(Clone, Copy, Debug)]
enum DockHopStage {
    ApproachingLaunch { launch_pos: Point, icon_index: i32 },
    Aiming {
        dest_pos: Point,
        target_icon_index: Option<i32>,
        is_return: bool,
        elapsed: f64,
        quick_chain: bool,
    },
    Hopping {
        jump: JumpMotion,
        target_icon_index: i32,
        quick_chain_next: bool,
    },
    PerchedOnIcon {
        icon_index: i32,
        elapsed: f64,
        dwell_duration: f64,
        action: DockPerchAction,
        quick_streak: i32,
    },
    ReturningJump {
        jump: JumpMotion,
    },
}

#[derive(Clone, Debug)]
enum CornerPlayState {
    Resting,
    DockHopping {
        sequence: Vec<i32>,
        sequence_pos: usize,
        stage: DockHopStage,
    },
}

impl CornerPlayState {
    /// Swift `CornerPlayState.kind`.
    fn kind(&self) -> CornerActivityKind {
        match self {
            CornerPlayState::Resting => CornerActivityKind::Resting,
            CornerPlayState::DockHopping { .. } => CornerActivityKind::DockHopping,
        }
    }
}

/// Result of advancing the Dock-hopping stage machine for one frame (see
/// [`CatStateMachine::advance_corner_activity`]).
enum DockHopAdvance {
    /// Assign this new state to `corner_play_state`.
    State(CornerPlayState),
    /// `finishCornerActivity()` was called; `corner_play_state` is already `.resting`.
    Finished,
}

#[derive(Clone, Copy, Debug)]
struct FootStep {
    u: f64,
    dur: f64,
    start_x: f64,
    start_z: f64,
    target_x: Option<f64>,
    target_z: Option<f64>,
    lift_height: f64,
}

#[derive(Clone, Copy, Debug)]
struct FootTrack {
    x: f64,
    z: f64,
    y: f64,
    rx: f64,
    rz: f64,
    h: f64,
    step: Option<FootStep>,
    down: bool,
    bx: f64,
    bz: f64,
    curl: f64,
}

impl FootTrack {
    /// Swift `FootTrack(x:z:y:)` memberwise init — all other fields take their
    /// declaration defaults (`y` is passed explicitly at the only call site).
    fn new(x: f64, z: f64, y: f64) -> FootTrack {
        FootTrack {
            x,
            z,
            y,
            rx: 0.0,
            rz: 0.0,
            h: 0.0,
            step: None,
            down: true,
            bx: 0.0,
            bz: 0.0,
            curl: 0.0,
        }
    }
}

/// Swift `private enum FootID: Int, CaseIterable`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FootId {
    Fl = 0,
    Fr = 1,
    Bl = 2,
    Br = 3,
}

impl FootId {
    /// Swift `FootID.allCases`.
    const ALL: [FootId; 4] = [FootId::Fl, FootId::Fr, FootId::Bl, FootId::Br];

    /// Swift `FootID.pair`.
    fn pair(self) -> FootId {
        match self {
            FootId::Fl => FootId::Fr,
            FootId::Fr => FootId::Fl,
            FootId::Bl => FootId::Br,
            FootId::Br => FootId::Bl,
        }
    }

    /// Swift `FootID.rawValue` used as an array index.
    #[inline(always)]
    fn index(self) -> usize {
        self as usize
    }
}

/// Swift labeled tuple `(x: Double, z: Double)` — a point on the 3D ground plane in rig units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct GroundPoint {
    x: f64,
    z: f64,
}

/// Swift nested `func legValue(_:in:)` inside `applyFootPinning`.
#[inline(always)]
fn leg_value(id: FootId, p: &CatPose) -> LegTarget {
    match id {
        FootId::Fl => p.leg_fl,
        FootId::Fr => p.leg_fr,
        FootId::Bl => p.leg_bl,
        FootId::Br => p.leg_br,
    }
}

/// Swift nested `func setLegValue(_:_:in:)` inside `applyFootPinning`.
#[inline(always)]
fn set_leg_value(id: FootId, value: LegTarget, p: &mut CatPose) {
    match id {
        FootId::Fl => p.leg_fl = value,
        FootId::Fr => p.leg_fr = value,
        FootId::Bl => p.leg_bl = value,
        FootId::Br => p.leg_br = value,
    }
}

// MARK: - CatStateMachine

/// Real-time behavioral brain translating desktop cursor events, drags, teasing/shakes,
/// scroll physics, system volume, and idle durations into smooth 17-clip animations and sound cues.
///
/// Swift `final class CatStateMachine: @unchecked Sendable` → Rust struct (auto-`Send`).
/// Fields marked "read-only by convention" mirror Swift `public private(set)`.
#[derive(Debug)]
pub struct CatStateMachine {
    /// Cat render-box center in macOS screen coordinates. Read-only by convention.
    pub position: Point,
    /// Raw macOS pointer hotspot in screen coordinates. Read-only by convention.
    pub pointer_position: Point,
    /// Computed target body center after applying paw-hotspot alignment & follow-mode offset.
    /// Read-only by convention.
    pub target_position: Point,
    /// Desired resting body-center anchor when `followMode == .cornerRest`.
    /// Read-only by convention.
    pub corner_anchor: Point,
    /// Live screen & Dock geometry used for autonomous Dock hopping in `.cornerRest`.
    /// Read-only by convention.
    pub corner_environment: Option<CornerEnvironment>,
    /// Read-only by convention.
    pub yaw: f64,
    /// Read-only by convention.
    pub target_yaw: f64,
    /// Read-only by convention.
    pub current_clip: CatClip,
    /// Read-only by convention.
    pub clip_time: f64,
    /// Read-only by convention.
    pub idle_duration: f64,
    /// Read-only by convention.
    pub is_dragging: bool,
    /// True while the cat is planted in place turning its head left-right tracking an
    /// oscillating cursor. Read-only by convention.
    pub is_fascinated_tracking: bool,
    /// True during the explosive dash immediately after cursor teasing stops.
    /// Read-only by convention.
    pub is_pouncing: bool,
    /// True during the intermediate flat-lidded drowsy sitting phase right before lying down.
    /// Read-only by convention.
    pub is_drowsy_sitting: bool,
    /// True while the cat has stepped aside to avoid overlapping a focused typing input box.
    /// Read-only by convention.
    pub is_avoiding_typing_input: bool,
    /// Fast-attack / soft-release pointer velocity (`pt/s`) driving crisp Walk vs Run
    /// distinction. Read-only by convention.
    pub smoothed_pointer_speed: f64,
    /// Continuous 3D roll angle (radians) driven directly by scroll wheel / trackpad inertia.
    /// Read-only by convention.
    pub roll_angle: f64,
    /// Read-only by convention.
    pub roll_angular_velocity: f64,
    /// Smooth curl-in / uncurl-out envelope (`0` = standing, `1` = full 3D rolling ball).
    /// Read-only by convention.
    pub roll_curl: f64,
    /// Swift `public var config` (read-write).
    pub config: CatBehaviorConfig,

    follow_mode: CursorFollowMode,
    pixels_per_unit: f64,
    clock: f64,
    previous_pointer_position: Point,

    corner_phase_elapsed: f64,
    corner_cycle_index: i32,
    is_autonomous_corner_wake: bool,
    corner_recall_track_time: f64,
    corner_wave_center_x: f64,
    corner_wave_center_y: f64,
    corner_wave_half_span: f64,
    corner_wave_uses_vertical_axis: bool,
    pending_corner_recall_activation: bool,
    pending_corner_recall_pounce: bool,

    // Dock hopping play in `.cornerRest`
    corner_prng: CornerPRNG,
    corner_scheduler: CornerActivityScheduler,
    corner_play_state: CornerPlayState,
    corner_next_activity_delay: f64,
    corner_wants_nap: bool,
    is_manual_corner_activity: bool,
    active_jump_peak_height: f64,
    active_jump_mirrored: bool,
    last_jump_mirrored: bool,
    corner_dock_gaze_target: Option<Point>,

    // Typing input-box avoidance state
    typing_avoidance_zone: Option<TypingAvoidanceZone>,
    typing_avoidance_anchor: Option<Point>,
    typing_avoidance_pointer_anchor: Point,
    typing_avoidance_watching_yaw: f64,
    typing_avoidance_idle_clock: f64,

    previous_pose: CatPose,
    last_evaluated_pose: CatPose,
    blend_progress: f64,
    active_blend_duration: f64,

    active_one_shot: Option<CatClip>,
    is_system_busy: bool,
    is_running_mode: bool,
    run_momentum_hold: f64,
    run_bank_roll: f64,
    current_chase_speed: f64,

    // Canonical perch & idle lifecycle state (ported from `controller.js` Z/G/X)
    perch_state: PerchState,
    orbit_desired_yaw: f64,
    yaw_velocity: f64,
    yaw_turn_sign: f64,
    prev_ground_pos: Option<GroundPoint>,
    ground_velocity: GroundPoint,
    smoothed_ground_speed: f64,
    feet: [Option<FootTrack>; 4],
    last_foot_scale_ppu: f64,
    tail_turn_lag_x: f64,
    tail_turn_lag_v: f64,
    gaze_head_yaw: f64,
    gaze_eye_x: f64,
    gaze_eye_y: f64,
    gaze_weight: f64,
    sleep_anchor_pointer: Point,
    sit_anchor_pointer: Point,
    stand_up_antic_timer: f64,
    drowsy_sit_factor: f64,
    lie_down_eye_cap: Option<f64>,

    // Pending click-on-arrival lunge when clicking while cat is far behind cursor
    pending_click: Option<PendingClick>,

    // Fascinated laser head-tracking state
    fascinated_head_yaw: f64,
    fascinated_head_roll: f64,
    fascinated_still_timer: f64,
    fascinated_no_reverse_timer: f64,

    // Left-button drag tracking
    is_left_mouse_down: bool,
    left_down_pointer: Point,
    drag_speed: f64,

    // Physics-based 3-stage 3D scroll roll state
    roll_stage: RollStage,
    roll_landing_bounce: f64,
    last_scroll_was_precise: bool,
    scroll_idle_timer: f64,
    scroll_sound_cooldown: f64,

    // Oscillation / shake detection state
    motion_samples: Vec<MotionSample>,
    shake_cooldown: f64,
    volume_meow_cooldown: f64,
    pending_cues: Vec<CatSoundCue>,
}

impl CatStateMachine {
    /// Canonical resting facing angle (radians): matches `cat-cursor-xi.vercel.app` (`DA = -π/4`),
    /// perched upper-right of the dot facing down-left 3/4 toward both the dot and the viewer.
    pub const CANONICAL_REST_YAW: f64 = -std::f64::consts::FRAC_PI_4;

    /// Swift `init(initialPosition:config:followMode:pixelsPerUnit:cornerAnchor:cornerEnvironment:cornerSeed:)`.
    /// Rust has no default arguments — pass `Point::ZERO`, `CatBehaviorConfig::default()`,
    /// `CursorFollowMode::OnPointer`, `34.0`, `None`, `None`, `None` for the Swift defaults.
    pub fn new(
        initial_position: Point,
        config: CatBehaviorConfig,
        follow_mode: CursorFollowMode,
        pixels_per_unit: f64,
        corner_anchor: Option<Point>,
        corner_environment: Option<CornerEnvironment>,
        corner_seed: Option<u64>,
    ) -> CatStateMachine {
        let seed_val = corner_seed.unwrap_or_else(|| {
            // Swift: `UInt64(bitPattern: Int64(Date().timeIntervalSinceReferenceDate * 1_000_000.0))`.
            // `timeIntervalSinceReferenceDate` is seconds since 2001-01-01T00:00:00Z, which lies
            // 978_307_200 s after the Unix epoch.
            let unix_seconds = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs_f64())
                .unwrap_or(0.0);
            let reference_seconds = unix_seconds - 978_307_200.0;
            (reference_seconds * 1_000_000.0) as i64 as u64
        });
        let resolved_corner = corner_anchor.unwrap_or(initial_position);

        // Swift: in `.cornerRest` the cat starts on the anchor; otherwise the body center is
        // paw-hotspot-aligned to the initial pointer. `perchState`'s declaration default is
        // `.settled` and applies in both branches.
        let (position, target_position) = if follow_mode == CursorFollowMode::CornerRest {
            (resolved_corner, resolved_corner)
        } else {
            let aligned = Self::compute_aligned_body_center(
                initial_position,
                CatClip::Idle,
                Self::CANONICAL_REST_YAW,
                follow_mode,
                pixels_per_unit,
            );
            (aligned, aligned)
        };

        let mut machine = CatStateMachine {
            position,
            pointer_position: initial_position,
            target_position,
            corner_anchor: resolved_corner,
            corner_environment,
            yaw: Self::CANONICAL_REST_YAW,
            target_yaw: Self::CANONICAL_REST_YAW,
            current_clip: CatClip::Idle,
            clip_time: 0.0,
            idle_duration: 0.0,
            is_dragging: false,
            is_fascinated_tracking: false,
            is_pouncing: false,
            is_drowsy_sitting: false,
            is_avoiding_typing_input: false,
            smoothed_pointer_speed: 0.0,
            roll_angle: 0.0,
            roll_angular_velocity: 0.0,
            roll_curl: 0.0,
            config,
            follow_mode,
            pixels_per_unit,
            clock: 0.0,
            previous_pointer_position: initial_position,
            corner_phase_elapsed: 0.0,
            corner_cycle_index: 0,
            is_autonomous_corner_wake: false,
            corner_recall_track_time: 0.0,
            corner_wave_center_x: 0.0,
            corner_wave_center_y: 0.0,
            corner_wave_half_span: 120.0,
            corner_wave_uses_vertical_axis: false,
            pending_corner_recall_activation: false,
            pending_corner_recall_pounce: false,
            corner_prng: CornerPRNG::new(seed_val),
            corner_scheduler: CornerActivityScheduler::new(),
            corner_play_state: CornerPlayState::Resting,
            corner_next_activity_delay: 3.8,
            corner_wants_nap: false,
            is_manual_corner_activity: false,
            active_jump_peak_height: 46.0,
            active_jump_mirrored: false,
            last_jump_mirrored: false,
            corner_dock_gaze_target: None,
            typing_avoidance_zone: None,
            typing_avoidance_anchor: None,
            typing_avoidance_pointer_anchor: Point::ZERO,
            typing_avoidance_watching_yaw: Self::CANONICAL_REST_YAW,
            typing_avoidance_idle_clock: 0.0,
            previous_pose: CatPose::neutral_standing(),
            last_evaluated_pose: CatPose::neutral_standing(),
            blend_progress: 1.0,
            active_blend_duration: 0.10,
            active_one_shot: None,
            is_system_busy: false,
            is_running_mode: false,
            run_momentum_hold: 0.0,
            run_bank_roll: 0.0,
            current_chase_speed: 0.0,
            perch_state: PerchState::Settled,
            orbit_desired_yaw: Self::CANONICAL_REST_YAW,
            yaw_velocity: 0.0,
            yaw_turn_sign: 0.0,
            prev_ground_pos: None,
            ground_velocity: GroundPoint::default(),
            smoothed_ground_speed: 0.0,
            feet: [None, None, None, None],
            // Swift sets `lastFootScalePPU = pixelsPerUnit` explicitly in init.
            last_foot_scale_ppu: pixels_per_unit,
            tail_turn_lag_x: 0.0,
            tail_turn_lag_v: 0.0,
            gaze_head_yaw: 0.0,
            gaze_eye_x: 0.0,
            gaze_eye_y: 0.0,
            gaze_weight: 1.0,
            sleep_anchor_pointer: initial_position,
            sit_anchor_pointer: initial_position,
            stand_up_antic_timer: 0.0,
            drowsy_sit_factor: 0.0,
            lie_down_eye_cap: None,
            pending_click: None,
            fascinated_head_yaw: 0.0,
            fascinated_head_roll: 0.0,
            fascinated_still_timer: 0.0,
            fascinated_no_reverse_timer: 0.0,
            is_left_mouse_down: false,
            left_down_pointer: Point::ZERO,
            drag_speed: 0.0,
            roll_stage: RollStage::Inactive,
            roll_landing_bounce: 0.0,
            last_scroll_was_precise: false,
            scroll_idle_timer: 0.0,
            scroll_sound_cooldown: 0.0,
            motion_samples: Vec::new(),
            shake_cooldown: 0.0,
            volume_meow_cooldown: 0.0,
            pending_cues: Vec::new(),
        };
        machine.prev_ground_pos = Some(machine.screen_pos_to_ground_rig(machine.position));
        machine
    }

    // MARK: - External Event Inputs

    /// Updates the raw macOS pointer position along with current cursor mode, render scale,
    /// and optional bottom-right corner anchor used in `.cornerRest` mode.
    ///
    /// Swift default arguments `followMode = .onPointer`, `pixelsPerUnit = 34.0`,
    /// `cornerAnchor = nil` are explicit parameters here.
    pub fn update_pointer(
        &mut self,
        pointer: Point,
        follow_mode: CursorFollowMode,
        pixels_per_unit: f64,
        corner_anchor: Option<Point>,
    ) {
        let previous_mode = self.follow_mode;
        self.pointer_position = pointer;
        self.follow_mode = follow_mode;
        self.pixels_per_unit = pixels_per_unit;
        if let Some(corner_anchor) = corner_anchor {
            self.corner_anchor = corner_anchor;
        }
        if previous_mode != follow_mode {
            self.handle_follow_mode_transition(previous_mode, follow_mode);
        }
    }

    /// Updates the desktop & Dock layout used for autonomous Dock hopping in `.cornerRest`.
    pub fn update_corner_environment(&mut self, environment: Option<CornerEnvironment>) {
        self.corner_environment = environment;
    }

    /// Manually launches a specific corner-rest activity (e.g. from the Menu Bar quick-play
    /// buttons). Returns `true` if the requested activity started; falls back to an in-place
    /// playful jump when `.dockHopping` is requested without a visible Dock.
    pub fn trigger_corner_activity(&mut self, kind: CornerActivityKind) -> bool {
        if !self.is_corner_rest_mode() {
            return false;
        }
        self.clear_typing_avoidance();
        self.is_fascinated_tracking = false;
        self.is_pouncing = false;
        self.is_autonomous_corner_wake = false;
        self.corner_recall_track_time = 0.0;
        self.pending_corner_recall_activation = false;
        self.pending_corner_recall_pounce = false;
        self.is_drowsy_sitting = false;
        self.drowsy_sit_factor = 0.0;
        self.corner_wants_nap = false;
        self.active_one_shot = None;
        self.stop_roll_immediately();

        if kind == CornerActivityKind::Resting {
            self.cancel_corner_activity();
            return true;
        }

        let started = self.start_corner_activity(kind, true);
        if !started && kind == CornerActivityKind::DockHopping {
            // Dock is hidden/unavailable: offer a cute in-place hop as immediate feedback
            self.active_jump_peak_height = 44.0;
            self.trigger_one_shot(CatClip::Jump, true, 0.06, 0.0);
        }
        started
    }

    /// Convenience alias keeping compatibility with simpler callers/tests.
    pub fn update_pointer_target(&mut self, new_target: Point) {
        let follow_mode = self.follow_mode;
        let pixels_per_unit = self.pixels_per_unit;
        let corner_anchor = self.corner_anchor;
        self.update_pointer(new_target, follow_mode, pixels_per_unit, Some(corner_anchor));
    }

    /// Swift default argument `at: CGPoint? = nil` → pass `None`.
    pub fn handle_left_click(&mut self, point: Option<Point>) {
        if let Some(point) = point {
            self.pointer_position = point;
        }
        self.clear_typing_avoidance();
        if self.is_corner_rest_mode() {
            if self.is_pointer_near_corner_cat(self.pointer_position) {
                self.trigger_corner_in_place_tap(CatClip::LeftPaw, 0.72);
            }
            return;
        }
        self.is_left_mouse_down = true;
        self.left_down_pointer = self.pointer_position;
        self.is_dragging = false;
        self.trigger_click_action(CatClip::LeftPaw, 0.72);
    }

    pub fn handle_left_drag(&mut self, point: Point) {
        self.pointer_position = point;
        self.clear_typing_avoidance();
        if self.is_corner_rest_mode() {
            return;
        }
        self.idle_duration = 0.0;
        self.is_drowsy_sitting = false;
        self.is_fascinated_tracking = false;
        self.is_pouncing = false;
        self.pending_click = None;
        self.perch_state = PerchState::None;

        if !self.is_left_mouse_down {
            self.is_left_mouse_down = true;
            self.left_down_pointer = point;
        }

        let drag_dist =
            (point.x - self.left_down_pointer.x).hypot(point.y - self.left_down_pointer.y);
        if !self.is_dragging && drag_dist >= 6.0 {
            self.is_dragging = true;
            self.active_one_shot = None;
            self.stop_roll_immediately();
            self.switch_clip(CatClip::Drag, 0.06, 0.0);
        }
    }

    pub fn handle_left_up(&mut self) {
        self.is_left_mouse_down = false;
        if self.is_dragging {
            self.is_dragging = false;
            self.drag_speed = 0.0;
            self.perch_state = PerchState::None;
            if self.current_clip == CatClip::Drag {
                self.switch_clip_default(CatClip::Idle);
            }
        }
    }

    pub fn handle_right_click(&mut self) {
        self.clear_typing_avoidance();
        if self.is_corner_rest_mode() {
            if self.is_pointer_near_corner_cat(self.pointer_position) {
                self.trigger_corner_in_place_tap(CatClip::RightPaw, 0.88);
            }
            return;
        }
        self.trigger_click_action(CatClip::RightPaw, 0.88);
    }

    pub fn handle_middle_click(&mut self) {
        self.clear_typing_avoidance();
        if self.is_corner_rest_mode() {
            if self.is_pointer_near_corner_cat(self.pointer_position) {
                self.trigger_corner_in_place_tap(CatClip::BothPaws, 1.0);
            }
            return;
        }
        self.trigger_click_action(CatClip::BothPaws, 1.0);
    }

    /// Reports a focused typing input-box or caret exclusion zone so the cat politely steps
    /// aside instead of covering what the user is typing.
    pub fn handle_typing_avoidance(&mut self, zone: TypingAvoidanceZone) {
        if !self.config.avoid_typing_input {
            self.clear_typing_avoidance();
            return;
        }
        if self.is_dragging {
            return;
        }

        self.typing_avoidance_zone = Some(zone);
        self.typing_avoidance_pointer_anchor = self.pointer_position;
        self.typing_avoidance_idle_clock = 0.0;

        let desired_normal: Point = if self.is_corner_rest_mode() {
            self.corner_anchor
        } else {
            self.canonical_perch_center(self.pointer_position)
        };

        let current_anchor = if self.is_avoiding_typing_input {
            self.typing_avoidance_anchor
        } else {
            None
        };
        let Some(safe_anchor) = TypingAvoidanceGeometry::compute_safe_avoidance_anchor(
            desired_normal,
            self.position,
            current_anchor,
            zone.exclusion_rect,
            zone.screen_visible_frame,
            self.pixels_per_unit,
        ) else {
            if self.is_avoiding_typing_input {
                self.clear_typing_avoidance();
            }
            return;
        };

        let anchor_changed = self.typing_avoidance_anchor.map_or(true, |a| {
            (a.x - safe_anchor.x).hypot(a.y - safe_anchor.y) > 2.0
        });

        let entering_avoidance = !self.is_avoiding_typing_input;
        self.typing_avoidance_anchor = Some(safe_anchor);
        self.typing_avoidance_watching_yaw =
            TypingAvoidanceGeometry::watching_yaw(safe_anchor, zone.focus_point);
        self.is_avoiding_typing_input = true;

        if entering_avoidance || anchor_changed {
            self.cancel_corner_activity();
            self.is_fascinated_tracking = false;
            self.is_pouncing = false;
            self.pending_click = None;
            self.is_autonomous_corner_wake = false;
            self.corner_recall_track_time = 0.0;
            self.pending_corner_recall_activation = false;
            self.pending_corner_recall_pounce = false;
            self.stop_roll_immediately();
            self.motion_samples.clear();

            let dist = (safe_anchor.x - self.position.x).hypot(safe_anchor.y - self.position.y);
            if dist > 4.5 {
                self.perch_state = PerchState::None;
                self.idle_duration = 0.0;
                self.corner_phase_elapsed = 0.0;
                self.is_drowsy_sitting = false;
                self.drowsy_sit_factor = 0.0;
                if self.current_clip == CatClip::Sleep
                    || self.current_clip == CatClip::LieDown
                    || self.active_one_shot.is_some()
                {
                    self.active_one_shot = None;
                }
                self.is_running_mode = dist >= 135.0;
                self.run_momentum_hold = if self.is_running_mode { 0.18 } else { 0.0 };
                let clip = if self.is_running_mode { CatClip::Run } else { CatClip::Walk };
                self.switch_clip(clip, 0.07, 0.0);
            } else if entering_avoidance {
                self.perch_state = PerchState::WalkingToPerch;
                self.orbit_desired_yaw = self.yaw;
                self.yaw_velocity = 0.0;
                self.idle_duration = 0.0;
                self.is_drowsy_sitting = false;
                self.drowsy_sit_factor = 0.0;
                if self.current_clip == CatClip::Sleep
                    || self.current_clip == CatClip::LieDown
                    || self.active_one_shot == Some(CatClip::WakeUp)
                {
                    self.active_one_shot = None;
                    self.switch_clip(CatClip::Idle, 0.08, 0.0);
                }
            }
        }
    }

    /// Exits active typing avoidance so the cat smoothly resumes normal cursor following or
    /// corner resting.
    pub fn clear_typing_avoidance(&mut self) {
        let was_avoiding = self.is_avoiding_typing_input;
        self.is_avoiding_typing_input = false;
        self.typing_avoidance_zone = None;
        self.typing_avoidance_anchor = None;
        self.typing_avoidance_idle_clock = 0.0;
        if !was_avoiding {
            return;
        }

        self.perch_state = PerchState::None;
        self.idle_duration = 0.0;
        self.corner_phase_elapsed = 0.0;
        self.is_drowsy_sitting = false;
        self.drowsy_sit_factor = 0.0;
        if self.current_clip == CatClip::Sleep
            || self.current_clip == CatClip::LieDown
            || self.active_one_shot == Some(CatClip::WakeUp)
        {
            self.active_one_shot = None;
            self.switch_clip(CatClip::Idle, 0.08, 0.0);
        }
    }

    /// Feeds macOS trackpad (precise pixel) or stepped mouse-wheel deltas into smooth
    /// 3-stage 3D rolling. Swift default arguments `isPrecise = false`, `isMomentum = false`
    /// are explicit parameters here.
    pub fn handle_scroll(&mut self, delta_x: f64, delta_y: f64, is_precise: bool, is_momentum: bool) {
        if self.is_corner_rest_mode() {
            return;
        }
        if !self.config.react_to_scroll {
            return;
        }
        if self.is_dragging {
            return;
        }
        let primary = if delta_y.abs() >= delta_x.abs() { delta_y } else { delta_x };
        let mag = primary.abs();
        // Swift `guard mag > threshold else { return }` — negated so NaN fails like the guard.
        if !(mag > if is_precise { 0.45 } else { 0.08 }) {
            return;
        }

        self.clear_typing_avoidance();
        self.idle_duration = 0.0;
        self.is_drowsy_sitting = false;
        self.is_fascinated_tracking = false;
        self.is_pouncing = false;
        self.pending_click = None;
        self.perch_state = PerchState::None;
        self.scroll_idle_timer = 0.0;
        self.last_scroll_was_precise = is_precise;

        if !is_momentum {
            if primary > 0.0 {
                self.target_yaw = 0.0;
            } else {
                self.target_yaw = if self.yaw >= 0.0 { 1.12 } else { -1.12 };
            }
        }

        if is_precise {
            let delta_rad = primary * 0.054;
            self.roll_angle += delta_rad;
            let inst_vel = clamp(delta_rad * 60.0, -15.0, 15.0);
            self.roll_angular_velocity = self.roll_angular_velocity * 0.45 + inst_vel * 0.55;
        } else {
            let sign = if primary >= 0.0 { 1.0 } else { -1.0 };
            let step_impulse = sign * clamp(mag * 3.4, 6.8, 12.5);
            self.roll_angular_velocity =
                clamp(self.roll_angular_velocity * 0.45 + step_impulse, -15.5, 15.5);
        }

        if self.active_one_shot != Some(CatClip::SpinAndFall)
            && self.active_one_shot != Some(CatClip::Meow)
        {
            self.active_one_shot = None;
            if self.roll_stage == RollStage::Inactive {
                self.roll_stage = RollStage::Rolling;
                self.roll_curl = 0.0;
                self.roll_landing_bounce = 0.0;
                if !is_precise {
                    self.roll_angle = 0.0;
                }
                self.switch_clip_default(CatClip::Roll);
            } else {
                self.roll_stage = RollStage::Rolling;
                self.roll_landing_bounce = 0.0;
                if self.current_clip != CatClip::Roll {
                    self.switch_clip_default(CatClip::Roll);
                }
            }
        }

        if self.scroll_sound_cooldown <= 0.0 && !is_momentum {
            self.pending_cues.push(CatSoundCue::RollWhoosh);
            self.scroll_sound_cooldown = 0.55;
        }
    }

    pub fn handle_volume_change(&mut self, volume: f32, muted: bool) {
        if !self.config.react_to_volume {
            return;
        }
        if self.is_corner_rest_mode() && self.is_corner_activity_active() {
            self.cancel_corner_activity();
        }
        self.idle_duration = 0.0;
        self.corner_phase_elapsed = 0.0;
        self.is_autonomous_corner_wake = false;
        self.is_drowsy_sitting = false;
        self.is_fascinated_tracking = false;
        self.is_pouncing = false;
        self.pending_click = None;
        if self.volume_meow_cooldown <= 0.0 {
            self.stop_roll_immediately();
            if Self::shortest_angle_delta(self.yaw, 0.0).abs() > 1.7 {
                self.target_yaw = if self.yaw >= 0.0 { 0.45 } else { -0.45 };
            }
            self.trigger_one_shot_default(CatClip::Meow, true);
            let clamped = volume.max(0.0).min(1.0);
            let pitch: f32 = if muted { 0.76 } else { 0.82 + clamped * 0.46 };
            self.pending_cues.push(CatSoundCue::Meow { pitch });
            self.volume_meow_cooldown = 0.36;
        }
    }

    pub fn set_system_busy(&mut self, busy: bool) {
        self.is_system_busy = busy;
    }

    /// Manually triggers any clip (used by Menu Bar quick-action bar).
    pub fn trigger_manual_clip(&mut self, clip: CatClip) {
        let was_sitting = self.current_clip == CatClip::Sit;
        let prior_drowsy_factor = if was_sitting { self.drowsy_sit_factor } else { 0.0 };
        self.cancel_corner_activity();
        self.idle_duration = 0.0;
        self.corner_phase_elapsed = 0.0;
        self.is_autonomous_corner_wake = false;
        self.corner_recall_track_time = 0.0;
        self.pending_corner_recall_activation = false;
        self.pending_corner_recall_pounce = false;
        self.is_drowsy_sitting = false;
        self.drowsy_sit_factor = 0.0;
        self.is_dragging = false;
        self.is_fascinated_tracking = false;
        self.is_pouncing = false;
        self.pending_click = None;
        self.stop_roll_immediately();
        match clip {
            CatClip::Meow => {
                self.trigger_one_shot_default(CatClip::Meow, true);
                self.pending_cues.push(CatSoundCue::Meow { pitch: 1.05 });
            }
            CatClip::PurrAndTurn => {
                self.trigger_one_shot_default(CatClip::PurrAndTurn, true);
                self.pending_cues.push(CatSoundCue::Purr);
            }
            CatClip::SpinAndFall => {
                self.trigger_one_shot_default(CatClip::SpinAndFall, true);
                self.pending_cues.push(CatSoundCue::SpinDizzy);
            }
            CatClip::LeftPaw => {
                self.trigger_one_shot(CatClip::LeftPaw, true, 0.035, 0.0);
                self.pending_cues.push(CatSoundCue::PawTap { intensity: 0.75 });
            }
            CatClip::RightPaw => {
                self.trigger_one_shot(CatClip::RightPaw, true, 0.035, 0.0);
                self.pending_cues.push(CatSoundCue::PawTap { intensity: 0.85 });
            }
            CatClip::BothPaws => {
                self.trigger_one_shot(CatClip::BothPaws, true, 0.035, 0.0);
                self.pending_cues.push(CatSoundCue::PawTap { intensity: 1.0 });
            }
            CatClip::Stretch => {
                self.trigger_one_shot_default(CatClip::Stretch, true);
                self.pending_cues.push(CatSoundCue::WakeStretch);
            }
            CatClip::Jump => {
                self.active_jump_peak_height = 46.0;
                self.active_jump_mirrored = false;
                self.trigger_one_shot(CatClip::Jump, true, 0.06, 0.0);
            }
            CatClip::Roll => {
                self.roll_stage = RollStage::Rolling;
                self.roll_curl = 0.0;
                self.roll_landing_bounce = 0.0;
                self.scroll_idle_timer = 0.0;
                self.last_scroll_was_precise = false;
                self.roll_angle = 0.0;
                self.roll_angular_velocity = 10.5;
                self.active_one_shot = None;
                self.switch_clip_default(CatClip::Roll);
                self.pending_cues.push(CatSoundCue::RollWhoosh);
            }
            CatClip::LieDown => {
                self.enter_lie_down(was_sitting, prior_drowsy_factor);
            }
            CatClip::Sleep => {
                self.active_one_shot = None;
                self.perch_state = PerchState::Settled;
                self.idle_duration = if self.is_corner_rest_mode() { 0.0 } else { 5.0 };
                self.corner_phase_elapsed = 0.0;
                self.sleep_anchor_pointer = self.pointer_position;
                self.switch_clip_default(CatClip::Sleep);
            }
            CatClip::Loading => {
                self.active_one_shot = None;
                self.switch_clip_default(CatClip::Loading);
            }
            CatClip::Drag => {
                if self.is_corner_rest_mode() {
                    self.active_one_shot = None;
                    self.switch_clip_default(CatClip::Idle);
                } else {
                    self.is_dragging = true;
                    self.active_one_shot = None;
                    self.switch_clip_default(CatClip::Drag);
                }
            }
            _ => {
                self.active_one_shot = if clip.loops() { None } else { Some(clip) };
                self.switch_clip_default(clip);
            }
        }
    }
}

impl CatStateMachine {
    // MARK: - Per-Frame Tick

    pub fn tick(&mut self, raw_dt: f64) -> CatFrameSnapshot {
        let dt = clamp(raw_dt, 1.0 / 240.0, 0.05);
        self.clock += dt;
        self.shake_cooldown = (self.shake_cooldown - dt).max(0.0);
        self.volume_meow_cooldown = (self.volume_meow_cooldown - dt).max(0.0);
        self.scroll_sound_cooldown = (self.scroll_sound_cooldown - dt).max(0.0);
        self.run_momentum_hold = (self.run_momentum_hold - dt).max(0.0);
        self.stand_up_antic_timer = (self.stand_up_antic_timer - dt).max(0.0);
        if self.is_corner_rest_mode() {
            // If host did not switch followMode after a previous recall pulse, clear stale pounce state cleanly.
            self.pending_corner_recall_pounce = false;
            // If user turns off autonomous Dock play mid-activity, gently conclude autonomous roaming.
            if !self.config.corner_play_enabled
                && self.is_corner_activity_active()
                && !self.is_manual_corner_activity
            {
                self.cancel_corner_activity();
            }
        } else if self.is_corner_activity_active() {
            self.cancel_corner_activity();
        }
        self.corner_dock_gaze_target = None;

        // Exit typing avoidance immediately if toggle was disabled or user moved the mouse intentionally (>= 18pt).
        if self.is_avoiding_typing_input {
            self.typing_avoidance_idle_clock += dt;
            let typing_pointer_drift = (self.pointer_position.x
                - self.typing_avoidance_pointer_anchor.x)
                .hypot(self.pointer_position.y - self.typing_avoidance_pointer_anchor.y);
            if !self.config.avoid_typing_input || typing_pointer_drift >= 18.0 {
                self.clear_typing_avoidance();
            }
        }

        // 1. Measure RAW pointer displacement & velocity
        let raw_dx = self.pointer_position.x - self.previous_pointer_position.x;
        let raw_dy = self.pointer_position.y - self.previous_pointer_position.y;
        let raw_step_dist = raw_dx.hypot(raw_dy);
        let raw_pointer_speed = raw_step_dist / dt;
        self.previous_pointer_position = self.pointer_position;

        // Asymmetric deadzones: sleeping ignores tiny <=8.5pt desk bumps; sitting ignores <=3pt micro-noise!
        let is_resting_asleep = (self.current_clip == CatClip::Sleep
            || self.current_clip == CatClip::LieDown)
            && self.active_one_shot.is_none()
            && !self.is_dragging
            && self.roll_stage == RollStage::Inactive;
        let sleep_drift = (self.pointer_position.x - self.sleep_anchor_pointer.x)
            .hypot(self.pointer_position.y - self.sleep_anchor_pointer.y);
        let suppressed_by_sleep_deadzone = !self.is_corner_rest_mode()
            && !self.is_avoiding_typing_input
            && is_resting_asleep
            && sleep_drift < 8.5;

        let is_resting_sitting = (self.current_clip == CatClip::Sit)
            && self.active_one_shot.is_none()
            && !self.is_dragging
            && self.roll_stage == RollStage::Inactive;
        let sit_drift = (self.pointer_position.x - self.sit_anchor_pointer.x)
            .hypot(self.pointer_position.y - self.sit_anchor_pointer.y);
        let suppressed_by_sit_deadzone = !self.is_corner_rest_mode()
            && !self.is_avoiding_typing_input
            && is_resting_sitting
            && sit_drift < 3.0;

        // Swift repeats this exact condition for both `effectivePointerSpeed` and `effectiveStepDist`.
        let pointer_suppressed = self.is_corner_rest_mode()
            || self.is_avoiding_typing_input
            || suppressed_by_sleep_deadzone
            || suppressed_by_sit_deadzone;
        let effective_pointer_speed = if pointer_suppressed { 0.0 } else { raw_pointer_speed };
        let effective_step_dist = if pointer_suppressed { 0.0 } else { raw_step_dist };

        let vel_rate = if effective_pointer_speed > self.smoothed_pointer_speed {
            22.0
        } else {
            8.5
        };
        self.smoothed_pointer_speed +=
            (effective_pointer_speed - self.smoothed_pointer_speed) * (1.0 - (-vel_rate * dt).exp());
        if self.smoothed_pointer_speed < 2.0 {
            self.smoothed_pointer_speed = 0.0;
        }

        // 2. Oscillation / teasing / shake detection on raw pointer history
        if self.is_avoiding_typing_input {
            self.motion_samples.clear();
            self.is_fascinated_tracking = false;
        } else if self.is_corner_rest_mode() {
            if !self.is_dragging && self.roll_stage == RollStage::Inactive {
                self.record_motion_sample(self.pointer_position, raw_pointer_speed);
                self.analyze_corner_motion(dt, raw_pointer_speed);
            } else {
                self.motion_samples.clear();
                self.is_fascinated_tracking = false;
                self.corner_recall_track_time = 0.0;
            }
        } else if !self.is_dragging
            && !suppressed_by_sleep_deadzone
            && self.roll_stage == RollStage::Inactive
        {
            self.record_motion_sample(self.pointer_position, raw_pointer_speed);
            self.analyze_oscillation_and_shake(dt, raw_pointer_speed);
        } else {
            self.motion_samples.clear();
            if suppressed_by_sleep_deadzone {
                self.is_fascinated_tracking = false;
            }
        }

        // 3. Handle Sleep wake-up (gentle nudge-and-stop 8.5..26pt -> full open-eyes + deep stretch; >26pt -> immediate chase!)
        if !self.is_corner_rest_mode() && !self.is_avoiding_typing_input {
            if is_resting_asleep && !suppressed_by_sleep_deadzone && sleep_drift >= 8.5 {
                self.idle_duration = 0.0;
                self.is_drowsy_sitting = false;
                self.perch_state = PerchState::None;
                if sleep_drift > 26.0 {
                    // Cursor moved far away: skip lazy stretch and jump directly into pursuit!
                    self.active_one_shot = None;
                    self.is_running_mode =
                        self.smoothed_pointer_speed > 320.0 || sleep_drift > 65.0;
                    self.run_momentum_hold = if self.is_running_mode { 0.22 } else { 0.0 };
                    let clip = if self.is_running_mode { CatClip::Run } else { CatClip::Walk };
                    self.switch_clip(clip, 0.06, 0.0);
                } else {
                    // Gentle small nudge-and-stop (`e1a_s5_16px`, `e1c_s5_10px`): wake in place -> blissful play-bow stretch!
                    self.trigger_one_shot(CatClip::WakeUp, true, 0.08, 0.0);
                    self.pending_cues.push(CatSoundCue::WakeStretch);
                }
            }

            // If user keeps pulling the cursor away (>32pt) DURING the lazy wake-up stretch, abort stretch immediately into chase!
            if self.active_one_shot == Some(CatClip::WakeUp) && sleep_drift > 32.0 {
                self.active_one_shot = None;
                self.perch_state = PerchState::None;
                self.is_running_mode = self.smoothed_pointer_speed > 320.0 || sleep_drift > 68.0;
                self.run_momentum_hold = if self.is_running_mode { 0.20 } else { 0.0 };
                let clip = if self.is_running_mode { CatClip::Run } else { CatClip::Walk };
                self.switch_clip(clip, 0.07, 0.0);
            }

            // 4. Handle Sit micro-move perk-up (`d2_sit4px`, `d2_sit_start`): even a 4pt twitch springs cat onto all fours!
            if is_resting_sitting && !suppressed_by_sit_deadzone && sit_drift >= 3.0 {
                self.idle_duration = 0.0;
                self.is_drowsy_sitting = false;
                self.perch_state = PerchState::None;
                self.stand_up_antic_timer = 0.16;
                if raw_pointer_speed > 340.0 {
                    self.is_running_mode = true;
                    self.run_momentum_hold = 0.20;
                    self.switch_clip(CatClip::Run, 0.06, 0.0);
                } else if sit_drift >= 12.0 || raw_pointer_speed > 40.0 {
                    self.switch_clip(CatClip::Walk, 0.07, 0.0);
                } else {
                    // Tiny 3..11pt twitch: stand up alertly with flaring tail, then settle again if nothing moves!
                    self.switch_clip(CatClip::Idle, 0.06, 0.0);
                }
            }
        }

        // 5. Advance 3-stage 3D Scroll Roll
        let is_roll_active = self.roll_stage != RollStage::Inactive;
        if is_roll_active {
            self.advance_scroll_roll(dt);
        }
        let is_rolling_now = self.roll_stage != RollStage::Inactive;

        // 6. Determine movement intent & perch state
        let is_pointer_actively_moving = !self.is_corner_rest_mode()
            && !self.is_avoiding_typing_input
            && (effective_pointer_speed > 22.0
                || self.smoothed_pointer_speed > 24.0
                || effective_step_dist > 1.5);
        if is_pointer_actively_moving
            && self.active_one_shot != Some(CatClip::WakeUp)
            && !self.is_fascinated_tracking
        {
            self.perch_state = PerchState::None;
            self.idle_duration = 0.0;
            self.is_drowsy_sitting = false;
        }

        // Keep foot world-coordinates coherent if render scale changed
        if (self.pixels_per_unit - self.last_foot_scale_ppu).abs() > 0.1 {
            self.reset_foot_trackers();
            self.last_foot_scale_ppu = self.pixels_per_unit;
            if self.is_avoiding_typing_input {
                if let Some(zone) = self.typing_avoidance_zone {
                    let desired_normal = if self.is_corner_rest_mode() {
                        self.corner_anchor
                    } else {
                        self.canonical_perch_center(self.pointer_position)
                    };
                    if let Some(updated_anchor) =
                        TypingAvoidanceGeometry::compute_safe_avoidance_anchor(
                            desired_normal,
                            self.position,
                            self.typing_avoidance_anchor,
                            zone.exclusion_rect,
                            zone.screen_visible_frame,
                            self.pixels_per_unit,
                        )
                    {
                        self.typing_avoidance_anchor = Some(updated_anchor);
                        self.typing_avoidance_watching_yaw =
                            TypingAvoidanceGeometry::watching_yaw(updated_anchor, zone.focus_point);
                    }
                }
            }
        }

        // 7. Compute desired yaw & body position across modes:
        //    (a) Fascinated Head-Tracking (planted in place, head swivels tracking dot!)
        //    (b) Pending Far-Click Lunge (high-speed dash to dot, firing slap on arrival!)
        //    (c) Ground-Plane 3D Orbit to Canonical Perch (`Z` + `G()` from `controller.js`:
        //        orbits smoothly around the cursor dot at fixed paw reach while facing it,
        //        stepping paw-by-paw via `X()` until perched upper-right!)
        //    (d) Normal velocity-clamped elastic chase / action-pinned click & drag
        let prev_yaw = self.yaw;
        let prev_ground = self
            .prev_ground_pos
            .unwrap_or_else(|| self.screen_pos_to_ground_rig(self.position));
        let scale_factor = self.pixels_per_unit / 34.0;
        let active_click_pin = self.is_dragging
            || self.active_one_shot == Some(CatClip::LeftPaw)
            || self.active_one_shot == Some(CatClip::RightPaw)
            || self.active_one_shot == Some(CatClip::BothPaws);
        let mut use_critically_damped_yaw = false;

        // Swift: `if isAvoidingTypingInput, let avoidAnchor = typingAvoidanceAnchor { ... }`.
        let avoidance_anchor = if self.is_avoiding_typing_input {
            self.typing_avoidance_anchor
        } else {
            None
        };
        if let Some(avoid_anchor) = avoidance_anchor {
            self.target_position = avoid_anchor;
            self.fascinated_head_yaw *= (-14.0 * dt).exp();
            self.fascinated_head_roll *= (-14.0 * dt).exp();

            let avoid_dx = avoid_anchor.x - self.position.x;
            let avoid_dy = avoid_anchor.y - self.position.y;
            let avoid_dist = avoid_dx.hypot(avoid_dy);
            let desired_watch_yaw = self.typing_avoidance_watching_yaw;

            if self.perch_state == PerchState::WalkingToPerch
                && !is_rolling_now
                && self.active_one_shot.is_none()
            {
                self.current_chase_speed = 0.0;
                use_critically_damped_yaw = true;

                let orbit_angular_speed = 95.0 / CatRigSpec::PAW_REACH_RIG_UNITS;
                let rem = Self::shortest_angle_delta(self.orbit_desired_yaw, desired_watch_yaw);
                let max_step = orbit_angular_speed * dt;
                if rem.abs() <= max_step {
                    self.orbit_desired_yaw = desired_watch_yaw;
                } else {
                    self.orbit_desired_yaw = Self::wrap_angle(
                        self.orbit_desired_yaw
                            + if rem >= 0.0 { max_step } else { -max_step },
                    );
                }
                self.target_yaw = self.orbit_desired_yaw;
                self.advance_yaw_critically_damped(self.target_yaw, dt);

                if avoid_dist > 0.2 {
                    let alpha = 1.0 - (-14.0 * dt).exp();
                    self.position = Point::new(
                        self.position.x + avoid_dx * alpha,
                        self.position.y + avoid_dy * alpha,
                    );
                } else {
                    self.position = avoid_anchor;
                }

                let yaw_err = Self::shortest_angle_delta(self.yaw, desired_watch_yaw).abs();
                if yaw_err < 0.035 && avoid_dist < 2.2 {
                    self.perch_state = PerchState::Settled;
                    self.position = avoid_anchor;
                    self.target_yaw = desired_watch_yaw;
                    self.orbit_desired_yaw = desired_watch_yaw;
                    self.idle_duration = self.idle_duration.max(0.50);
                }
            } else if self.perch_state == PerchState::Settled && avoid_dist <= 85.0 {
                self.current_chase_speed = 0.0;
                if !is_rolling_now && self.active_one_shot != Some(CatClip::Meow) {
                    self.target_yaw = desired_watch_yaw;
                }
                if avoid_dist < 0.35 {
                    self.position = avoid_anchor;
                } else {
                    let alpha = 1.0 - (-12.0 * dt).exp();
                    self.position = Point::new(
                        self.position.x + avoid_dx * alpha,
                        self.position.y + avoid_dy * alpha,
                    );
                }
            } else if avoid_dist < 0.35 {
                self.position = avoid_anchor;
                self.current_chase_speed = 0.0;
                if self.perch_state == PerchState::Settled
                    && !is_rolling_now
                    && self.active_one_shot != Some(CatClip::Meow)
                {
                    self.target_yaw = desired_watch_yaw;
                }
            } else if self.active_one_shot.is_none() && !is_rolling_now {
                if avoid_dist > 4.5 {
                    self.perch_state = PerchState::None;
                    self.idle_duration = 0.0;
                    self.is_drowsy_sitting = false;
                    if self.current_clip == CatClip::Sleep || self.current_clip == CatClip::LieDown
                    {
                        self.active_one_shot = None;
                    }
                    self.target_yaw = avoid_dx.atan2(-avoid_dy);
                }
                let max_speed: f64 = if self.is_running_mode {
                    clamp(520.0 + avoid_dist * 2.2, 680.0, 980.0) * scale_factor
                } else {
                    clamp(170.0 + avoid_dist * 4.5, 250.0, 420.0) * scale_factor
                };
                let arrival_gain = if self.is_running_mode { 11.5 } else { 10.5 };
                let desired_speed = max_speed.min(avoid_dist * arrival_gain);
                let accel_rate = if desired_speed > self.current_chase_speed {
                    18.0
                } else {
                    22.0
                };
                self.current_chase_speed += (desired_speed - self.current_chase_speed)
                    * (1.0 - (-accel_rate * dt).exp());
                let step = avoid_dist.min(self.current_chase_speed * dt);
                self.position = Point::new(
                    self.position.x + (avoid_dx / avoid_dist) * step,
                    self.position.y + (avoid_dy / avoid_dist) * step,
                );
            } else {
                self.current_chase_speed = 0.0;
            }
        } else if self.is_corner_rest_mode() {
            self.target_position = self.corner_anchor;

            let corner_dx = self.corner_anchor.x - self.position.x;
            let corner_dy = self.corner_anchor.y - self.position.y;
            let corner_dist = corner_dx.hypot(corner_dy);

            if self.is_fascinated_tracking {
                // Reused fascinated head-tracking planted right in the bottom-right corner:
                // orient front-3/4 toward viewer and swivel head left-right tracking the wave!
                self.current_chase_speed *= (-22.0 * dt).exp();
                if corner_dist > 0.35 && corner_dist <= 85.0 {
                    let alpha = 1.0 - (-10.0 * dt).exp();
                    self.position = Point::new(
                        self.position.x + corner_dx * alpha,
                        self.position.y + corner_dy * alpha,
                    );
                }
                self.target_yaw = -0.28;
                let axis_delta = if self.corner_wave_uses_vertical_axis {
                    self.pointer_position.y - self.corner_wave_center_y
                } else {
                    self.pointer_position.x - self.corner_wave_center_x
                };
                let normalized = axis_delta / 70.0_f64.max(self.corner_wave_half_span);
                let desired_head_yaw = clamp((normalized * 1.45).atan() * 0.92, -0.95, 0.95);
                self.fascinated_head_yaw += (desired_head_yaw - self.fascinated_head_yaw)
                    * (1.0 - (-24.0 * dt).exp());
                let desired_roll = clamp(-desired_head_yaw * 0.14, -0.14, 0.14);
                self.fascinated_head_roll += (desired_roll - self.fascinated_head_roll)
                    * (1.0 - (-18.0 * dt).exp());
            } else if self.is_corner_activity_active()
                && self.active_one_shot.is_none()
                && !is_rolling_now
            {
                self.fascinated_head_yaw *= (-14.0 * dt).exp();
                self.fascinated_head_roll *= (-14.0 * dt).exp();
                self.advance_corner_activity(dt, scale_factor);
            } else if self.perch_state == PerchState::WalkingToPerch
                && !is_rolling_now
                && self.active_one_shot.is_none()
            {
                self.fascinated_head_yaw *= (-14.0 * dt).exp();
                self.fascinated_head_roll *= (-14.0 * dt).exp();
                // Arrived at bottom-right corner: pivot smoothly in place to `-π/4`
                // facing inward toward the desktop while stepping paws cleanly via IK.
                self.current_chase_speed = 0.0;
                use_critically_damped_yaw = true;

                let orbit_angular_speed = 95.0 / CatRigSpec::PAW_REACH_RIG_UNITS;
                let rem =
                    Self::shortest_angle_delta(self.orbit_desired_yaw, Self::CANONICAL_REST_YAW);
                let max_step = orbit_angular_speed * dt;
                if rem.abs() <= max_step {
                    self.orbit_desired_yaw = Self::CANONICAL_REST_YAW;
                } else {
                    self.orbit_desired_yaw = Self::wrap_angle(
                        self.orbit_desired_yaw
                            + if rem >= 0.0 { max_step } else { -max_step },
                    );
                }
                self.target_yaw = self.orbit_desired_yaw;
                self.advance_yaw_critically_damped(self.target_yaw, dt);

                if corner_dist > 0.2 {
                    let alpha = 1.0 - (-14.0 * dt).exp();
                    self.position = Point::new(
                        self.position.x + corner_dx * alpha,
                        self.position.y + corner_dy * alpha,
                    );
                } else {
                    self.position = self.corner_anchor;
                }

                let yaw_err =
                    Self::shortest_angle_delta(self.yaw, Self::CANONICAL_REST_YAW).abs();
                if yaw_err < 0.035 && corner_dist < 2.2 {
                    self.perch_state = PerchState::Settled;
                    self.position = self.corner_anchor;
                    self.target_yaw = Self::CANONICAL_REST_YAW;
                    self.orbit_desired_yaw = Self::CANONICAL_REST_YAW;
                    self.idle_duration = self.idle_duration.max(0.50);
                    self.corner_phase_elapsed = 0.0;
                }
            } else if self.perch_state == PerchState::Settled && corner_dist <= 85.0 {
                self.fascinated_head_yaw *= (-14.0 * dt).exp();
                self.fascinated_head_roll *= (-14.0 * dt).exp();
                // Already resting in the corner: smoothly track minor anchor changes
                // (e.g. Size slider or Dock visibility) without waking from sleep.
                self.current_chase_speed = 0.0;
                if !is_rolling_now && self.active_one_shot != Some(CatClip::Meow) {
                    self.target_yaw = Self::CANONICAL_REST_YAW;
                }
                if corner_dist < 0.35 {
                    self.position = self.corner_anchor;
                } else {
                    let alpha = 1.0 - (-12.0 * dt).exp();
                    self.position = Point::new(
                        self.position.x + corner_dx * alpha,
                        self.position.y + corner_dy * alpha,
                    );
                }
            } else if corner_dist < 0.35 {
                self.fascinated_head_yaw *= (-14.0 * dt).exp();
                self.fascinated_head_roll *= (-14.0 * dt).exp();
                self.position = self.corner_anchor;
                self.current_chase_speed = 0.0;
                if self.perch_state == PerchState::Settled
                    && !is_rolling_now
                    && self.active_one_shot != Some(CatClip::Meow)
                {
                    self.target_yaw = Self::CANONICAL_REST_YAW;
                }
            } else if self.active_one_shot.is_none() && !is_rolling_now {
                self.fascinated_head_yaw *= (-14.0 * dt).exp();
                self.fascinated_head_roll *= (-14.0 * dt).exp();
                // Smoothly walk or trot over to the bottom-right corner anchor.
                if corner_dist > 4.5 {
                    self.perch_state = PerchState::None;
                    self.idle_duration = 0.0;
                    self.corner_phase_elapsed = 0.0;
                    self.is_drowsy_sitting = false;
                    if self.current_clip == CatClip::Sleep || self.current_clip == CatClip::LieDown
                    {
                        self.active_one_shot = None;
                    }
                    self.target_yaw = corner_dx.atan2(-corner_dy);
                }
                let max_speed: f64 = if self.is_running_mode {
                    clamp(520.0 + corner_dist * 2.2, 680.0, 980.0) * scale_factor
                } else {
                    clamp(150.0 + corner_dist * 4.5, 230.0, 370.0) * scale_factor
                };
                let arrival_gain = if self.is_running_mode { 11.5 } else { 10.5 };
                let desired_speed = max_speed.min(corner_dist * arrival_gain);
                let accel_rate = if desired_speed > self.current_chase_speed {
                    18.0
                } else {
                    22.0
                };
                self.current_chase_speed += (desired_speed - self.current_chase_speed)
                    * (1.0 - (-accel_rate * dt).exp());
                let step = corner_dist.min(self.current_chase_speed * dt);
                self.position = Point::new(
                    self.position.x + (corner_dx / corner_dist) * step,
                    self.position.y + (corner_dy / corner_dist) * step,
                );
            } else {
                self.fascinated_head_yaw *= (-14.0 * dt).exp();
                self.fascinated_head_roll *= (-14.0 * dt).exp();
                self.current_chase_speed = 0.0;
            }
        } else if let Some(pending) = self.pending_click {
            // Sprint straight toward the dot to execute the click right on top of it (`e3_farclick`)!
            let click_anchor_center = Self::compute_aligned_body_center(
                self.pointer_position,
                pending.clip,
                self.yaw,
                self.follow_mode,
                self.pixels_per_unit,
            );
            let dx = click_anchor_center.x - self.position.x;
            let dy = click_anchor_center.y - self.position.y;
            let dist = dx.hypot(dy);
            if dist > 2.0 {
                self.target_yaw = dx.atan2(-dy);
            }
            let lunge_speed = clamp(dist * 16.0, 920.0, 1650.0);
            let step = dist.min(lunge_speed * dt);
            if dist > 0.1 {
                self.position = Point::new(
                    self.position.x + (dx / dist) * step,
                    self.position.y + (dy / dist) * step,
                );
            }
            self.target_position = click_anchor_center;
            let updated_elapsed = pending.elapsed + dt;
            let remaining = (click_anchor_center.x - self.position.x)
                .hypot(click_anchor_center.y - self.position.y);
            if remaining <= 22.0 || updated_elapsed >= 0.26 {
                self.pending_click = None;
                self.position = click_anchor_center;
                self.trigger_one_shot(pending.clip, true, 0.03, 0.0);
                self.pending_cues
                    .push(CatSoundCue::PawTap { intensity: pending.tap_intensity });
            } else {
                self.pending_click = Some(PendingClick {
                    clip: pending.clip,
                    tap_intensity: pending.tap_intensity,
                    elapsed: updated_elapsed,
                });
                self.is_running_mode = true;
                if self.current_clip != CatClip::Run {
                    self.switch_clip(CatClip::Run, 0.05, 0.0);
                }
            }
        } else if self.is_fascinated_tracking {
            // Planted in place! Brake body velocity smoothly to 0 and swivel HEAD to track cursor!
            self.current_chase_speed *= (-22.0 * dt).exp();
            self.target_position = self.position;
            let to_cursor_x = self.pointer_position.x - self.position.x;
            let to_cursor_y = self.pointer_position.y - self.position.y;
            let to_cursor_dist = to_cursor_x.hypot(to_cursor_y);
            if to_cursor_dist > 6.0 {
                let cursor_bearing = to_cursor_x.atan2(-to_cursor_y);
                let rel_yaw = Self::shortest_angle_delta(self.yaw, cursor_bearing);
                let clamped_head = clamp(rel_yaw, -0.95, 0.95);
                self.fascinated_head_yaw += (clamped_head - self.fascinated_head_yaw)
                    * (1.0 - (-24.0 * dt).exp());
                let desired_roll = clamp(-rel_yaw * 0.14, -0.14, 0.14);
                self.fascinated_head_roll += (desired_roll - self.fascinated_head_roll)
                    * (1.0 - (-18.0 * dt).exp());
                // Gentle body yaw assist only if cursor swings behind our neck limits
                if rel_yaw.abs() > 1.12 {
                    self.target_yaw =
                        Self::wrap_angle(self.yaw + if rel_yaw > 0.0 { 0.35 } else { -0.35 });
                } else {
                    self.target_yaw = self.yaw;
                }
            }
        } else if self.perch_state == PerchState::WalkingToPerch
            && !active_click_pin
            && !is_rolling_now
            && self.active_one_shot.is_none()
        {
            // Exact `controller.js` `Z` + `G()` ground-plane orbit around cursor dot:
            // Angular speed `95 / reach` (~2.27 rad/s), keeping gaze & paws aimed at the cursor
            // on the true 3D ground ellipse while `X()` steps each paw cleanly one by one!
            self.fascinated_head_yaw *= (-14.0 * dt).exp();
            self.fascinated_head_roll *= (-14.0 * dt).exp();
            self.current_chase_speed = 0.0;
            use_critically_damped_yaw = true;

            let orbit_angular_speed = 95.0 / CatRigSpec::PAW_REACH_RIG_UNITS;
            let rem = Self::shortest_angle_delta(self.orbit_desired_yaw, Self::CANONICAL_REST_YAW);
            let max_step = orbit_angular_speed * dt;
            if rem.abs() <= max_step {
                self.orbit_desired_yaw = Self::CANONICAL_REST_YAW;
            } else {
                self.orbit_desired_yaw = Self::wrap_angle(
                    self.orbit_desired_yaw + if rem >= 0.0 { max_step } else { -max_step },
                );
            }
            self.target_yaw = self.orbit_desired_yaw;

            // Advance yaw using the exact critically damped spring (`turn = 21, turnMax = 17`)
            self.advance_yaw_critically_damped(self.target_yaw, dt);

            let ptr_g = self.pointer_to_ground_rig(self.pointer_position);
            let cur_g = self.screen_pos_to_ground_rig(self.position);
            let goal_x = ptr_g.x - CatRigSpec::PAW_REACH_RIG_UNITS * self.yaw.sin();
            let goal_z = ptr_g.z - CatRigSpec::PAW_REACH_RIG_UNITS * self.yaw.cos();
            let dx = goal_x - cur_g.x;
            let dz = goal_z - cur_g.z;
            let dist = dx.hypot(dz);
            let move_frac = if dist > 1e-6 {
                (700.0 * dt / dist).min(1.0)
            } else {
                1.0
            };
            let next_x = cur_g.x + dx * move_frac;
            let next_z = cur_g.z + dz * move_frac;
            self.position = self.ground_rig_to_screen_pos(next_x, next_z);

            let perch_pos = self.canonical_perch_center(self.pointer_position);
            self.target_position = perch_pos;
            let yaw_err = Self::shortest_angle_delta(self.yaw, Self::CANONICAL_REST_YAW).abs();
            let perch_dist = (perch_pos.x - self.position.x).hypot(perch_pos.y - self.position.y);
            if yaw_err < 0.035 && perch_dist < 2.2 {
                self.perch_state = PerchState::Settled;
                self.target_yaw = Self::CANONICAL_REST_YAW;
                self.orbit_desired_yaw = Self::CANONICAL_REST_YAW;
                // Leave ~0.5s calm upright settling before blending smoothly into Sit
                self.idle_duration = self.idle_duration.max(0.50);
            }
        } else {
            // Decay any leftover head-track offsets smoothly back to 0
            self.fascinated_head_yaw *= (-14.0 * dt).exp();
            self.fascinated_head_roll *= (-14.0 * dt).exp();

            // Update facing yaw from travel direction when moving
            if !suppressed_by_sleep_deadzone
                && !suppressed_by_sit_deadzone
                && self.active_one_shot != Some(CatClip::WakeUp)
            {
                if effective_step_dist > 1.2 {
                    self.target_yaw = raw_dx.atan2(-raw_dy);
                } else if self.perch_state == PerchState::Settled {
                    self.target_yaw = Self::CANONICAL_REST_YAW;
                } else {
                    let ptr_g = self.pointer_to_ground_rig(self.pointer_position);
                    let cur_g = self.screen_pos_to_ground_rig(self.position);
                    let to_ptr_x = ptr_g.x - cur_g.x;
                    let to_ptr_z = ptr_g.z - cur_g.z;
                    if to_ptr_x.hypot(to_ptr_z) > CatRigSpec::PAW_REACH_RIG_UNITS * 0.45
                        && !is_rolling_now
                    {
                        self.target_yaw = to_ptr_x.atan2(to_ptr_z);
                    }
                }
            }

            // Always align anchor to CURRENT `yaw` (never jump directly to `canonicalRestYaw`)
            self.target_position = Self::compute_aligned_body_center(
                self.pointer_position,
                self.current_clip,
                self.yaw,
                self.follow_mode,
                self.pixels_per_unit,
            );

            // Freeze body position during sleep deadzone or in-place wake-up stretch
            if !suppressed_by_sleep_deadzone && self.active_one_shot != Some(CatClip::WakeUp) {
                let body_dx = self.target_position.x - self.position.x;
                let body_dy = self.target_position.y - self.position.y;
                let body_dist = body_dx.hypot(body_dy);

                if active_click_pin {
                    // Razor-tight pinning on clicks & drags so paw strikes & clutches stay dead-center on dot!
                    let alpha = 1.0 - (-42.0 * dt).exp();
                    if body_dist < 0.2 {
                        self.position = self.target_position;
                    } else {
                        self.position = Point::new(
                            self.position.x + body_dx * alpha,
                            self.position.y + body_dy * alpha,
                        );
                    }
                    self.current_chase_speed = 0.0;
                } else if body_dist < 0.35 {
                    self.position = self.target_position;
                    self.current_chase_speed = 0.0;
                    if self.is_pouncing {
                        self.is_pouncing = false;
                    }
                } else {
                    // Velocity-clamped elastic chase physics (genuinely runs across screen to catch up!)
                    let max_speed: f64 = if self.is_pouncing {
                        1080.0 * scale_factor
                    } else if self.is_running_mode {
                        clamp(520.0 + body_dist * 2.2, 680.0, 980.0) * scale_factor
                    } else {
                        clamp(150.0 + body_dist * 4.5, 230.0, 370.0) * scale_factor
                    };
                    let arrival_gain =
                        if self.is_running_mode || self.is_pouncing { 11.5 } else { 10.5 };
                    let desired_speed = max_speed.min(body_dist * arrival_gain);
                    let accel_rate = if desired_speed > self.current_chase_speed {
                        18.0
                    } else {
                        22.0
                    };
                    self.current_chase_speed += (desired_speed - self.current_chase_speed)
                        * (1.0 - (-accel_rate * dt).exp());
                    let step = body_dist.min(self.current_chase_speed * dt);
                    self.position = Point::new(
                        self.position.x + (body_dx / body_dist) * step,
                        self.position.y + (body_dy / body_dist) * step,
                    );
                    if self.is_pouncing && (body_dist - step) < 12.0 {
                        self.is_pouncing = false;
                    }
                }
            }
        }

        // Smooth 360° yaw tracking (skip when critically damped orbit already integrated yaw)
        if !use_critically_damped_yaw {
            let yaw_delta = Self::shortest_angle_delta(self.yaw, self.target_yaw);
            let yaw_rate_gain: f64 = if self.is_dragging {
                13.0
            } else if self.is_fascinated_tracking {
                4.5
            } else {
                15.0
            };
            self.yaw = Self::wrap_angle(
                self.yaw + yaw_delta * (1.0 - (-yaw_rate_gain * dt).exp()),
            );
            self.yaw_velocity = Self::shortest_angle_delta(prev_yaw, self.yaw) / dt;
        }
        let instant_yaw_rate = Self::shortest_angle_delta(prev_yaw, self.yaw) / dt;

        // Measure 3D ground-plane velocity for foot-pinning & body-inertia follow-through
        let cur_ground = self.screen_pos_to_ground_rig(self.position);
        let gx_vel = (cur_ground.x - prev_ground.x) / dt;
        let gz_vel = (cur_ground.z - prev_ground.z) / dt;
        // Guard against discontinuous teleport jumps
        if (cur_ground.x - prev_ground.x).hypot(cur_ground.z - prev_ground.z) > 180.0 {
            self.reset_foot_trackers();
            self.ground_velocity = GroundPoint::default();
        } else {
            self.ground_velocity = GroundPoint { x: gx_vel, z: gz_vel };
        }
        self.prev_ground_pos = Some(cur_ground);
        let c_yaw = self.yaw.cos();
        let s_yaw = self.yaw.sin();
        let fwd_vel = self.ground_velocity.x * s_yaw + self.ground_velocity.z * c_yaw;
        let lat_vel = self.ground_velocity.x * c_yaw - self.ground_velocity.z * s_yaw;
        let inst_speed = fwd_vel.hypot(0.45 * lat_vel);
        self.smoothed_ground_speed +=
            (inst_speed - self.smoothed_ground_speed) * (1.0 - (-dt / 0.045).exp());

        // 8. Recompute body distance & locomotion / perch / idle state arbitration
        let body_dist_after_step = (self.target_position.x - self.position.x)
            .hypot(self.target_position.y - self.position.y);
        let is_chasing: bool;
        if self.is_avoiding_typing_input {
            is_chasing = self.perch_state != PerchState::Settled
                && self.perch_state != PerchState::WalkingToPerch
                && self.active_one_shot.is_none()
                && !is_rolling_now
                && body_dist_after_step > 4.2;
        } else if self.is_corner_rest_mode() {
            is_chasing = !self.is_corner_activity_active()
                && !self.is_fascinated_tracking
                && self.perch_state != PerchState::Settled
                && self.perch_state != PerchState::WalkingToPerch
                && self.active_one_shot.is_none()
                && !is_rolling_now
                && body_dist_after_step > 4.2;
        } else {
            is_chasing = !suppressed_by_sleep_deadzone
                && !suppressed_by_sit_deadzone
                && !self.is_fascinated_tracking
                && self.perch_state != PerchState::WalkingToPerch
                && (is_pointer_actively_moving || body_dist_after_step > 4.2 || self.is_pouncing);
        }

        if self.is_dragging {
            self.drag_speed +=
                (raw_pointer_speed - self.drag_speed) * (1.0 - (-14.0 * dt).exp());
        }

        // Walk vs Run hysteresis
        if is_chasing
            && !self.is_dragging
            && !is_rolling_now
            && self.perch_state != PerchState::WalkingToPerch
        {
            if self.is_pouncing {
                self.is_running_mode = true;
            } else if !self.is_running_mode
                && (self.smoothed_pointer_speed >= 340.0
                    || (!self.is_avoiding_typing_input && body_dist_after_step >= 48.0)
                    || (self.is_avoiding_typing_input && body_dist_after_step >= 135.0))
            {
                self.is_running_mode = true;
                self.run_momentum_hold = 0.22;
            } else if self.is_running_mode
                && self.smoothed_pointer_speed < 185.0
                && body_dist_after_step < 18.0
                && self.run_momentum_hold <= 0.0
            {
                self.is_running_mode = false;
            }
        } else if !is_chasing && !self.is_pouncing && self.run_momentum_hold <= 0.0 {
            self.is_running_mode = false;
        }

        // Motion-to-Still Perch state machine (`dwell` -> `walkingToPerch` -> `settled`)
        // Mirrors `controller.js`: wait `faceAfter` (~0.42s), then step smoothly around to upper-right!
        if !is_chasing
            && !self.is_corner_activity_active()
            && !self.is_dragging
            && !is_rolling_now
            && !self.is_fascinated_tracking
            && self.pending_click.is_none()
            && self.active_one_shot.is_none()
            && !is_resting_asleep
        {
            match self.perch_state {
                PerchState::None => {
                    let perch_pos: Point;
                    let desired_rest_yaw: f64;
                    let avoidance = if self.is_avoiding_typing_input {
                        self.typing_avoidance_anchor
                    } else {
                        None
                    };
                    if let Some(avoid_anchor) = avoidance {
                        perch_pos = avoid_anchor;
                        desired_rest_yaw = self.typing_avoidance_watching_yaw;
                    } else if self.is_corner_rest_mode() {
                        perch_pos = self.corner_anchor;
                        desired_rest_yaw = Self::CANONICAL_REST_YAW;
                    } else {
                        perch_pos = self.canonical_perch_center(self.pointer_position);
                        desired_rest_yaw = Self::CANONICAL_REST_YAW;
                    }
                    let dist_to_perch =
                        (perch_pos.x - self.position.x).hypot(perch_pos.y - self.position.y);
                    let yaw_err = Self::shortest_angle_delta(self.yaw, desired_rest_yaw).abs();
                    if dist_to_perch < 4.5 && yaw_err < 0.16 {
                        // Already facing the desired resting yaw: settle directly without unnecessary walk-around
                        self.perch_state = PerchState::Settled;
                        self.target_yaw = desired_rest_yaw;
                        self.orbit_desired_yaw = desired_rest_yaw;
                        if self.is_corner_rest_mode() {
                            self.corner_phase_elapsed = 0.0;
                        }
                    } else {
                        self.perch_state = PerchState::Dwell(0.0);
                    }
                }
                PerchState::Dwell(elapsed) => {
                    let next = elapsed + dt;
                    let dwell_duration = if self.is_avoiding_typing_input {
                        0.14
                    } else if self.is_corner_rest_mode() {
                        0.20
                    } else {
                        0.42
                    };
                    if next >= dwell_duration {
                        self.perch_state = PerchState::WalkingToPerch;
                        self.orbit_desired_yaw = self.yaw;
                        self.yaw_velocity = 0.0;
                    } else {
                        self.perch_state = PerchState::Dwell(next);
                    }
                }
                PerchState::WalkingToPerch => {}
                PerchState::Settled => {
                    self.idle_duration += dt;
                    if self.is_corner_rest_mode() && !self.is_avoiding_typing_input {
                        self.corner_phase_elapsed += dt;
                    }
                }
            }
        } else if is_resting_asleep && self.perch_state == PerchState::Settled {
            self.idle_duration += dt;
            if self.is_corner_rest_mode() && !self.is_avoiding_typing_input {
                self.corner_phase_elapsed += dt;
            }
        }

        // Playback speed scaling
        let playback_rate: f64 = match self.current_clip {
            CatClip::Walk => {
                if self.perch_state == PerchState::WalkingToPerch {
                    1.0
                } else {
                    clamp(
                        self.smoothed_pointer_speed.max(self.current_chase_speed) / 210.0,
                        0.75,
                        1.55,
                    )
                }
            }
            CatClip::Run => clamp(
                self.smoothed_pointer_speed.max(self.current_chase_speed) / 520.0,
                1.10,
                2.15,
            ),
            CatClip::Drag => {
                if raw_step_dist > 0.35 {
                    clamp(self.drag_speed / 260.0, 0.75, 2.0)
                } else {
                    0.18
                }
            }
            _ => 1.0,
        };

        // During Dock ballistic jumps, `stepJumpMotion` drives `clipTime` directly to stay frame-locked to the arc.
        let is_jump_phase_locked = self.is_corner_rest_mode()
            && self.is_corner_activity_active()
            && self.current_clip == CatClip::Jump
            && self.active_one_shot.is_none();
        if !is_jump_phase_locked {
            self.clip_time += dt * playback_rate;
        }

        // Priority arbitration: Drag > PendingClick > One-Shot > Scroll Roll > Fascinated Watch > Perch Walk > Busy > Locomotion/Idle
        // Note: during `.walkingToPerch`, we report `.walk` (matching `controller.js` `Z ? "walk" : lA`)
        // while evaluating the calm upright `idle` pose driven by world-space IK foot-stepping (`X()`),
        // so the kitten genuinely steps paw-by-paw around the cursor to the upper-right!
        if self.is_dragging {
            if self.current_clip != CatClip::Drag {
                self.switch_clip_default(CatClip::Drag);
            }
        } else if self.pending_click.is_some() {
            if self.current_clip != CatClip::Run {
                self.switch_clip(CatClip::Run, 0.05, 0.0);
            }
        } else if let Some(one_shot) = self.active_one_shot {
            if self.clip_time >= one_shot.duration() {
                self.active_one_shot = None;
                if one_shot == CatClip::LieDown {
                    self.sleep_anchor_pointer = self.pointer_position;
                    self.corner_phase_elapsed = 0.0;
                    self.switch_clip_default(CatClip::Sleep);
                } else if one_shot == CatClip::WakeUp {
                    if self.is_corner_rest_mode() {
                        self.perch_state = PerchState::Settled;
                        self.idle_duration = 0.0;
                        self.corner_phase_elapsed = 0.0;
                        self.corner_wants_nap = false;
                        self.corner_next_activity_delay =
                            self.corner_prng.next_double_in(3.6..=5.4);
                        if self.is_autonomous_corner_wake {
                            self.corner_cycle_index += 1;
                            self.is_autonomous_corner_wake = false;
                        }
                        self.select_locomotion_or_idle_clip(false);
                    } else {
                        self.perch_state = PerchState::None;
                        self.select_locomotion_or_idle_clip(is_chasing);
                    }
                } else {
                    self.select_locomotion_or_idle_clip(is_chasing);
                }
            }
        } else if is_rolling_now {
            if self.current_clip != CatClip::Roll {
                self.switch_clip_default(CatClip::Roll);
            }
        } else if self.is_fascinated_tracking {
            if self.current_clip != CatClip::Idle {
                self.switch_clip(CatClip::Idle, 0.07, 0.0);
            }
        } else if self.pending_corner_recall_activation {
            if self.current_clip != CatClip::Run {
                self.switch_clip(CatClip::Run, 0.05, 0.0);
            }
        } else if self.is_corner_rest_mode()
            && self.is_corner_activity_active()
            && !self.is_avoiding_typing_input
        {
            // Active corner activity owns `currentClip` and `clipTime`
        } else if self.perch_state == PerchState::WalkingToPerch {
            if self.current_clip != CatClip::Walk {
                self.switch_clip(CatClip::Walk, 0.14, 0.0);
            }
        } else if self.is_system_busy && !is_chasing {
            if self.current_clip != CatClip::Loading {
                self.switch_clip(CatClip::Loading, 0.30, 0.0);
            }
        } else {
            self.select_locomotion_or_idle_clip(is_chasing);
        }

        // 9. Evaluate 3D pose & layer expressive micro-behaviors
        let progress: f64;
        let mut raw_pose: CatPose;
        if self.current_clip == CatClip::Roll && is_rolling_now {
            let tau = std::f64::consts::PI * 2.0;
            let norm = (self.roll_angle / tau) % 1.0;
            progress = if norm < 0.0 { norm + 1.0 } else { norm };
            raw_pose = CatAnimations::evaluate_roll(
                self.roll_angle,
                self.roll_curl,
                self.roll_landing_bounce,
            );
        } else if self.current_clip == CatClip::Jump {
            progress = clamp(
                self.clip_time / 0.01_f64.max(CatClip::Jump.duration()),
                0.0,
                1.0,
            );
            raw_pose = CatAnimations::evaluate_jump(
                progress,
                self.active_jump_peak_height,
                self.active_jump_mirrored,
            );
        } else if self.perch_state == PerchState::WalkingToPerch
            && self.current_clip == CatClip::Walk
        {
            // Exact `controller.js` `Z` behavior: calm upright idle body + procedural paw-by-paw stepping (`X()`)!
            progress = self.clip_time / 0.01_f64.max(CatClip::Idle.duration());
            raw_pose = CatAnimations::evaluate(CatClip::Idle, progress, self.yaw, self.clock);
        } else {
            progress = self.clip_time / 0.01_f64.max(self.current_clip.duration());
            raw_pose =
                CatAnimations::evaluate(self.current_clip, progress, self.yaw, self.clock);
        }

        // Layer 1: Smooth drowsy half-lidded Sit expression and seamless eyelid carry-over into Lie down
        if self.current_clip == CatClip::Sit && self.drowsy_sit_factor > 0.001 {
            let max_open = 1.0 - 0.58 * self.drowsy_sit_factor;
            raw_pose.eyes.open = raw_pose.eyes.open.min(max_open);
            raw_pose.head.pitch += 4.0 * DEG * self.drowsy_sit_factor;
        } else if self.current_clip == CatClip::LieDown {
            if let Some(eye_cap) = self.lie_down_eye_cap {
                raw_pose.eyes.open = raw_pose.eyes.open.min(eye_cap);
            }
        }

        // Layer 2: Sit -> Stand-up spring anticipation
        if self.stand_up_antic_timer > 0.0
            && (self.current_clip == CatClip::Idle || self.current_clip == CatClip::Walk)
            && self.perch_state != PerchState::WalkingToPerch
        {
            let w = ((self.stand_up_antic_timer / 0.16) * std::f64::consts::PI).sin();
            let antic = CatAnimations::evaluate_sit_stand_up_anticipation(w);
            raw_pose = CatAnimations::blend(raw_pose, antic, w * 0.78);
        }

        // Layer 3: Fascinated laser head-tracking (planted alert stance + lively swiveling head & gaze)
        if self.fascinated_head_yaw.abs() > 0.01 || self.is_fascinated_tracking {
            let track_blend = if self.is_fascinated_tracking {
                1.0
            } else {
                (self.fascinated_head_yaw.abs() * 2.5).min(1.0)
            };
            raw_pose.head.yaw += self.fascinated_head_yaw;
            raw_pose.head.roll += self.fascinated_head_roll;
            raw_pose.eyes.look_x =
                clamp(raw_pose.eyes.look_x + self.fascinated_head_yaw * 1.1, -1.0, 1.0);
            if self.is_fascinated_tracking {
                raw_pose.chest.y -= 2.2 * track_blend;
                raw_pose.head.y -= 1.8 * track_blend;
                raw_pose.head.pitch += 3.5 * DEG * track_blend;
                raw_pose.eyes.open = 1.0;
                raw_pose.tail.side +=
                    18.0 * DEG * (self.clock * 6.5).sin() * track_blend;
                raw_pose.tail.curl_side +=
                    28.0 * DEG * (self.clock * 6.5 - 0.8).sin() * track_blend;
            }
        }

        // Layer 4: Subtle banking lean into turns when sprinting
        let target_bank = if self.current_clip == CatClip::Run {
            clamp(-instant_yaw_rate * 0.028, -0.20, 0.20)
        } else {
            0.0
        };
        self.run_bank_roll +=
            (target_bank - self.run_bank_roll) * (1.0 - (-12.0 * dt).exp());
        if self.run_bank_roll.abs() > 0.002 {
            raw_pose.root.roll += self.run_bank_roll;
        }

        if self.blend_progress < 1.0 {
            self.blend_progress =
                (self.blend_progress + dt / 0.02_f64.max(self.active_blend_duration)).min(1.0);
        }
        // Smooth C2 quintic easing for silky Sit / Idle / Walk transitions (matches `controller.js` `lV`)
        let eased_blend = Self::smooth_quintic(self.blend_progress);
        let mut final_pose = CatAnimations::blend(self.previous_pose, raw_pose, eased_blend);
        // Store pre-overlay pose for future blend transitions (matches `controller.js` `_q.set(Xq)` before `MA`/`X`)
        self.last_evaluated_pose = final_pose;

        // Layer 5: Subtle cursor gaze + tail turn follow-through (`MA()` in `controller.js`)
        self.apply_gaze_and_inertia(&mut final_pose, dt, cur_ground, instant_yaw_rate);

        // Layer 6: World-space IK foot-pinning & procedural step-by-step walking (`X()` in `controller.js`)
        self.apply_foot_pinning(
            &mut final_pose,
            dt,
            cur_ground,
            self.ground_velocity,
            instant_yaw_rate,
            is_chasing,
        );

        // Swift: `let emitted = pendingCues; pendingCues.removeAll(keepingCapacity: true)` —
        // replace with a fresh vector of the same capacity so the buffer is reused like Swift.
        let capacity = self.pending_cues.capacity();
        let emitted = std::mem::replace(&mut self.pending_cues, Vec::with_capacity(capacity));
        let activated_follow_from_corner = self.pending_corner_recall_activation;
        self.pending_corner_recall_activation = false;

        CatFrameSnapshot::new(
            self.position,
            self.yaw,
            self.current_clip,
            if self.current_clip.loops() {
                ((progress % 1.0) + 1.0) % 1.0
            } else {
                clamp(progress, 0.0, 1.0)
            },
            final_pose,
            emitted,
            activated_follow_from_corner,
            self.is_avoiding_typing_input,
            self.corner_activity(),
        )
    }
}

impl CatStateMachine {
    // MARK: - Helpers

    /// Computes a safe resting body-center coordinate in the bottom-right corner of `visible_frame`
    /// (Cocoa screen coordinates: origin bottom-left, +X right, +Y up), keeping paws, tail,
    /// sticker outline, and ground shadow cleanly inside the display area across all scales.
    ///
    /// Swift `static func cornerAnchor(in visibleFrame:pixelsPerUnit:)`; the `in` argument label
    /// is dropped (Rust keyword). Shares its name with the `corner_anchor` field — Rust keeps
    /// fields and associated functions in separate namespaces, so both coexist.
    pub fn corner_anchor(visible_frame: Rect, pixels_per_unit: f64) -> Point {
        let ppu = 16.0_f64.max(pixels_per_unit);
        let right_margin = ppu * 1.15 + 16.0;
        let bottom_margin = ppu * 1.05 + 12.0;

        let x: f64 = if visible_frame.width <= right_margin * 2.0 {
            visible_frame.mid_x()
        } else {
            visible_frame.max_x() - right_margin
        };

        let y: f64 = if visible_frame.height <= bottom_margin * 2.0 {
            visible_frame.mid_y()
        } else {
            visible_frame.min_y() + bottom_margin
        };

        Point::new(x.round(), y.round())
    }

    /// Computes the render-box center that places the cat's front paw contact zone directly on `pointer`.
    pub fn compute_aligned_body_center(
        pointer: Point,
        clip: CatClip,
        yaw: f64,
        follow_mode: CursorFollowMode,
        pixels_per_unit: f64,
    ) -> Point {
        let anchor_3d = CatProjection::paw_contact_anchor(clip);
        // Swift default arguments `bodyRoll = 0`, `bodyPitch = 0`, `rootOffset = .zero`.
        let paw_offset = CatProjection::screen_offset_from_center(
            anchor_3d,
            yaw,
            pixels_per_unit,
            0.0,
            0.0,
            Vec3::ZERO,
        );
        let extra = follow_mode.offset_points();
        let scale_factor = pixels_per_unit / 34.0;
        Point::new(
            pointer.x - paw_offset.x + extra.x * scale_factor,
            pointer.y - paw_offset.y + extra.y * scale_factor,
        )
    }

    /// Returns the canonical upper-right resting body center for `pointer`.
    pub fn canonical_perch_center(&self, pointer: Point) -> Point {
        Self::compute_aligned_body_center(
            pointer,
            CatClip::Idle,
            Self::CANONICAL_REST_YAW,
            self.follow_mode,
            self.pixels_per_unit,
        )
    }

    /// Ported for fidelity; unused in the Swift original as well.
    #[allow(dead_code)]
    fn effective_orbit_center(&self, pointer: Point) -> Point {
        let extra = self.follow_mode.offset_points();
        let scale_factor = self.pixels_per_unit / 34.0;
        Point::new(
            pointer.x + extra.x * scale_factor,
            pointer.y + extra.y * scale_factor,
        )
    }

    fn trigger_click_action(&mut self, clip: CatClip, intensity: f32) {
        self.idle_duration = 0.0;
        self.is_drowsy_sitting = false;
        self.is_fascinated_tracking = false;
        self.is_pouncing = false;
        self.perch_state = PerchState::None;
        self.stop_roll_immediately();

        let click_center = Self::compute_aligned_body_center(
            self.pointer_position,
            clip,
            self.yaw,
            self.follow_mode,
            self.pixels_per_unit,
        );
        let dist = (click_center.x - self.position.x).hypot(click_center.y - self.position.y);
        if dist > 42.0 {
            // Far-away click (`e3_farclick`): dash straight to the dot and strike on arrival!
            self.active_one_shot = None;
            self.pending_click = Some(PendingClick { clip, tap_intensity: intensity, elapsed: 0.0 });
            self.is_running_mode = true;
            self.switch_clip(CatClip::Run, 0.04, 0.0);
        } else {
            // Immediate snappy slap (even from deep sleep — 20ms startle snap `d1_lc_sleep`!)
            self.pending_click = None;
            self.trigger_one_shot(clip, true, 0.03, 0.0);
            self.pending_cues.push(CatSoundCue::PawTap { intensity });
        }
    }

    fn advance_scroll_roll(&mut self, dt: f64) {
        self.scroll_idle_timer += dt;
        match self.roll_stage {
            RollStage::Rolling => {
                self.roll_curl = (self.roll_curl + dt / 0.11).min(1.0);
                if !self.last_scroll_was_precise {
                    self.roll_angle += self.roll_angular_velocity * dt;
                    let damping = if self.scroll_idle_timer > 0.06 { 5.2 } else { 2.2 };
                    self.roll_angular_velocity *= (-damping * dt).exp();
                } else if self.scroll_idle_timer > 0.025 {
                    self.roll_angle += self.roll_angular_velocity * dt * 0.45;
                    self.roll_angular_velocity *= (-9.5 * dt).exp();
                }
                let idle_cutoff = if self.last_scroll_was_precise { 0.12 } else { 0.14 };
                if self.scroll_idle_timer > idle_cutoff && self.roll_angular_velocity.abs() < 2.2 {
                    self.roll_stage = RollStage::Settling;
                }
            }
            RollStage::Settling => {
                self.roll_curl = (self.roll_curl + dt / 0.11).min(1.0);
                let tau = std::f64::consts::PI * 2.0;
                let nearest_upright = (self.roll_angle / tau).round() * tau;
                let err = nearest_upright - self.roll_angle;
                self.roll_angle += err * (1.0 - (-15.0 * dt).exp());
                self.roll_angular_velocity *= (-12.0 * dt).exp();
                if err.abs() < 0.10 {
                    self.roll_angle = nearest_upright;
                    self.roll_angular_velocity = 0.0;
                    self.roll_stage = RollStage::Uncurling;
                    self.roll_landing_bounce = 0.0;
                }
            }
            RollStage::Uncurling => {
                self.roll_curl = (self.roll_curl - dt / 0.17).max(0.0);
                self.roll_landing_bounce = (self.roll_landing_bounce + dt / 0.17).min(1.0);
                if self.roll_curl <= 0.001 {
                    self.roll_stage = RollStage::Inactive;
                    self.roll_angle = 0.0;
                    self.roll_angular_velocity = 0.0;
                    self.roll_landing_bounce = 0.0;
                }
            }
            RollStage::Inactive => {}
        }
    }

    fn select_locomotion_or_idle_clip(&mut self, is_moving: bool) {
        if is_moving {
            self.is_drowsy_sitting = false;
            let desired: CatClip = if self.is_running_mode { CatClip::Run } else { CatClip::Walk };
            if self.current_clip != desired {
                self.switch_clip_default(desired);
            }
            return;
        }

        if self.is_avoiding_typing_input && self.perch_state == PerchState::Settled {
            self.select_typing_avoidance_clip();
            return;
        }

        if self.is_corner_rest_mode() && self.perch_state == PerchState::Settled {
            self.select_corner_rest_clip();
            return;
        }

        if self.config.idle_sleep_enabled && self.perch_state == PerchState::Settled {
            if self.current_clip == CatClip::Sleep {
                self.is_drowsy_sitting = false;
                self.drowsy_sit_factor = 0.0;
                return;
            }
            if self.idle_duration >= 3.6 {
                let was_sitting = self.current_clip == CatClip::Sit;
                let prior_drowsy_factor = if was_sitting { self.drowsy_sit_factor } else { 0.0 };
                self.is_drowsy_sitting = false;
                self.drowsy_sit_factor = 0.0;
                self.sleep_anchor_pointer = self.pointer_position;
                self.enter_lie_down(was_sitting, prior_drowsy_factor);
                return;
            }
            if self.idle_duration >= 1.0 {
                self.is_drowsy_sitting = self.idle_duration >= 2.5;
                self.drowsy_sit_factor = Self::smoothstep(2.35, 2.75, self.idle_duration);
                if self.current_clip != CatClip::Sit {
                    self.sit_anchor_pointer = self.pointer_position;
                    self.switch_clip(CatClip::Sit, 0.34, 0.0);
                }
                return;
            }
        }

        self.is_drowsy_sitting = false;
        self.drowsy_sit_factor = 0.0;
        if self.current_clip != CatClip::Idle {
            self.switch_clip_default(CatClip::Idle);
        }
    }

    /// Attentive seated watching while the user types, transitioning into a calm nap beside
    /// the input box only after a longer typing pause.
    fn select_typing_avoidance_clip(&mut self) {
        if self.config.idle_sleep_enabled {
            if self.current_clip == CatClip::Sleep {
                self.is_drowsy_sitting = false;
                self.drowsy_sit_factor = 0.0;
                return;
            }
            if self.typing_avoidance_idle_clock >= 8.0 && self.idle_duration >= 8.0 {
                let was_sitting = self.current_clip == CatClip::Sit;
                let prior_drowsy_factor = if was_sitting { self.drowsy_sit_factor } else { 0.0 };
                self.is_drowsy_sitting = false;
                self.drowsy_sit_factor = 0.0;
                self.sleep_anchor_pointer = self.pointer_position;
                self.enter_lie_down(was_sitting, prior_drowsy_factor);
                return;
            }
            if self.idle_duration >= 1.2 {
                let drowsy_progress =
                    Self::smoothstep(6.2, 7.6, self.typing_avoidance_idle_clock);
                self.is_drowsy_sitting = self.typing_avoidance_idle_clock >= 6.4;
                self.drowsy_sit_factor = drowsy_progress;
                if self.current_clip != CatClip::Sit {
                    self.sit_anchor_pointer = self.pointer_position;
                    self.switch_clip(CatClip::Sit, 0.34, 0.0);
                }
                return;
            }
        } else if self.idle_duration >= 1.2 {
            self.is_drowsy_sitting = false;
            self.drowsy_sit_factor = 0.0;
            if self.current_clip != CatClip::Sit {
                self.sit_anchor_pointer = self.pointer_position;
                self.switch_clip(CatClip::Sit, 0.34, 0.0);
            }
            return;
        }

        self.is_drowsy_sitting = false;
        self.drowsy_sit_factor = 0.0;
        if self.current_clip != CatClip::Idle {
            self.switch_clip_default(CatClip::Idle);
        }
    }

    /// Gentle, silent autonomous routine while chilling by itself in the bottom-right corner.
    /// When `config.cornerPlayEnabled` and `cornerEnvironment` are available, alternates
    /// playful Dock icon hopping sessions with cozy corner rest/nap cycles.
    fn select_corner_rest_clip(&mut self) {
        let awake_durations = [11.0_f64, 14.0, 12.5];
        let nap_durations = [20.0_f64, 26.0, 23.0];
        let slot = (self.corner_cycle_index % awake_durations.len() as i32) as usize;
        let sit_end = awake_durations[slot];
        let nap_duration = nap_durations[slot];

        // Autonomous Dock hopping loop when environment is provided and corner play is enabled
        if self.config.corner_play_enabled && self.corner_environment.is_some() && !self.corner_wants_nap {
            if self.current_clip == CatClip::Sleep {
                self.is_drowsy_sitting = false;
                self.drowsy_sit_factor = 0.0;
                if self.corner_phase_elapsed >= nap_duration {
                    self.is_autonomous_corner_wake = true;
                    self.corner_phase_elapsed = 0.0;
                    self.trigger_one_shot(CatClip::WakeUp, true, 0.14, 0.0);
                }
                return;
            }

            if self.corner_phase_elapsed >= self.corner_next_activity_delay {
                // `env` is only needed for `nextActivity` here; take it out of `self` so the
                // borrow does not conflict with `&mut self`, then restore it unchanged
                // (see the module docs). `start_corner_activity` re-reads `self.corner_environment`.
                let taken = self.corner_environment.take();
                let next_kind = match taken.as_ref() {
                    Some(env) => self.corner_scheduler.next_activity(
                        env,
                        self.pointer_position,
                        self.config.idle_sleep_enabled,
                    ),
                    None => CornerActivityKind::Resting, // unreachable: `is_some()` checked above
                };
                self.corner_environment = taken;
                if next_kind == CornerActivityKind::Resting {
                    if self.config.idle_sleep_enabled {
                        self.corner_wants_nap = true;
                        self.idle_duration = self.idle_duration.max(2.4_f64.max(sit_end - 3.0));
                    } else {
                        self.corner_phase_elapsed = 0.0;
                        self.corner_next_activity_delay = self.corner_prng.next_double_in(5.0..=7.5);
                    }
                } else if self.start_corner_activity(next_kind, false) {
                    return;
                } else {
                    self.corner_phase_elapsed = 0.0;
                    self.corner_next_activity_delay = self.corner_prng.next_double_in(2.5..=4.0);
                }
            }

            if !self.corner_wants_nap {
                self.is_drowsy_sitting = false;
                self.drowsy_sit_factor = 0.0;
                if self.idle_duration >= 2.0 {
                    if self.current_clip != CatClip::Sit {
                        self.sit_anchor_pointer = self.pointer_position;
                        self.switch_clip(CatClip::Sit, 0.34, 0.0);
                    }
                } else if self.current_clip != CatClip::Idle {
                    self.switch_clip_default(CatClip::Idle);
                }
                return;
            }
        }

        if self.config.idle_sleep_enabled {
            if self.current_clip == CatClip::Sleep {
                self.is_drowsy_sitting = false;
                self.drowsy_sit_factor = 0.0;
                if self.corner_phase_elapsed >= nap_duration {
                    self.is_autonomous_corner_wake = true;
                    self.corner_phase_elapsed = 0.0;
                    self.trigger_one_shot(CatClip::WakeUp, true, 0.14, 0.0);
                }
                return;
            }
            if self.idle_duration >= sit_end {
                let was_sitting = self.current_clip == CatClip::Sit;
                let prior_drowsy_factor = if was_sitting { self.drowsy_sit_factor } else { 0.0 };
                self.is_drowsy_sitting = false;
                self.drowsy_sit_factor = 0.0;
                self.corner_phase_elapsed = 0.0;
                self.sleep_anchor_pointer = self.pointer_position;
                self.enter_lie_down(was_sitting, prior_drowsy_factor);
                return;
            }
            if self.idle_duration >= 2.2 {
                let drowsy_start = sit_end - 1.8;
                self.is_drowsy_sitting = self.idle_duration >= drowsy_start;
                self.drowsy_sit_factor =
                    Self::smoothstep(drowsy_start, sit_end - 0.25, self.idle_duration);
                if self.current_clip != CatClip::Sit {
                    self.sit_anchor_pointer = self.pointer_position;
                    self.switch_clip(CatClip::Sit, 0.34, 0.0);
                }
                return;
            }
        } else {
            if self.current_clip == CatClip::Sleep {
                self.idle_duration = 0.0;
                self.corner_phase_elapsed = 0.0;
                self.is_drowsy_sitting = false;
                self.drowsy_sit_factor = 0.0;
                self.switch_clip(CatClip::Idle, 0.22, 0.0);
                return;
            }
            let cycle_len = 15.0;
            if self.idle_duration >= cycle_len {
                self.idle_duration = 0.0;
                self.stand_up_antic_timer = 0.16;
                self.switch_clip(CatClip::Idle, 0.20, 0.0);
                return;
            }
            if self.idle_duration >= 2.5 {
                self.is_drowsy_sitting = false;
                self.drowsy_sit_factor = 0.0;
                if self.current_clip != CatClip::Sit {
                    self.sit_anchor_pointer = self.pointer_position;
                    self.switch_clip(CatClip::Sit, 0.34, 0.0);
                }
                return;
            }
        }

        self.is_drowsy_sitting = false;
        self.drowsy_sit_factor = 0.0;
        if self.current_clip != CatClip::Idle {
            self.switch_clip_default(CatClip::Idle);
        }
    }

    // MARK: - Dock Icon Hopping Play

    /// Swift `@discardableResult private func startCornerActivity(_:isManual:) -> Bool`.
    fn start_corner_activity(&mut self, kind: CornerActivityKind, is_manual: bool) -> bool {
        if !self.is_corner_rest_mode() {
            return false;
        }

        match kind {
            CornerActivityKind::Resting => {
                self.cancel_corner_activity();
                true
            }
            CornerActivityKind::DockHopping => {
                // Take the environment out of `self` so the `&CornerEnvironment` borrow does not
                // conflict with `&mut self` calls; restored unchanged before returning
                // (see the module docs — no path mutates it while taken).
                let taken = self.corner_environment.take();
                let started = match taken.as_ref() {
                    Some(env) if env.is_dock_visible() && !env.dock_icons.is_empty() => {
                        self.start_dock_hopping_activity(env, is_manual)
                    }
                    _ => false,
                };
                self.corner_environment = taken;
                started
            }
        }
    }

    /// The `.dockHopping` case of Swift's `startCornerActivity(_:isManual:)`; `env` is the
    /// taken-out `cornerEnvironment`, guaranteed dock-visible with non-empty icons.
    fn start_dock_hopping_activity(&mut self, env: &CornerEnvironment, is_manual: bool) -> bool {
        if !is_manual
            && CornerPlayGeometry::is_pointer_over_dock(self.pointer_position, env.dock_rect, 22.0)
        {
            return false;
        }
        // Pick one of the nearest Dock icons to the cat as the entry icon
        let mut sorted_by_dist: Vec<usize> = (0..env.dock_icons.len()).collect();
        // Swift `sorted { da < db }` is unstable; Rust `sort_by` is stable, so exact distance
        // ties may map an index to a different icon than Swift. No PRNG draw is affected.
        sorted_by_dist.sort_by(|&a, &b| {
            let da = (env.dock_icons[a].frame.mid_x() - self.position.x)
                .hypot(env.dock_icons[a].frame.mid_y() - self.position.y);
            let db = (env.dock_icons[b].frame.mid_x() - self.position.x)
                .hypot(env.dock_icons[b].frame.mid_y() - self.position.y);
            da.partial_cmp(&db).unwrap_or(Ordering::Equal)
        });
        let near_pool_count = sorted_by_dist.len().min(3);
        let pool_pick = self.corner_prng.next_int_in(0..=(near_pool_count as i32 - 1));
        let entry_index = sorted_by_dist[pool_pick as usize];
        let hop_count = if env.dock_icons.len() >= 2 {
            self.corner_prng.next_int_in(4..=6)
        } else {
            1
        };
        let sequence = CornerPlayGeometry::build_dock_hop_sequence(
            env.dock_icons.len() as i32,
            entry_index as i32,
            hop_count,
            &mut self.corner_prng,
        );
        let Some(&first_icon_idx) = sequence.first() else {
            return false;
        };
        let first_icon = &env.dock_icons[first_icon_idx as usize];
        let launch_pos = CornerPlayGeometry::dock_launch_position(
            first_icon,
            env.dock_orientation,
            env.screen_visible_frame,
            self.position,
            self.pixels_per_unit,
        );
        let launch_dist = (launch_pos.x - self.position.x).hypot(launch_pos.y - self.position.y);
        let initial_stage: DockHopStage;
        if launch_dist <= 28.0 {
            let dest = CornerPlayGeometry::dock_icon_perch_center(
                first_icon,
                env.dock_orientation,
                env.screen_frame,
                self.pixels_per_unit,
            );
            initial_stage = self.make_aim_or_hop_stage(dest, Some(first_icon_idx), false, false, false);
        } else {
            initial_stage = DockHopStage::ApproachingLaunch { launch_pos, icon_index: first_icon_idx };
            let clip = if launch_dist >= 120.0 { CatClip::Run } else { CatClip::Walk };
            self.switch_clip(clip, 0.08, 0.0);
        }
        self.corner_play_state = CornerPlayState::DockHopping {
            sequence,
            sequence_pos: 0,
            stage: initial_stage,
        };
        self.corner_scheduler.record_played(CornerActivityKind::DockHopping);
        self.is_manual_corner_activity = is_manual;
        self.perch_state = PerchState::None;
        self.idle_duration = 0.0;
        self.corner_phase_elapsed = 0.0;
        self.is_drowsy_sitting = false;
        self.drowsy_sit_factor = 0.0;
        true
    }

    fn cancel_corner_activity(&mut self) {
        let was_active = self.is_corner_activity_active();
        self.corner_play_state = CornerPlayState::Resting;
        self.is_manual_corner_activity = false;
        self.corner_dock_gaze_target = None;
        if was_active {
            self.perch_state = PerchState::None;
            self.idle_duration = 0.0;
            self.corner_phase_elapsed = 0.0;
            self.corner_next_activity_delay = self.corner_prng.next_double_in(4.5..=7.0);
        }
    }

    fn finish_corner_activity(&mut self) {
        self.corner_play_state = CornerPlayState::Resting;
        self.is_manual_corner_activity = false;
        self.corner_dock_gaze_target = None;
        self.perch_state = PerchState::None;
        self.idle_duration = 0.0;
        self.corner_phase_elapsed = 0.0;
        self.corner_next_activity_delay = self.corner_prng.next_double_in(4.8..=7.6);
        let dist_home =
            (self.corner_anchor.x - self.position.x).hypot(self.corner_anchor.y - self.position.y);
        if dist_home > 4.5 {
            self.is_running_mode = dist_home >= 165.0;
            let clip = if self.is_running_mode { CatClip::Run } else { CatClip::Walk };
            self.switch_clip(clip, 0.10, 0.0);
        } else {
            self.switch_clip(CatClip::Idle, 0.12, 0.0);
        }
    }

    /// Swift default arguments `quickEntry = false`, `quickExit = false` are explicit here.
    fn make_jump_motion(
        &mut self,
        start: Point,
        end: Point,
        quick_entry: bool,
        quick_exit: bool,
    ) -> JumpMotion {
        let dist = (end.x - start.x).hypot(end.y - start.y);
        // Keep peak height proportional to hop distance so adjacent icon hops feel crisp & lively
        let peak = clamp(22.0 + dist * 0.16, 28.0, 60.0);
        let base_dur = clamp(0.50 + dist * 0.00125, 0.56, 0.80);
        let start_p = if quick_entry { 0.08 } else { 0.0 };
        let end_p = if quick_exit { 0.85 } else { 1.0 };
        let scaled_dur = base_dur * (end_p - start_p);
        self.last_jump_mirrored = !self.last_jump_mirrored;
        JumpMotion {
            start_pos: start,
            end_pos: end,
            duration: scaled_dur.max(0.38),
            peak_height: peak,
            mirror_lead: self.last_jump_mirrored,
            start_progress: start_p,
            end_progress: end_p,
            elapsed: 0.0,
        }
    }

    /// Either launches immediately into `.hopping`/`.returningJump` when already facing `dest_pos`,
    /// or inserts a brief natural `.aiming` pivot so the cat never twists sideways mid-jump.
    fn make_aim_or_hop_stage(
        &mut self,
        dest_pos: Point,
        target_icon_index: Option<i32>,
        is_return: bool,
        quick_entry: bool,
        quick_chain_next: bool,
    ) -> DockHopStage {
        let dx = dest_pos.x - self.position.x;
        let dy = dest_pos.y - self.position.y;
        let desired_yaw = if dx.hypot(dy) > 4.0 { dx.atan2(-dy) } else { self.yaw };
        let yaw_err = Self::shortest_angle_delta(self.yaw, desired_yaw).abs();

        if yaw_err <= 0.22 {
            self.target_yaw = desired_yaw;
            let jump = self.make_jump_motion(self.position, dest_pos, quick_entry, quick_chain_next);
            self.active_jump_peak_height = jump.peak_height;
            self.active_jump_mirrored = jump.mirror_lead;
            self.switch_clip(
                CatClip::Jump,
                if quick_entry { 0.035 } else { 0.06 },
                jump.start_progress * CatClip::Jump.duration(),
            );
            if is_return {
                return DockHopStage::ReturningJump { jump };
            }
            DockHopStage::Hopping {
                jump,
                target_icon_index: target_icon_index.unwrap_or(0),
                quick_chain_next,
            }
        } else {
            self.target_yaw = desired_yaw;
            self.corner_dock_gaze_target = Some(dest_pos);
            if self.current_clip != CatClip::Idle {
                self.switch_clip(CatClip::Idle, 0.08, 0.0);
            }
            DockHopStage::Aiming {
                dest_pos,
                target_icon_index,
                is_return,
                elapsed: 0.0,
                quick_chain: quick_chain_next,
            }
        }
    }

    /// Advances a ballistic quadruped jump:
    /// - Planted crouch coil with subtle back-shift (`u <= takeoffT`)
    /// - Constant-velocity ballistic flight (`takeoffT < u < landT`) matching the gravity parabola in `evaluateJump`
    /// - Smooth constant-deceleration landing cushion slide (`landT <= u <= 0.88`)
    fn step_jump_motion(&mut self, jump: &mut JumpMotion, dt: f64) -> bool {
        jump.elapsed += dt;
        let raw_frac = (jump.elapsed / 0.25_f64.max(jump.duration)).min(1.0);
        let u = jump.start_progress + (jump.end_progress - jump.start_progress) * raw_frac;

        self.active_jump_peak_height = jump.peak_height;
        self.active_jump_mirrored = jump.mirror_lead;
        if self.current_clip != CatClip::Jump {
            self.switch_clip(CatClip::Jump, 0.05, u * CatClip::Jump.duration());
        }
        self.clip_time = u * CatClip::Jump.duration();

        let dx = jump.end_pos.x - jump.start_pos.x;
        let dy = jump.end_pos.y - jump.start_pos.y;
        let total_dist = dx.hypot(dy);
        if total_dist > 4.0 {
            self.target_yaw = dx.atan2(-dy);
        }

        let takeoff_t = CatAnimations::JUMP_TAKEOFF_PROGRESS;
        let land_t = CatAnimations::JUMP_LAND_PROGRESS;
        let settle_t = 0.88;

        if u < takeoff_t {
            self.corner_dock_gaze_target = Some(jump.end_pos);
        } else {
            self.corner_dock_gaze_target = None;
        }

        let horiz_prog: f64;
        if u <= takeoff_t {
            // Subtle backward anticipation weight shift without leaving the takeoff icon
            let c_u = u / 0.01_f64.max(takeoff_t);
            let back_shift = if total_dist > 12.0 {
                -3.0_f64.min(total_dist * 0.025) / total_dist
                    * (c_u * std::f64::consts::PI).sin()
            } else {
                0.0
            };
            horiz_prog = back_shift;
        } else if u < land_t {
            // Constant horizontal ballistic velocity across flight (covering 94% of span before touchdown)
            let air_u = (u - takeoff_t) / (land_t - takeoff_t);
            horiz_prog = 0.94 * air_u;
        } else if u < settle_t {
            // Soft friction deceleration cushion on paws absorbing landing momentum (final 6%)
            let slide_u = (u - land_t) / (settle_t - land_t);
            let decel = 1.0 - (1.0 - slide_u) * (1.0 - slide_u);
            horiz_prog = 0.94 + 0.06 * decel;
        } else {
            horiz_prog = 1.0;
        }

        self.position = Point::new(
            jump.start_pos.x + dx * horiz_prog,
            jump.start_pos.y + dy * horiz_prog,
        );
        self.target_position = jump.end_pos;
        self.current_chase_speed = 0.0;
        raw_frac >= 1.0
    }

    /// Walks or runs smoothly toward `destination` during a Dock play approach, returning remaining distance.
    fn move_toward_corner_target(
        &mut self,
        destination: Point,
        prefer_run: bool,
        speed_multiplier: f64,
        dt: f64,
        scale_factor: f64,
    ) -> f64 {
        self.target_position = destination;
        let dx = destination.x - self.position.x;
        let dy = destination.y - self.position.y;
        let dist = dx.hypot(dy);
        // Swift `guard dist > 1.5 else { ... }` — negated so NaN fails like the guard.
        if !(dist > 1.5) {
            self.position = destination;
            self.current_chase_speed = 0.0;
            return 0.0;
        }

        self.target_yaw = dx.atan2(-dy);
        self.is_running_mode = prefer_run;
        let desired_clip: CatClip = if prefer_run { CatClip::Run } else { CatClip::Walk };
        if self.current_clip != desired_clip {
            self.switch_clip(desired_clip, 0.08, 0.0);
        }

        let base_max = if prefer_run {
            clamp(340.0 + dist * 1.9, 420.0, 680.0)
        } else {
            clamp(140.0 + dist * 3.4, 195.0, 310.0)
        };
        let max_speed = base_max * speed_multiplier * scale_factor;
        let desired_speed = max_speed.min(dist * if prefer_run { 9.5 } else { 8.5 });
        let accel_rate = if desired_speed > self.current_chase_speed {
            16.0
        } else {
            20.0
        };
        self.current_chase_speed += (desired_speed - self.current_chase_speed)
            * (1.0 - (-accel_rate * dt).exp());
        let step = dist.min(self.current_chase_speed * dt);
        self.position = Point::new(
            self.position.x + (dx / dist) * step,
            self.position.y + (dy / dist) * step,
        );
        (dist - step).max(0.0)
    }
}

impl CatStateMachine {
    /// Swift `advanceCornerActivity(dt:scaleFactor:)`.
    ///
    /// The Swift original switches on `cornerPlayState` (a class property) and reassigns it
    /// from within the arms. The Rust port moves the state out with `mem::replace` (leaving
    /// `.resting` in place), advances it in [`Self::advance_dock_hopping`], and writes back
    /// the returned state — identical semantics without holding a borrow across `&mut self`.
    fn advance_corner_activity(&mut self, dt: f64, scale_factor: f64) {
        let state = std::mem::replace(&mut self.corner_play_state, CornerPlayState::Resting);
        let CornerPlayState::DockHopping { sequence, sequence_pos, stage } = state else {
            // `.resting`: nothing to advance; `corner_play_state` is already `.resting`.
            return;
        };
        // Take the environment out so the `&CornerEnvironment` borrow does not conflict with
        // `&mut self`; restored unchanged before returning (see the module docs).
        let taken = self.corner_environment.take();
        let advance = match taken.as_ref() {
            Some(env) if env.is_dock_visible() && !env.dock_icons.is_empty() => {
                self.advance_dock_hopping(env, sequence, sequence_pos, stage, dt, scale_factor)
            }
            _ => {
                self.finish_corner_activity();
                DockHopAdvance::Finished
            }
        };
        self.corner_environment = taken;
        if let DockHopAdvance::State(new_state) = advance {
            self.corner_play_state = new_state;
        }
        // `Finished`: `finish_corner_activity` already reset `corner_play_state` to `.resting`.
    }

    /// The `.dockHopping` case of Swift's `advanceCornerActivity(dt:scaleFactor:)`.
    /// Returns the next state, or [`DockHopAdvance::Finished`] after calling
    /// `finish_corner_activity` (which already reset `corner_play_state` to `.resting`).
    fn advance_dock_hopping(
        &mut self,
        env: &CornerEnvironment,
        sequence: Vec<i32>,
        sequence_pos: usize,
        stage: DockHopStage,
        dt: f64,
        scale_factor: f64,
    ) -> DockHopAdvance {
        // Politely hop off the Dock whenever the user's cursor moves into the Dock zone
        if CornerPlayGeometry::is_pointer_over_dock(self.pointer_position, env.dock_rect, 22.0) {
            match &stage {
                // Swift `break` leaves the inner switch and continues to the main stage switch.
                DockHopStage::ReturningJump { .. } => {}
                DockHopStage::Aiming { is_return, .. } if *is_return => {}
                DockHopStage::ApproachingLaunch { .. } => {
                    self.finish_corner_activity();
                    return DockHopAdvance::Finished;
                }
                _ => {
                    let exit_spot = self.compute_dock_exit_landing(env);
                    let exit_stage = self.make_aim_or_hop_stage(exit_spot, None, true, false, false);
                    return DockHopAdvance::State(CornerPlayState::DockHopping {
                        sequence,
                        sequence_pos,
                        stage: exit_stage,
                    });
                }
            }
        }

        match stage {
            DockHopStage::ApproachingLaunch { launch_pos, icon_index } => {
                let dist = (launch_pos.x - self.position.x).hypot(launch_pos.y - self.position.y);
                let remaining =
                    self.move_toward_corner_target(launch_pos, dist > 135.0, 1.0, dt, scale_factor);
                if remaining <= 7.0 {
                    let safe_idx = icon_index.max(0).min(env.dock_icons.len() as i32 - 1);
                    let dest = CornerPlayGeometry::dock_icon_perch_center(
                        &env.dock_icons[safe_idx as usize],
                        env.dock_orientation,
                        env.screen_frame,
                        self.pixels_per_unit,
                    );
                    let next_stage =
                        self.make_aim_or_hop_stage(dest, Some(safe_idx), false, false, false);
                    DockHopAdvance::State(CornerPlayState::DockHopping {
                        sequence,
                        sequence_pos,
                        stage: next_stage,
                    })
                } else {
                    DockHopAdvance::State(CornerPlayState::DockHopping {
                        sequence,
                        sequence_pos,
                        stage: DockHopStage::ApproachingLaunch { launch_pos, icon_index },
                    })
                }
            }
            DockHopStage::Aiming {
                dest_pos,
                target_icon_index,
                is_return,
                mut elapsed,
                quick_chain,
            } => {
                elapsed += dt;
                self.current_chase_speed = 0.0;
                self.target_position = self.position;
                self.corner_dock_gaze_target = Some(dest_pos);

                let live_dest: Point = match (is_return, target_icon_index) {
                    (false, Some(idx)) => {
                        let safe_idx = idx.max(0).min(env.dock_icons.len() as i32 - 1);
                        CornerPlayGeometry::dock_icon_perch_center(
                            &env.dock_icons[safe_idx as usize],
                            env.dock_orientation,
                            env.screen_frame,
                            self.pixels_per_unit,
                        )
                    }
                    _ => dest_pos,
                };

                let dx = live_dest.x - self.position.x;
                let dy = live_dest.y - self.position.y;
                if dx.hypot(dy) > 4.0 {
                    self.target_yaw = dx.atan2(-dy);
                }
                if self.current_clip != CatClip::Idle {
                    self.switch_clip(CatClip::Idle, 0.08, 0.0);
                }

                let yaw_err = Self::shortest_angle_delta(self.yaw, self.target_yaw).abs();
                let min_aim_time = if quick_chain { 0.05 } else { 0.10 };
                if (yaw_err < 0.15 && elapsed >= min_aim_time) || elapsed >= 0.28 {
                    let jump = self.make_jump_motion(
                        self.position,
                        live_dest,
                        false,
                        quick_chain && !is_return,
                    );
                    self.active_jump_peak_height = jump.peak_height;
                    self.active_jump_mirrored = jump.mirror_lead;
                    self.switch_clip(
                        CatClip::Jump,
                        0.05,
                        jump.start_progress * CatClip::Jump.duration(),
                    );
                    if is_return {
                        DockHopAdvance::State(CornerPlayState::DockHopping {
                            sequence,
                            sequence_pos,
                            stage: DockHopStage::ReturningJump { jump },
                        })
                    } else {
                        let safe_idx = target_icon_index
                            .unwrap_or(0)
                            .max(0)
                            .min(env.dock_icons.len() as i32 - 1);
                        DockHopAdvance::State(CornerPlayState::DockHopping {
                            sequence,
                            sequence_pos,
                            stage: DockHopStage::Hopping {
                                jump,
                                target_icon_index: safe_idx,
                                quick_chain_next: quick_chain,
                            },
                        })
                    }
                } else {
                    DockHopAdvance::State(CornerPlayState::DockHopping {
                        sequence,
                        sequence_pos,
                        stage: DockHopStage::Aiming {
                            dest_pos: live_dest,
                            target_icon_index,
                            is_return,
                            elapsed,
                            quick_chain,
                        },
                    })
                }
            }
            DockHopStage::Hopping { mut jump, target_icon_index, quick_chain_next } => {
                if self.step_jump_motion(&mut jump, dt) {
                    let has_next = sequence_pos + 1 < sequence.len();
                    if quick_chain_next && has_next {
                        let next_idx = sequence[sequence_pos + 1]
                            .max(0)
                            .min(env.dock_icons.len() as i32 - 1);
                        let next_dest = CornerPlayGeometry::dock_icon_perch_center(
                            &env.dock_icons[next_idx as usize],
                            env.dock_orientation,
                            env.screen_frame,
                            self.pixels_per_unit,
                        );
                        let dx = next_dest.x - self.position.x;
                        let dy = next_dest.y - self.position.y;
                        let next_yaw = if dx.hypot(dy) > 4.0 { dx.atan2(-dy) } else { self.yaw };
                        let dwell = self.corner_prng.next_double_in(0.05..=0.11);
                        DockHopAdvance::State(CornerPlayState::DockHopping {
                            sequence,
                            sequence_pos,
                            stage: DockHopStage::PerchedOnIcon {
                                icon_index: target_icon_index,
                                elapsed: 0.0,
                                dwell_duration: dwell,
                                action: DockPerchAction::QuickBounce { facing_yaw: next_yaw },
                                quick_streak: 1,
                            },
                        })
                    } else {
                        let facing_yaw: f64 =
                            if self.corner_prng.next_double() < 0.5 { -0.48 } else { 0.42 };
                        let roll_choice = self.corner_prng.next_double();
                        let action: DockPerchAction;
                        let dwell: f64;
                        if roll_choice < 0.40 {
                            let paw_clip: CatClip = if self.corner_prng.next_double() < 0.5 {
                                CatClip::LeftPaw
                            } else {
                                CatClip::RightPaw
                            };
                            action = DockPerchAction::PawSwat {
                                clip: paw_clip,
                                fired: false,
                                facing_yaw,
                            };
                            dwell = self.corner_prng.next_double_in(0.72..=1.05);
                        } else if roll_choice < 0.70 {
                            action = DockPerchAction::SitProudly { facing_yaw };
                            dwell = self.corner_prng.next_double_in(0.90..=1.38);
                        } else {
                            action = DockPerchAction::LookAround { facing_yaw };
                            dwell = self.corner_prng.next_double_in(0.52..=0.88);
                        }
                        self.switch_clip(CatClip::Idle, 0.08, 0.0);
                        DockHopAdvance::State(CornerPlayState::DockHopping {
                            sequence,
                            sequence_pos,
                            stage: DockHopStage::PerchedOnIcon {
                                icon_index: target_icon_index,
                                elapsed: 0.0,
                                dwell_duration: dwell,
                                action,
                                quick_streak: 0,
                            },
                        })
                    }
                } else {
                    DockHopAdvance::State(CornerPlayState::DockHopping {
                        sequence,
                        sequence_pos,
                        stage: DockHopStage::Hopping { jump, target_icon_index, quick_chain_next },
                    })
                }
            }
            DockHopStage::PerchedOnIcon {
                icon_index,
                mut elapsed,
                dwell_duration,
                mut action,
                quick_streak,
            } => {
                elapsed += dt;
                let safe_idx = icon_index.max(0).min(env.dock_icons.len() as i32 - 1);
                let live_perch = CornerPlayGeometry::dock_icon_perch_center(
                    &env.dock_icons[safe_idx as usize],
                    env.dock_orientation,
                    env.screen_frame,
                    self.pixels_per_unit,
                );
                self.target_position = live_perch;
                let p_dx = live_perch.x - self.position.x;
                let p_dy = live_perch.y - self.position.y;
                if p_dx.hypot(p_dy) > 0.35 && p_dx.hypot(p_dy) <= 60.0 {
                    let alpha = 1.0 - (-10.0 * dt).exp();
                    self.position = Point::new(
                        self.position.x + p_dx * alpha,
                        self.position.y + p_dy * alpha,
                    );
                }
                self.current_chase_speed = 0.0;

                let mut swat_still_running = false;
                let mut is_quick_bounce = false;
                match &mut action {
                    DockPerchAction::QuickBounce { facing_yaw } => {
                        is_quick_bounce = true;
                        self.target_yaw = *facing_yaw;
                    }
                    DockPerchAction::LookAround { facing_yaw } => {
                        self.target_yaw = *facing_yaw;
                        if self.current_clip != CatClip::Idle {
                            self.switch_clip(CatClip::Idle, 0.08, 0.0);
                        }
                    }
                    DockPerchAction::SitProudly { facing_yaw } => {
                        self.target_yaw = *facing_yaw;
                        if elapsed >= 0.14 && self.current_clip != CatClip::Sit {
                            self.switch_clip(CatClip::Sit, 0.24, 0.0);
                        }
                    }
                    DockPerchAction::PawSwat { clip, fired, facing_yaw } => {
                        self.target_yaw = *facing_yaw;
                        if !*fired && elapsed >= 0.14 {
                            // Swift reassigns `action = .pawSwat(clip:fired:true:facingYaw:)`.
                            *fired = true;
                            self.switch_clip(*clip, 0.04, 0.0);
                            swat_still_running = true;
                        } else if *fired && self.current_clip == *clip {
                            if self.clip_time >= clip.duration() {
                                self.switch_clip(CatClip::Idle, 0.08, 0.0);
                            } else {
                                swat_still_running = true;
                            }
                        }
                    }
                }

                if elapsed >= dwell_duration && !swat_still_running {
                    let next_pos = sequence_pos + 1;
                    if next_pos < sequence.len() {
                        let next_icon_idx = sequence[next_pos]
                            .max(0)
                            .min(env.dock_icons.len() as i32 - 1);
                        let next_dest = CornerPlayGeometry::dock_icon_perch_center(
                            &env.dock_icons[next_icon_idx as usize],
                            env.dock_orientation,
                            env.screen_frame,
                            self.pixels_per_unit,
                        );
                        // Chain smoothly into another quick bounce when continuing in the same direction
                        let can_chain_further: bool;
                        if next_pos + 1 < sequence.len() && quick_streak < 2 {
                            let step1 = next_icon_idx - safe_idx;
                            let step2 = sequence[next_pos + 1] - next_icon_idx;
                            let same_dir = (step1 * step2) > 0;
                            // Short-circuit matches Swift: the PRNG draw only happens if `same_dir`.
                            can_chain_further = same_dir && self.corner_prng.next_double() < 0.62;
                        } else {
                            can_chain_further = false;
                        }
                        let next_stage = self.make_aim_or_hop_stage(
                            next_dest,
                            Some(next_icon_idx),
                            false,
                            is_quick_bounce,
                            can_chain_further,
                        );
                        DockHopAdvance::State(CornerPlayState::DockHopping {
                            sequence,
                            sequence_pos: next_pos,
                            stage: next_stage,
                        })
                    } else {
                        let exit_spot = self.compute_dock_exit_landing(env);
                        let exit_stage =
                            self.make_aim_or_hop_stage(exit_spot, None, true, false, false);
                        DockHopAdvance::State(CornerPlayState::DockHopping {
                            sequence,
                            sequence_pos,
                            stage: exit_stage,
                        })
                    }
                } else {
                    // Swift re-emits `.perchedOnIcon(iconIndex: safeIdx, ...)` (the clamped index).
                    DockHopAdvance::State(CornerPlayState::DockHopping {
                        sequence,
                        sequence_pos,
                        stage: DockHopStage::PerchedOnIcon {
                            icon_index: safe_idx,
                            elapsed,
                            dwell_duration,
                            action,
                            quick_streak,
                        },
                    })
                }
            }
            DockHopStage::ReturningJump { mut jump } => {
                if self.step_jump_motion(&mut jump, dt) {
                    self.finish_corner_activity();
                    DockHopAdvance::Finished
                } else {
                    DockHopAdvance::State(CornerPlayState::DockHopping {
                        sequence,
                        sequence_pos,
                        stage: DockHopStage::ReturningJump { jump },
                    })
                }
            }
        }
    }

    fn compute_dock_exit_landing(&self, env: &CornerEnvironment) -> Point {
        let safe = TypingAvoidanceGeometry::safe_screen_bounds(
            env.screen_visible_frame,
            self.pixels_per_unit,
        );
        let blended_x = self.position.x + (self.corner_anchor.x - self.position.x) * 0.32;
        let raw_target: Point = match env.dock_orientation {
            DockOrientation::Bottom => {
                Point::new(blended_x, (safe.min_y() + 12.0).max(self.corner_anchor.y))
            }
            DockOrientation::Left => Point::new(
                safe.min_x() + 36.0,
                self.position.y + (self.corner_anchor.y - self.position.y) * 0.32,
            ),
            DockOrientation::Right => Point::new(
                safe.max_x() - 36.0,
                self.position.y + (self.corner_anchor.y - self.position.y) * 0.32,
            ),
        };
        // Keep the single exit jump comfortably within ~150pt so the landing arc looks athletic and natural
        let dx = raw_target.x - self.position.x;
        let dy = raw_target.y - self.position.y;
        let dist = dx.hypot(dy);
        let clamped_point: Point = if dist > 150.0 {
            let scale = 150.0 / dist;
            Point::new(self.position.x + dx * scale, self.position.y + dy * scale)
        } else {
            raw_target
        };
        Point::new(
            clamped_point.x.max(safe.min_x()).min(safe.max_x()).round(),
            clamped_point.y.max(safe.min_y()).min(safe.max_y()).round(),
        )
    }

    fn handle_follow_mode_transition(&mut self, old_mode: CursorFollowMode, new_mode: CursorFollowMode) {
        let preserving_recall_pounce = old_mode == CursorFollowMode::CornerRest
            && new_mode != CursorFollowMode::CornerRest
            && self.pending_corner_recall_pounce;
        self.cancel_corner_activity();
        self.corner_scheduler.reset();
        self.corner_wants_nap = false;
        self.corner_next_activity_delay = self.corner_prng.next_double_in(3.4..=4.8);
        self.is_avoiding_typing_input = false;
        self.typing_avoidance_zone = None;
        self.typing_avoidance_anchor = None;
        self.typing_avoidance_idle_clock = 0.0;
        self.pending_corner_recall_activation = false;
        self.pending_corner_recall_pounce = false;
        self.corner_recall_track_time = 0.0;
        self.previous_pointer_position = self.pointer_position;
        self.smoothed_pointer_speed = 0.0;
        self.motion_samples.clear();
        self.is_fascinated_tracking = false;
        self.is_pouncing = preserving_recall_pounce;
        self.pending_click = None;
        self.is_autonomous_corner_wake = false;

        if new_mode == CursorFollowMode::CornerRest {
            self.is_left_mouse_down = false;
            self.is_dragging = false;
            self.drag_speed = 0.0;
            self.stop_roll_immediately();
            self.corner_phase_elapsed = 0.0;

            let dist = (self.corner_anchor.x - self.position.x)
                .hypot(self.corner_anchor.y - self.position.y);
            if dist > 4.5 {
                self.perch_state = PerchState::None;
                self.idle_duration = 0.0;
                self.is_drowsy_sitting = false;
                if self.current_clip == CatClip::Sleep
                    || self.current_clip == CatClip::LieDown
                    || self.current_clip == CatClip::Drag
                    || self.current_clip == CatClip::Roll
                    || self.active_one_shot == Some(CatClip::WakeUp)
                {
                    self.active_one_shot = None;
                    self.is_running_mode = dist >= 90.0;
                    self.run_momentum_hold = if self.is_running_mode { 0.20 } else { 0.0 };
                    let clip = if self.is_running_mode { CatClip::Run } else { CatClip::Walk };
                    self.switch_clip(clip, 0.08, 0.0);
                }
            } else if self.current_clip == CatClip::Drag || self.current_clip == CatClip::Roll {
                self.switch_clip(CatClip::Idle, 0.10, 0.0);
            }
        } else if old_mode == CursorFollowMode::CornerRest {
            self.idle_duration = 0.0;
            self.corner_phase_elapsed = 0.0;
            self.is_drowsy_sitting = false;
            self.perch_state = PerchState::None;

            if self.current_clip == CatClip::Sleep
                || self.current_clip == CatClip::LieDown
                || self.active_one_shot == Some(CatClip::WakeUp)
            {
                self.active_one_shot = None;
            }
            if preserving_recall_pounce {
                self.is_running_mode = true;
                self.run_momentum_hold = self.run_momentum_hold.max(0.35);
                if self.current_clip != CatClip::Run {
                    self.switch_clip(CatClip::Run, 0.05, 0.0);
                }
                return;
            }
            let target = Self::compute_aligned_body_center(
                self.pointer_position,
                CatClip::Idle,
                self.yaw,
                new_mode,
                self.pixels_per_unit,
            );
            let dist = (target.x - self.position.x).hypot(target.y - self.position.y);
            if dist > 16.0 {
                self.is_running_mode = dist >= 64.0;
                self.run_momentum_hold = if self.is_running_mode { 0.22 } else { 0.0 };
                let clip = if self.is_running_mode { CatClip::Run } else { CatClip::Walk };
                self.switch_clip(clip, 0.08, 0.0);
            } else if self.current_clip == CatClip::Sleep || self.current_clip == CatClip::LieDown {
                self.switch_clip(CatClip::Idle, 0.10, 0.0);
            }
        }
    }

    fn is_pointer_near_corner_cat(&self, point: Point) -> bool {
        if self.current_clip == CatClip::Jump {
            return false;
        }
        let visual_center = Point::new(self.position.x, self.position.y - self.pixels_per_unit * 0.15);
        let hit_radius = 32.0_f64.max(self.pixels_per_unit * 0.90);
        (point.x - visual_center.x).hypot(point.y - visual_center.y) <= hit_radius
    }

    fn trigger_corner_in_place_tap(&mut self, clip: CatClip, intensity: f32) {
        self.cancel_corner_activity();
        self.idle_duration = 0.0;
        self.corner_phase_elapsed = 0.0;
        self.corner_recall_track_time = 0.0;
        self.pending_corner_recall_activation = false;
        self.pending_corner_recall_pounce = false;
        self.is_autonomous_corner_wake = false;
        self.is_drowsy_sitting = false;
        self.is_fascinated_tracking = false;
        self.is_pouncing = false;
        self.pending_click = None;
        self.stop_roll_immediately();
        self.trigger_one_shot(clip, true, 0.03, 0.0);
        self.pending_cues.push(CatSoundCue::PawTap { intensity });
    }

    fn compute_motion_window_stats(&self) -> Option<MotionWindowStats> {
        if self.motion_samples.len() < 6 {
            return None;
        }

        let mut reversals = 0;
        let mut last_dir: Option<(f64, f64)> = None;
        let mut total_path = 0.0;
        let mut last_stroke_start = self.motion_samples[0].position;
        let mut min_x = self.motion_samples[0].position.x;
        let mut max_x = min_x;
        let mut min_y = self.motion_samples[0].position.y;
        let mut max_y = min_y;

        for i in 1..self.motion_samples.len() {
            let prev = self.motion_samples[i - 1];
            let curr = self.motion_samples[i];
            let cx = curr.position.x;
            let cy = curr.position.y;
            min_x = min_x.min(cx);
            max_x = max_x.max(cx);
            min_y = min_y.min(cy);
            max_y = max_y.max(cy);

            total_path += (cx - prev.position.x).hypot(cy - prev.position.y);

            let stroke_x = cx - last_stroke_start.x;
            let stroke_y = cy - last_stroke_start.y;
            let stroke_len = stroke_x.hypot(stroke_y);
            if stroke_len >= 16.0 {
                let dir = (stroke_x / stroke_len, stroke_y / stroke_len);
                if let Some(prev_dir) = last_dir {
                    let dot = prev_dir.0 * dir.0 + prev_dir.1 * dir.1;
                    if dot < -0.45 {
                        reversals += 1;
                    }
                }
                last_dir = Some(dir);
                last_stroke_start = curr.position;
            }
        }

        // Indices are safe: `len >= 6` was checked above (Swift force-unwraps here too).
        let first_time = self.motion_samples[0].time;
        let last_time = self.motion_samples[self.motion_samples.len() - 1].time;
        let span = 0.15_f64.max(last_time - first_time);
        let avg_speed = total_path / span;
        let osc_span = (max_x - min_x).hypot(max_y - min_y);

        Some(MotionWindowStats {
            reversals,
            total_path,
            avg_speed,
            osc_span,
            min_x,
            max_x,
            min_y,
            max_y,
        })
    }

    /// Analyzes cursor motion while resting in the bottom-right corner:
    /// 1. Fast wide-range shake anywhere on screen -> wakes & reuses `isFascinatedTracking`
    ///    left-right head swiveling, then activates cursor-following mode with a pounce.
    /// 2. Gentle rub directly over the cat -> purrs in place without leaving the corner.
    fn analyze_corner_motion(&mut self, dt: f64, raw_pointer_speed: f64) {
        if self.is_fascinated_tracking {
            self.corner_recall_track_time += dt;
            if raw_pointer_speed < 48.0 {
                self.fascinated_still_timer += dt;
            } else {
                self.fascinated_still_timer = 0.0;
            }

            if let Some(stats) = self.compute_motion_window_stats() {
                if stats.reversals >= 1 {
                    self.fascinated_no_reverse_timer = 0.0;
                    let mid_x = (stats.min_x + stats.max_x) * 0.5;
                    let mid_y = (stats.min_y + stats.max_y) * 0.5;
                    let alpha = 1.0 - (-6.0 * dt).exp();
                    self.corner_wave_center_x += (mid_x - self.corner_wave_center_x) * alpha;
                    self.corner_wave_center_y += (mid_y - self.corner_wave_center_y) * alpha;
                    let axis_span = if self.corner_wave_uses_vertical_axis {
                        stats.max_y - stats.min_y
                    } else {
                        stats.max_x - stats.min_x
                    };
                    let target_half = 70.0_f64.max(axis_span * 0.5);
                    self.corner_wave_half_span += (target_half - self.corner_wave_half_span) * alpha;
                } else {
                    self.fascinated_no_reverse_timer += dt;
                }
            } else {
                self.fascinated_no_reverse_timer += dt;
            }

            let user_stopped_waving = self.corner_recall_track_time >= 0.45
                && (self.fascinated_still_timer >= 0.12 || self.fascinated_no_reverse_timer >= 0.35);
            let continuous_shake_complete = self.corner_recall_track_time >= 1.25;
            if user_stopped_waving || continuous_shake_complete {
                self.finish_corner_recall_into_follow();
            }
            return;
        }

        if self.shake_cooldown > 0.0 {
            return;
        }
        let Some(stats) = self.compute_motion_window_stats() else {
            return;
        };

        // 1. Fast wide-range shake -> wake & enter reused left-right head-tracking before activating follow
        let can_interrupt_for_recall = self.active_one_shot.is_none()
            || self.active_one_shot == Some(CatClip::LieDown)
            || self.active_one_shot == Some(CatClip::WakeUp);
        if can_interrupt_for_recall
            && stats.reversals >= 3
            && stats.osc_span >= 180.0
            && stats.total_path >= 450.0
            && stats.avg_speed >= 900.0
        {
            self.cancel_corner_activity();
            self.active_one_shot = None;
            self.is_autonomous_corner_wake = false;
            self.is_fascinated_tracking = true;
            self.is_pouncing = false;
            self.is_running_mode = false;
            self.idle_duration = 0.0;
            self.corner_phase_elapsed = 0.0;
            self.is_drowsy_sitting = false;
            self.drowsy_sit_factor = 0.0;
            self.fascinated_still_timer = 0.0;
            self.fascinated_no_reverse_timer = 0.0;
            self.corner_recall_track_time = 0.0;
            self.corner_wave_center_x = (stats.min_x + stats.max_x) * 0.5;
            self.corner_wave_center_y = (stats.min_y + stats.max_y) * 0.5;
            let span_x = stats.max_x - stats.min_x;
            let span_y = stats.max_y - stats.min_y;
            self.corner_wave_uses_vertical_axis = span_x < 50.0 && span_y >= 80.0;
            self.corner_wave_half_span = 70.0_f64.max(
                (if self.corner_wave_uses_vertical_axis { span_y } else { span_x }) * 0.5,
            );
            self.target_yaw = -0.28;
            self.switch_clip(CatClip::Idle, 0.08, 0.0);
            return;
        }

        // 2. Gentle rub directly over the cat -> purr in place
        if self.config.react_to_shake
            && self.active_one_shot != Some(CatClip::SpinAndFall)
            && self.active_one_shot != Some(CatClip::PurrAndTurn)
            && (self.perch_state == PerchState::Settled || self.is_corner_activity_active())
            && self.is_pointer_near_corner_cat(self.pointer_position)
            && stats.reversals >= 3
            && stats.osc_span <= 90.0
            && stats.total_path >= 120.0
            && stats.avg_speed >= 220.0
        {
            self.cancel_corner_activity();
            self.shake_cooldown = 2.0;
            self.idle_duration = 0.0;
            self.corner_phase_elapsed = 0.0;
            self.is_autonomous_corner_wake = false;
            self.is_drowsy_sitting = false;
            self.stop_roll_immediately();
            self.motion_samples.clear();
            self.trigger_one_shot_default(CatClip::PurrAndTurn, true);
            self.pending_cues.push(CatSoundCue::Purr);
        }
    }

    fn finish_corner_recall_into_follow(&mut self) {
        self.is_fascinated_tracking = false;
        self.corner_recall_track_time = 0.0;
        self.fascinated_still_timer = 0.0;
        self.fascinated_no_reverse_timer = 0.0;
        self.shake_cooldown = 1.6;
        self.motion_samples.clear();
        self.perch_state = PerchState::None;
        self.idle_duration = 0.0;
        self.corner_phase_elapsed = 0.0;
        self.is_drowsy_sitting = false;
        self.is_autonomous_corner_wake = false;
        self.is_pouncing = true;
        self.is_running_mode = true;
        self.run_momentum_hold = 0.35;
        self.pending_corner_recall_activation = true;
        self.pending_corner_recall_pounce = true;
        self.switch_clip(CatClip::Run, 0.05, 0.0);
    }

    fn enter_lie_down(&mut self, from_sitting: bool, drowsy_factor: f64) {
        let start_progress =
            if from_sitting { CatAnimations::LIE_DOWN_SEATED_PROGRESS } else { 0.0 };
        let eye_cap: Option<f64> = if from_sitting && drowsy_factor > 0.01 {
            Some(1.0 - 0.58 * drowsy_factor)
        } else {
            None
        };
        self.trigger_one_shot(
            CatClip::LieDown,
            true,
            if from_sitting { 0.18 } else { 0.10 },
            start_progress * CatClip::LieDown.duration(),
        );
        self.lie_down_eye_cap = eye_cap;
    }

    fn stop_roll_immediately(&mut self) {
        self.roll_stage = RollStage::Inactive;
        self.roll_curl = 0.0;
        self.roll_angle = 0.0;
        self.roll_angular_velocity = 0.0;
        self.roll_landing_bounce = 0.0;
        self.scroll_idle_timer = 0.0;
    }

    /// Swift default arguments `blendDuration = 0.10`, `initialClipTime = 0.0` — see
    /// [`Self::trigger_one_shot_default`].
    fn trigger_one_shot(
        &mut self,
        clip: CatClip,
        interruptible: bool,
        blend_duration: f64,
        initial_clip_time: f64,
    ) {
        if !interruptible && self.active_one_shot.is_some() {
            return;
        }
        self.active_one_shot = Some(clip);
        self.switch_clip(clip, blend_duration, initial_clip_time);
    }

    /// `triggerOneShot(_:interruptible:)` with the Swift default arguments
    /// `blendDuration = 0.10`, `initialClipTime = 0.0`.
    fn trigger_one_shot_default(&mut self, clip: CatClip, interruptible: bool) {
        self.trigger_one_shot(clip, interruptible, 0.10, 0.0);
    }

    /// Swift default arguments `blendDuration = 0.10`, `initialClipTime = 0.0` — see
    /// [`Self::switch_clip_default`].
    fn switch_clip(&mut self, new_clip: CatClip, blend_duration: f64, initial_clip_time: f64) {
        self.previous_pose = self.last_evaluated_pose;
        self.blend_progress = 0.0;
        self.active_blend_duration = blend_duration;
        if new_clip != CatClip::Sit {
            self.drowsy_sit_factor = 0.0;
        }
        if new_clip != CatClip::LieDown {
            self.lie_down_eye_cap = None;
        }
        self.current_clip = new_clip;
        self.clip_time = initial_clip_time;
    }

    /// `switchClip(to:)` with the Swift default arguments
    /// `blendDuration = 0.10`, `initialClipTime = 0.0`.
    fn switch_clip_default(&mut self, new_clip: CatClip) {
        self.switch_clip(new_clip, 0.10, 0.0);
    }

    fn record_motion_sample(&mut self, position: Point, speed: f64) {
        self.motion_samples.push(MotionSample { time: self.clock, position, speed });
        let cutoff = self.clock - 0.62;
        // Swift: `while let first = motionSamples.first, first.time < cutoff { removeFirst() }`.
        while let Some(first) = self.motion_samples.first() {
            if first.time < cutoff {
                self.motion_samples.remove(0);
            } else {
                break;
            }
        }
    }

    /// 3-tier back-and-forth oscillation analyzer:
    /// 1. Frantic high-speed shake -> `Spin and fall` (dizzy stars)
    /// 2. Tight gentle rub over cat -> `Purr and turn` (hearts & purring)
    /// 3. Wide medium-fast left-right teasing -> `Fascinated Head-Tracking` (planted body + head tracks cursor -> pounces on stop!)
    fn analyze_oscillation_and_shake(&mut self, dt: f64, raw_pointer_speed: f64) {
        // Check exit condition first if already in fascinated head-tracking mode!
        if self.is_fascinated_tracking {
            if raw_pointer_speed < 48.0 {
                self.fascinated_still_timer += dt;
            } else {
                self.fascinated_still_timer = 0.0;
            }

            let dist_to_cursor = (self.pointer_position.x - self.position.x)
                .hypot(self.pointer_position.y - self.position.y);
            // Exit immediately into explosive pounce once cursor stops waving (or leaves far without reversing)!
            if self.fascinated_still_timer >= 0.085
                || (dist_to_cursor > 360.0 && self.fascinated_no_reverse_timer > 0.30)
            {
                self.is_fascinated_tracking = false;
                self.fascinated_still_timer = 0.0;
                self.fascinated_no_reverse_timer = 0.0;
                self.motion_samples.clear();
                self.perch_state = PerchState::None;
                if dist_to_cursor >= 24.0 {
                    self.is_pouncing = true;
                    self.is_running_mode = true;
                    self.run_momentum_hold = 0.28;
                    self.switch_clip(CatClip::Run, 0.05, 0.0);
                }
                return;
            }
        }

        if self.active_one_shot == Some(CatClip::SpinAndFall)
            || self.active_one_shot == Some(CatClip::PurrAndTurn)
        {
            return;
        }
        if self.motion_samples.len() < 6 {
            return;
        }

        let mut reversals = 0;
        let mut last_dir: Option<(f64, f64)> = None;
        let mut total_path = 0.0;
        let mut last_stroke_start = self.motion_samples[0].position;
        let mut min_x = self.motion_samples[0].position.x;
        let mut max_x = min_x;
        let mut min_y = self.motion_samples[0].position.y;
        let mut max_y = min_y;

        for i in 1..self.motion_samples.len() {
            let prev = self.motion_samples[i - 1];
            let curr = self.motion_samples[i];
            let cx = curr.position.x;
            let cy = curr.position.y;
            min_x = min_x.min(cx);
            max_x = max_x.max(cx);
            min_y = min_y.min(cy);
            max_y = max_y.max(cy);

            let seg_x = cx - prev.position.x;
            let seg_y = cy - prev.position.y;
            total_path += seg_x.hypot(seg_y);

            let stroke_x = cx - last_stroke_start.x;
            let stroke_y = cy - last_stroke_start.y;
            let stroke_len = stroke_x.hypot(stroke_y);
            if stroke_len >= 16.0 {
                let dir = (stroke_x / stroke_len, stroke_y / stroke_len);
                if let Some(prev_dir) = last_dir {
                    let dot = prev_dir.0 * dir.0 + prev_dir.1 * dir.1;
                    if dot < -0.45 {
                        reversals += 1;
                    }
                }
                last_dir = Some(dir);
                last_stroke_start = curr.position;
            }
        }

        if self.is_fascinated_tracking {
            if reversals >= 1 {
                self.fascinated_no_reverse_timer = 0.0;
            } else {
                self.fascinated_no_reverse_timer += dt;
            }
        }

        // Indices are safe: `len >= 6` was checked above (Swift force-unwraps here too).
        let first_time = self.motion_samples[0].time;
        let last_time = self.motion_samples[self.motion_samples.len() - 1].time;
        let span = 0.15_f64.max(last_time - first_time);
        let avg_speed = total_path / span;
        let osc_span = (max_x - min_x).hypot(max_y - min_y);

        // Tier 3: Vigorous frantic shake -> Spin and fall (can upgrade even out of fascinated watch!)
        if self.config.react_to_shake
            && self.shake_cooldown <= 0.0
            && reversals >= 4
            && total_path >= 520.0
            && avg_speed >= 1350.0
        {
            self.shake_cooldown = 2.2;
            self.is_fascinated_tracking = false;
            self.is_pouncing = false;
            self.stop_roll_immediately();
            self.motion_samples.clear();
            self.trigger_one_shot_default(CatClip::SpinAndFall, true);
            self.pending_cues.push(CatSoundCue::SpinDizzy);
            return;
        }

        // Tier 1: Tight small rub over the cat -> Purr and turn
        if self.config.react_to_shake
            && self.shake_cooldown <= 0.0
            && !self.is_fascinated_tracking
            && reversals >= 3
            && osc_span <= 80.0
            && total_path >= 120.0
            && total_path < 520.0
            && avg_speed >= 220.0
        {
            self.shake_cooldown = 2.0;
            self.stop_roll_immediately();
            self.motion_samples.clear();
            self.trigger_one_shot_default(CatClip::PurrAndTurn, true);
            self.pending_cues.push(CatSoundCue::Purr);
            return;
        }

        // Tier 2: Wider medium-fast left-right teasing -> Planted Fascinated Head-Tracking (`sheet_G` row 1!)
        if !self.is_fascinated_tracking
            && self.shake_cooldown <= 0.0
            && self.active_one_shot.is_none()
            && reversals >= 2
            && osc_span >= 85.0
            && avg_speed >= 360.0
            && avg_speed < 1450.0
        {
            self.is_fascinated_tracking = true;
            self.is_pouncing = false;
            self.is_running_mode = false;
            self.perch_state = PerchState::None;
            self.idle_duration = 0.0;
            self.is_drowsy_sitting = false;
            self.fascinated_still_timer = 0.0;
            self.fascinated_no_reverse_timer = 0.0;
            // Bias planted stance toward viewer-front 3/4 so both golden eyes clearly track left & right!
            if Self::shortest_angle_delta(self.yaw, 0.0).abs() > 1.35 {
                self.target_yaw = if self.yaw >= 0.0 { 0.35 } else { -0.35 };
            }
            self.switch_clip(CatClip::Idle, 0.08, 0.0);
        }
    }
}

impl CatStateMachine {
    // MARK: - Ground-Plane Kinematics, Foot-Pinning (`X()`) & Gaze (`MA()`)

    fn screen_pos_to_ground_rig(&self, screen_center: Point) -> GroundPoint {
        let rig_s = CatProjection::rig_scale(self.pixels_per_unit);
        let sin_e = CatRigSpec::sin_elev();
        let anchor_y = screen_center.y - self.pixels_per_unit * CatProjection::RENDER_ANCHOR_Y_FACTOR;
        GroundPoint { x: screen_center.x / rig_s, z: -anchor_y / (rig_s * sin_e) }
    }

    fn ground_rig_to_screen_pos(&self, gx: f64, gz: f64) -> Point {
        let rig_s = CatProjection::rig_scale(self.pixels_per_unit);
        let sin_e = CatRigSpec::sin_elev();
        let anchor_x = gx * rig_s;
        let anchor_y = -gz * rig_s * sin_e;
        Point::new(anchor_x, anchor_y + self.pixels_per_unit * CatProjection::RENDER_ANCHOR_Y_FACTOR)
    }

    fn pointer_to_ground_rig(&self, pointer: Point) -> GroundPoint {
        let extra = self.follow_mode.offset_points();
        let scale_factor = self.pixels_per_unit / 34.0;
        let target_pt =
            Point::new(pointer.x + extra.x * scale_factor, pointer.y + extra.y * scale_factor);
        let rig_s = CatProjection::rig_scale(self.pixels_per_unit);
        let sin_e = CatRigSpec::sin_elev();
        GroundPoint { x: target_pt.x / rig_s, z: -target_pt.y / (rig_s * sin_e) }
    }

    fn raw_screen_point_to_ground_rig(&self, point: Point) -> GroundPoint {
        let rig_s = CatProjection::rig_scale(self.pixels_per_unit);
        let sin_e = CatRigSpec::sin_elev();
        GroundPoint { x: point.x / rig_s, z: -point.y / (rig_s * sin_e) }
    }

    fn reset_foot_trackers(&mut self) {
        self.feet = [None, None, None, None];
    }

    /// Critically damped yaw spring ported from `controller.js` (`G()`, `pA.turn = 21, turnMax = 17`).
    fn advance_yaw_critically_damped(&mut self, goal: f64, dt: f64) {
        let mut delta = Self::shortest_angle_delta(self.yaw, goal);
        if delta.abs() > 2.6 && self.yaw_turn_sign == 0.0 {
            self.yaw_turn_sign = if self.yaw.sin() > 0.0 { -1.0 } else { 1.0 };
        }
        if delta.abs() > 2.4
            && self.yaw_turn_sign != 0.0
            && (if delta >= 0.0 { 1.0 } else { -1.0 }) != self.yaw_turn_sign
        {
            delta += (std::f64::consts::PI * 2.0) * self.yaw_turn_sign;
        } else {
            self.yaw_turn_sign = if delta.abs() > 0.6 {
                if delta >= 0.0 { 1.0 } else { -1.0 }
            } else {
                0.0
            };
        }
        let turn_gain = 21.0;
        let accel = turn_gain * turn_gain * delta - 2.0 * turn_gain * self.yaw_velocity;
        self.yaw_velocity = clamp(self.yaw_velocity + accel * dt, -17.0, 17.0);
        self.yaw = Self::wrap_angle(self.yaw + self.yaw_velocity * dt);
    }

    /// Swift `@inline(__always) private func smoothQuintic(_:)`. Made an associated function
    /// (it never touches `self` in the Swift original either).
    #[inline(always)]
    fn smooth_quintic(x: f64) -> f64 {
        let u = clamp(x, 0.0, 1.0);
        u * u * u * (10.0 + u * (-15.0 + 6.0 * u))
    }

    /// Swift `@inline(__always) private func smoothstep(_:_:_:)`. See [`Self::smooth_quintic`].
    #[inline(always)]
    fn smoothstep(e0: f64, e1: f64, x: f64) -> f64 {
        let u = clamp((x - e0) / (e1 - e0), 0.0, 1.0);
        u * u * (3.0 - 2.0 * u)
    }

    /// Subtle cursor gaze tracking and tail turn follow-through (`MA()` in `controller.js`).
    fn apply_gaze_and_inertia(
        &mut self,
        pose: &mut CatPose,
        dt: f64,
        ground_pos: GroundPoint,
        yaw_vel: f64,
    ) {
        let dock_gaze_target =
            if self.is_corner_rest_mode() { self.corner_dock_gaze_target } else { None };
        let has_dock_gaze = dock_gaze_target.is_some();
        let is_idle_like = (self.current_clip == CatClip::Idle
            || (self.current_clip == CatClip::Walk
                && self.perch_state == PerchState::WalkingToPerch))
            && self.active_one_shot.is_none()
            && !self.is_dragging
            && self.roll_stage == RollStage::Inactive;
        let sit_gaze_weight: f64 = if self.is_avoiding_typing_input { 0.55 } else { 0.25 };
        let target_w: f64 = if is_idle_like || has_dock_gaze {
            1.0
        } else if self.current_clip == CatClip::Sit || self.current_clip == CatClip::Loading {
            sit_gaze_weight
        } else {
            0.0
        };
        self.gaze_weight += (target_w - self.gaze_weight) * (1.0 - (-dt / 0.09).exp());

        // Tail angular inertia spring (4 substeps matching `controller.js`)
        let sub_dt = dt / 4.0;
        let clamped_turn = clamp(yaw_vel, -9.0, 9.0) * 0.075;
        for _ in 0..4 {
            self.tail_turn_lag_v += ((clamped_turn - self.tail_turn_lag_x) * 210.0
                - self.tail_turn_lag_v * 13.0)
                * sub_dt;
            self.tail_turn_lag_x += self.tail_turn_lag_v * sub_dt;
        }
        let tail_lag = 0.75 * (self.tail_turn_lag_x / 0.75).tanh() * self.gaze_weight;
        pose.tail.side -= tail_lag * 0.6;
        pose.tail.curl_side -= tail_lag * 1.5;

        // Gentle cursor / typing-focus / Dock-target gaze when not overridden by fascinated tracking
        if !self.is_fascinated_tracking && self.gaze_weight > 0.01 {
            let ptr_g: GroundPoint = if let Some(dock_target) = dock_gaze_target {
                self.raw_screen_point_to_ground_rig(dock_target)
            } else if self.is_avoiding_typing_input {
                // Swift: `else if isAvoidingTypingInput, let focusPt = typingAvoidanceZone?.focusPoint`.
                match self.typing_avoidance_zone {
                    Some(zone) => self.raw_screen_point_to_ground_rig(zone.focus_point),
                    None => self.pointer_to_ground_rig(self.pointer_position),
                }
            } else {
                self.pointer_to_ground_rig(self.pointer_position)
            };
            let dx = ptr_g.x - ground_pos.x;
            let dz = ptr_g.z - ground_pos.z;
            let dist = dx.hypot(dz);
            let mut want_yaw = 0.0;
            let mut want_ex = 0.0;
            let mut want_ey = 0.0;
            let can_track_gaze = is_idle_like
                || (self.is_avoiding_typing_input && self.current_clip == CatClip::Sit)
                || has_dock_gaze;
            if can_track_gaze && (has_dock_gaze || dist > 0.5 * CatRigSpec::PAW_REACH_RIG_UNITS) {
                let rel = Self::shortest_angle_delta(self.yaw, dx.atan2(dz));
                want_yaw = clamp(rel, -0.85, 0.85) * (if rel.abs() > 2.6 { 0.3 } else { 1.0 });
                want_ex = clamp(rel * 1.4, -1.0, 1.0);
                want_ey = -clamp(
                    (CatRigSpec::PAW_REACH_RIG_UNITS - dist) / CatRigSpec::PAW_REACH_RIG_UNITS,
                    0.0,
                    0.6,
                );
            }
            let alpha = 1.0 - (-dt / 0.055).exp();
            self.gaze_head_yaw += (want_yaw * 0.8 - self.gaze_head_yaw) * alpha;
            self.gaze_eye_x += (want_ex - self.gaze_eye_x) * alpha;
            self.gaze_eye_y += (want_ey - self.gaze_eye_y) * alpha;

            pose.head.yaw += self.gaze_head_yaw * self.gaze_weight;
            pose.head.roll -= self.gaze_head_yaw * 0.12 * self.gaze_weight;
            pose.eyes.look_x =
                clamp(pose.eyes.look_x + self.gaze_eye_x * self.gaze_weight, -1.0, 1.0);
            pose.eyes.look_y =
                clamp(pose.eyes.look_y + self.gaze_eye_y * self.gaze_weight, -1.0, 1.0);
        }
    }

    /// World-space IK foot-pinning & procedural alternating paw-stepping (`X()` in `controller.js`).
    /// Keeps planted feet locked to the floor and lifts each paw in a natural alternating arc
    /// as the cat pivots around the cursor dot to the upper-right perch or settles to rest.
    fn apply_foot_pinning(
        &mut self,
        pose: &mut CatPose,
        dt: f64,
        ground_pos: GroundPoint,
        ground_vel: GroundPoint,
        yaw_vel: f64,
        is_chasing: bool,
    ) {
        let jq = CatRigSpec::sin_elev().powf(0.62);
        let u_yaw = self.yaw + pose.root.yaw;
        let c = u_yaw.cos();
        let s = u_yaw.sin();
        let kx = ground_pos.x + pose.root.x;
        let kz = ground_pos.z + pose.root.z;

        let eligible_clip = (self.current_clip == CatClip::Idle
            || self.current_clip == CatClip::Walk
            || self.current_clip == CatClip::Run
            || self.current_clip == CatClip::Sit
            || self.current_clip == CatClip::Loading)
            && self.active_one_shot.is_none()
            && !self.is_dragging
            && self.roll_stage == RollStage::Inactive;
        let airborne = pose.root.y > 1.2 || !eligible_clip;

        let is_settling = self.smoothed_ground_speed < 14.0
            && yaw_vel.abs() < 0.6
            && !is_chasing
            && self.perch_state != PerchState::WalkingToPerch;
        let body_motion_mag = ground_vel.x.hypot(ground_vel.z * jq) + yaw_vel.abs() * 20.0;
        let base_step_dur = clamp(0.17 - body_motion_mag * 2e-4, 0.09, 0.17);

        let mut in_air_count = 0;
        for f in self.feet.iter().flatten() {
            if f.step.is_some() {
                in_air_count += 1;
            }
        }

        let mut candidates: Vec<(f64, FootId)> = Vec::with_capacity(4);

        for id in FootId::ALL {
            let leg = leg_value(id, pose);
            let bx = kx + leg.x * c + leg.z * s;
            let bz = kz - leg.x * s + leg.z * c;

            let mut track = self.feet[id.index()].unwrap_or_else(|| FootTrack::new(bx, bz, leg.y));
            track.bx = bx;
            track.bz = bz;
            track.curl = leg.curl;

            if airborne || leg.y > 0.9 {
                track.step = None;
                track.down = false;
                let decay = (-dt / if airborne { 0.05 } else { 0.04 }).exp();
                track.rx *= decay;
                track.rz *= decay;
                track.h *= decay;
            } else if let Some(mut step) = track.step {
                step.u = (step.u + dt / step.dur).min(1.0);
                let sq = Self::smoothstep(0.0, 1.0, step.u);
                let retarget_w = if step.target_x.is_none() {
                    1.0
                } else {
                    1.0 - Self::smoothstep(0.35, 0.70, step.u)
                };
                let lead_x = bx + clamp(ground_vel.x * step.dur * 0.6, -14.0, 14.0);
                let lead_z = bz + clamp(ground_vel.z * step.dur * 0.6, -14.0, 14.0);
                // Swift force-unwraps `step.targetX!`/`step.targetZ!` here; the invariant is that
                // `retargetW < 1.0` implies the target is non-nil (`retargetW` is 1.0 when nil),
                // so `unwrap_or(lead)` can never change behavior.
                let new_target_x = if retarget_w >= 1.0 {
                    lead_x
                } else {
                    let tx = step.target_x.unwrap_or(lead_x);
                    tx + (lead_x - tx) * retarget_w
                };
                let new_target_z = if retarget_w >= 1.0 {
                    lead_z
                } else {
                    let tz = step.target_z.unwrap_or(lead_z);
                    tz + (lead_z - tz) * retarget_w
                };
                step.target_x = Some(new_target_x);
                step.target_z = Some(new_target_z);
                let cur_x = step.start_x + (new_target_x - step.start_x) * sq;
                let cur_z = step.start_z + (new_target_z - step.start_z) * sq;
                track.rx = cur_x - bx;
                track.rz = cur_z - bz;
                let arc = (std::f64::consts::PI * step.u).sin();
                track.h = step.lift_height * arc;
                track.curl = track.curl.max(0.5 * arc);
                if step.u >= 1.0 {
                    track.step = None;
                    track.down = true;
                    track.h = 0.0;
                } else {
                    track.step = Some(step);
                }
            } else {
                if track.down {
                    track.rx = track.x - bx;
                    track.rz = track.z - bz;
                } else {
                    track.down = true;
                }
                track.h *= (-dt / 0.03).exp();
                let err = track.rx.hypot(track.rz * jq);
                candidates.push((err, id));
            }
            self.feet[id.index()] = Some(track);
        }

        // Largest-error feet step first, alternating pairs (`FL/FR` & `BL/BR`) with at most 2 paws lifted.
        // Swift `sort { $0.err > $1.err }` is unstable; `sort_unstable_by` matches that contract.
        candidates.sort_unstable_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(Ordering::Equal));
        let step_thresh: f64 = if is_settling { 2.2 } else { 9.0 };
        let step_max: f64 = 17.0 * (if self.current_clip == CatClip::Run { 1.4 } else { 1.0 });
        for &(err, id) in candidates.iter() {
            let Some(mut track) = self.feet[id.index()] else {
                continue;
            };
            let pair_stepping = self.feet[id.pair().index()].map_or(false, |t| t.step.is_some());
            if err > step_max || (err > step_thresh && in_air_count < 2 && !pair_stepping) {
                track.step = Some(FootStep {
                    u: 0.0,
                    dur: if err > step_max { base_step_dur * 0.75 } else { base_step_dur },
                    start_x: track.x,
                    start_z: track.z,
                    target_x: None,
                    target_z: None,
                    lift_height: clamp(3.0 + err * 0.35, 3.0, 9.0),
                });
                self.feet[id.index()] = Some(track);
                in_air_count += 1;
            }
        }

        // Write pinned/stepping world-space paw positions back into cat-local leg targets
        for id in FootId::ALL {
            let Some(mut track) = self.feet[id.index()] else {
                continue;
            };
            let mut leg = leg_value(id, pose);
            let wx = track.bx + track.rx;
            let wz = track.bz + track.rz;
            track.x = wx;
            track.z = wz;
            track.y = leg.y + track.h;
            self.feet[id.index()] = Some(track);

            let vx = wx - kx;
            let vz = wz - kz;
            leg.x = vx * c - vz * s;
            leg.z = vx * s + vz * c;
            leg.y = track.y;
            leg.curl = track.curl;
            set_leg_value(id, leg, pose);
        }
    }

    // MARK: - Angle Utilities

    pub fn wrap_angle(angle: f64) -> f64 {
        let mut a = angle % (std::f64::consts::PI * 2.0);
        if a > std::f64::consts::PI {
            a -= std::f64::consts::PI * 2.0;
        }
        if a < -std::f64::consts::PI {
            a += std::f64::consts::PI * 2.0;
        }
        a
    }

    pub fn shortest_angle_delta(from: f64, to: f64) -> f64 {
        Self::wrap_angle(to - from)
    }

    // MARK: - Computed Properties (Swift `var ... { ... }`)

    /// Swift `private var isCornerRestMode: Bool { followMode == .cornerRest }`.
    #[inline(always)]
    fn is_corner_rest_mode(&self) -> bool {
        self.follow_mode == CursorFollowMode::CornerRest
    }

    /// Swift `private var isCornerActivityActive: Bool`.
    #[inline(always)]
    fn is_corner_activity_active(&self) -> bool {
        !matches!(self.corner_play_state, CornerPlayState::Resting)
    }

    /// Swift `public var cornerActivity: CornerActivityKind { cornerPlayState.kind }`.
    pub fn corner_activity(&self) -> CornerActivityKind {
        self.corner_play_state.kind()
    }

    /// Swift `public var isSettledAtCanonicalPerch: Bool { perchState == .settled }`.
    pub fn is_settled_at_canonical_perch(&self) -> bool {
        self.perch_state == PerchState::Settled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corner_play::DockIconTarget;

    const SCREEN: Rect = Rect::new(0.0, 0.0, 1920.0, 1080.0);

    /// Swift default init arguments, with a deterministic PRNG seed for tests.
    fn make_machine() -> CatStateMachine {
        CatStateMachine::new(
            Point::new(960.0, 540.0),
            CatBehaviorConfig::default(),
            CursorFollowMode::OnPointer,
            34.0,
            None,
            None,
            Some(42),
        )
    }

    fn make_corner_machine(anchor: Point, env: Option<CornerEnvironment>) -> CatStateMachine {
        CatStateMachine::new(
            Point::new(960.0, 540.0),
            CatBehaviorConfig::default(),
            CursorFollowMode::CornerRest,
            34.0,
            Some(anchor),
            env,
            Some(42),
        )
    }

    #[test]
    fn behavior_config_defaults_all_true() {
        let c = CatBehaviorConfig::default();
        assert!(c.react_to_volume && c.react_to_shake && c.react_to_scroll);
        assert!(c.idle_sleep_enabled && c.avoid_typing_input && c.corner_play_enabled);
        assert_eq!(c, CatBehaviorConfig::new(true, true, true, true, true, true));
    }

    #[test]
    fn canonical_rest_yaw_is_minus_pi_over_4() {
        assert_eq!(CatStateMachine::CANONICAL_REST_YAW, -std::f64::consts::FRAC_PI_4);
    }

    #[test]
    fn init_on_pointer_aligns_body_center_to_pointer() {
        let sm = make_machine();
        let expected = CatStateMachine::compute_aligned_body_center(
            Point::new(960.0, 540.0),
            CatClip::Idle,
            CatStateMachine::CANONICAL_REST_YAW,
            CursorFollowMode::OnPointer,
            34.0,
        );
        assert_eq!(sm.position, expected);
        assert_eq!(sm.target_position, expected);
        assert_eq!(sm.pointer_position, Point::new(960.0, 540.0));
        assert_eq!(sm.yaw, CatStateMachine::CANONICAL_REST_YAW);
        assert_eq!(sm.target_yaw, CatStateMachine::CANONICAL_REST_YAW);
        assert_eq!(sm.current_clip, CatClip::Idle);
        assert_eq!(sm.clip_time, 0.0);
        assert_eq!(sm.idle_duration, 0.0);
        assert!(!sm.is_dragging);
        assert!(!sm.is_avoiding_typing_input);
        assert_eq!(sm.corner_activity(), CornerActivityKind::Resting);
        // Declaration default `perchState = .settled` applies in both init branches.
        assert!(sm.is_settled_at_canonical_perch());
    }

    #[test]
    fn init_corner_rest_starts_settled_on_anchor() {
        let anchor = Point::new(1800.0, 120.0);
        let sm = make_corner_machine(anchor, None);
        assert_eq!(sm.position, anchor);
        assert_eq!(sm.target_position, anchor);
        assert_eq!(sm.corner_anchor, anchor);
        assert!(sm.is_settled_at_canonical_perch());
        assert_eq!(sm.corner_activity(), CornerActivityKind::Resting);
    }

    #[test]
    fn corner_anchor_math_matches_swift() {
        // ppu = 34: rightMargin = 34*1.15+16 = 55.1, bottomMargin = 34*1.05+12 = 47.7
        let p = CatStateMachine::corner_anchor(SCREEN, 34.0);
        assert!((p.x - 1865.0).abs() < 1e-9, "x = {}", p.x);
        assert!((p.y - 48.0).abs() < 1e-9, "y = {}", p.y);

        // Narrow frame collapses x to midX.
        let narrow = CatStateMachine::corner_anchor(Rect::new(0.0, 0.0, 100.0, 1080.0), 34.0);
        assert!((narrow.x - 50.0).abs() < 1e-9);
        assert!((narrow.y - 48.0).abs() < 1e-9);

        // Short frame collapses y to midY.
        let short = CatStateMachine::corner_anchor(Rect::new(0.0, 0.0, 1920.0, 80.0), 34.0);
        assert!((short.x - 1865.0).abs() < 1e-9);
        assert!((short.y - 40.0).abs() < 1e-9);

        // ppu clamped to >= 16.
        assert_eq!(
            CatStateMachine::corner_anchor(SCREEN, 8.0),
            CatStateMachine::corner_anchor(SCREEN, 16.0)
        );
    }

    #[test]
    fn tick_clamps_dt_and_advances_clip_time() {
        let mut sm = make_machine();
        // dt below the 1/240 floor is clamped up.
        let s1 = sm.tick(0.0);
        assert!((sm.clip_time - 1.0 / 240.0).abs() < 1e-12);
        assert_eq!(s1.clip, CatClip::Idle);
        // dt above the 0.05 ceiling is clamped down.
        let _ = sm.tick(1.0);
        assert!((sm.clip_time - (1.0 / 240.0 + 0.05)).abs() < 1e-12);
        // Snapshot progress for looping clips wraps into [0, 1).
        let s2 = sm.tick(1.0 / 60.0);
        assert!((0.0..1.0).contains(&s2.progress));
        assert_eq!(s2.position, sm.position);
        assert_eq!(s2.yaw, sm.yaw);
        assert!(s2.sound_cues.is_empty());
        assert!(!s2.did_activate_follow_from_corner);
        assert!(!s2.is_avoiding_typing_input);
        assert_eq!(s2.corner_activity, CornerActivityKind::Resting);
    }

    #[test]
    fn left_click_near_pointer_emits_paw_tap_and_clip() {
        let mut sm = make_machine();
        sm.handle_left_click(None);
        assert!(sm.is_left_mouse_down);
        assert!(!sm.is_dragging);
        let snap = sm.tick(1.0 / 60.0);
        assert_eq!(snap.clip, CatClip::LeftPaw);
        assert_eq!(snap.sound_cues, vec![CatSoundCue::PawTap { intensity: 0.72 }]);
        assert_eq!(sm.active_one_shot, Some(CatClip::LeftPaw));
    }

    #[test]
    fn left_click_far_away_starts_pending_lunge() {
        let mut sm = make_machine();
        // Move the pointer far away without letting the cat catch up, then click.
        sm.update_pointer_target(Point::new(100.0, 100.0));
        sm.handle_left_click(None);
        assert!(sm.pending_click.is_some());
        assert_eq!(sm.current_clip, CatClip::Run);
        let snap = sm.tick(1.0 / 60.0);
        assert_eq!(snap.clip, CatClip::Run);
        assert!(sm.pending_click.is_some());
    }

    #[test]
    fn left_drag_beyond_threshold_switches_to_drag_clip() {
        let mut sm = make_machine();
        sm.handle_left_drag(Point::new(960.0, 540.0));
        assert!(!sm.is_dragging); // 0pt drag distance
        sm.handle_left_drag(Point::new(980.0, 540.0)); // 20pt >= 6pt threshold
        assert!(sm.is_dragging);
        assert_eq!(sm.current_clip, CatClip::Drag);
        sm.handle_left_up();
        assert!(!sm.is_dragging);
        assert_eq!(sm.current_clip, CatClip::Idle);
    }

    #[test]
    fn scroll_wheel_starts_roll_with_whoosh() {
        let mut sm = make_machine();
        sm.handle_scroll(0.0, 3.0, false, false);
        assert_eq!(sm.roll_stage, RollStage::Rolling);
        let snap = sm.tick(1.0 / 60.0);
        assert_eq!(snap.clip, CatClip::Roll);
        assert!(snap.sound_cues.contains(&CatSoundCue::RollWhoosh));
    }

    #[test]
    fn scroll_ignored_in_corner_mode() {
        let mut sm = make_corner_machine(Point::new(1800.0, 120.0), None);
        sm.handle_scroll(0.0, 3.0, false, false);
        assert_eq!(sm.roll_stage, RollStage::Inactive);
    }

    #[test]
    fn volume_change_emits_meow_with_pitch() {
        let mut sm = make_machine();
        sm.handle_volume_change(0.5, false);
        let snap = sm.tick(1.0 / 60.0);
        assert_eq!(snap.clip, CatClip::Meow);
        assert_eq!(snap.sound_cues.len(), 1);
        match snap.sound_cues[0] {
            CatSoundCue::Meow { pitch } => assert!((pitch - 1.05).abs() < 1e-6),
            ref other => panic!("expected meow cue, got {:?}", other),
        }
    }

    #[test]
    fn volume_change_respects_config_and_cooldown() {
        let mut sm = make_machine();
        sm.config.react_to_volume = false;
        sm.handle_volume_change(0.5, false);
        assert_eq!(sm.active_one_shot, None);

        let mut sm2 = make_machine();
        sm2.handle_volume_change(0.5, false);
        sm2.handle_volume_change(0.9, false); // inside the 0.36s cooldown
        let snap = sm2.tick(1.0 / 60.0);
        assert_eq!(snap.sound_cues.len(), 1); // only the first meow
    }

    #[test]
    fn typing_avoidance_engages_and_clears() {
        let mut sm = make_machine();
        // Exclusion zone covering the whole screen forces a refuge anchor.
        let zone = TypingAvoidanceZone::new(SCREEN, SCREEN, None);
        sm.handle_typing_avoidance(zone);
        assert!(sm.is_avoiding_typing_input);
        assert!(sm.typing_avoidance_anchor.is_some());
        assert!(sm.typing_avoidance_zone.is_some());

        let snap = sm.tick(1.0 / 60.0);
        assert!(snap.is_avoiding_typing_input);

        sm.clear_typing_avoidance();
        assert!(!sm.is_avoiding_typing_input);
        assert!(sm.typing_avoidance_anchor.is_none());
        assert!(sm.typing_avoidance_zone.is_none());
    }

    #[test]
    fn typing_avoidance_disabled_in_config() {
        let mut sm = make_machine();
        sm.config.avoid_typing_input = false;
        let zone = TypingAvoidanceZone::new(SCREEN, SCREEN, None);
        sm.handle_typing_avoidance(zone);
        assert!(!sm.is_avoiding_typing_input);
    }

    #[test]
    fn corner_mode_manual_activity_fallback_jump() {
        let anchor = Point::new(1800.0, 120.0);
        let mut sm = make_corner_machine(anchor, None);
        // No Dock environment -> dock hopping cannot start; returns false and falls back
        // to an in-place jump.
        assert!(!sm.trigger_corner_activity(CornerActivityKind::DockHopping));
        let snap = sm.tick(1.0 / 60.0);
        assert_eq!(snap.clip, CatClip::Jump);
        assert_eq!(snap.corner_activity, CornerActivityKind::Resting);
        // Resting always starts (cancels) successfully in corner mode.
        assert!(sm.trigger_corner_activity(CornerActivityKind::Resting));
        // Not in corner mode -> refused.
        let mut sm2 = make_machine();
        assert!(!sm2.trigger_corner_activity(CornerActivityKind::DockHopping));
    }

    #[test]
    fn corner_dock_hopping_starts_with_environment() {
        let anchor = Point::new(1800.0, 120.0);
        let icons: Vec<DockIconTarget> = (0..3)
            .map(|i| {
                DockIconTarget::new(
                    format!("ax-{}", i),
                    format!("App {}", i + 1),
                    Rect::new(100.0 + i as f64 * 70.0, 0.0, 60.0, 60.0),
                )
            })
            .collect();
        let env = CornerEnvironment::new(
            Rect::new(0.0, 80.0, 1920.0, 1000.0),
            Some(SCREEN),
            DockOrientation::Bottom,
            Some(Rect::new(0.0, 0.0, 1920.0, 80.0)),
            icons,
        );
        let mut sm = make_corner_machine(anchor, Some(env));
        assert!(sm.trigger_corner_activity(CornerActivityKind::DockHopping));
        assert_eq!(sm.corner_activity(), CornerActivityKind::DockHopping);
        // Ticks advance the approach without finishing the activity immediately.
        for _ in 0..10 {
            let snap = sm.tick(1.0 / 60.0);
            assert_eq!(snap.corner_activity, CornerActivityKind::DockHopping);
        }
    }

    #[test]
    fn corner_click_near_cat_triggers_in_place_tap() {
        let anchor = Point::new(1800.0, 120.0);
        let mut sm = make_corner_machine(anchor, None);
        // Pointer right on the cat -> in-place paw tap instead of a chase.
        sm.update_pointer(anchor, CursorFollowMode::CornerRest, 34.0, Some(anchor));
        sm.handle_left_click(None);
        let snap = sm.tick(1.0 / 60.0);
        assert_eq!(snap.clip, CatClip::LeftPaw);
        assert_eq!(snap.sound_cues, vec![CatSoundCue::PawTap { intensity: 0.72 }]);
    }

    #[test]
    fn manual_clip_triggers_one_shots_with_cues() {
        let mut sm = make_machine();
        sm.trigger_manual_clip(CatClip::Stretch);
        let snap = sm.tick(1.0 / 60.0);
        assert_eq!(snap.clip, CatClip::Stretch);
        assert_eq!(snap.sound_cues, vec![CatSoundCue::WakeStretch]);

        let mut sm2 = make_machine();
        sm2.trigger_manual_clip(CatClip::SpinAndFall);
        let snap2 = sm2.tick(1.0 / 60.0);
        assert_eq!(snap2.clip, CatClip::SpinAndFall);
        assert_eq!(snap2.sound_cues, vec![CatSoundCue::SpinDizzy]);
    }

    #[test]
    fn set_system_busy_shows_loading_when_idle() {
        let mut sm = make_machine();
        sm.set_system_busy(true);
        // Perch state starts `.settled`; busy only wins when not chasing.
        let snap = sm.tick(1.0 / 60.0);
        assert_eq!(snap.clip, CatClip::Loading);
        sm.set_system_busy(false);
    }

    #[test]
    fn wrap_angle_and_shortest_delta() {
        use std::f64::consts::PI;
        assert!((CatStateMachine::wrap_angle(7.0) - (7.0 - 2.0 * PI)).abs() < 1e-12);
        assert!((CatStateMachine::wrap_angle(-7.0) - (-7.0 + 2.0 * PI)).abs() < 1e-12);
        assert!((CatStateMachine::wrap_angle(0.5) - 0.5).abs() < 1e-12);
        assert!((CatStateMachine::shortest_angle_delta(0.1, 0.2) - 0.1).abs() < 1e-12);
        assert!(
            (CatStateMachine::shortest_angle_delta(0.0, 2.0 * PI - 0.1) + 0.1).abs() < 1e-12
        );
    }

    #[test]
    fn follow_mode_transition_to_corner_walks_cat_home() {
        let mut sm = make_machine();
        let anchor = Point::new(1800.0, 120.0);
        sm.update_pointer(
            Point::new(960.0, 540.0),
            CursorFollowMode::CornerRest,
            34.0,
            Some(anchor),
        );
        assert_eq!(sm.corner_anchor, anchor);
        // Far from the anchor -> runs/walks toward it rather than teleporting.
        assert_ne!(sm.position, anchor);
        for _ in 0..600 {
            sm.tick(1.0 / 60.0);
        }
        // After 10 simulated seconds the cat should have reached the corner and settled.
        let dist = (sm.position.x - anchor.x).hypot(sm.position.y - anchor.y);
        assert!(dist < 4.5, "dist = {}", dist);
    }
}
