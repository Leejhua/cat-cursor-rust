//! Port of `CatCursorCore/Core/CatAnimations.swift` — the 17 procedural animation clips.
//!
//! Procedural 3D animation clip evaluator ported 1:1 from cat-cursor-xi.vercel.app (`clips.js`).
//!
//! Structural mapping notes (see PORTING.md):
//! - Swift `public enum CatAnimations` (static members only) → unit struct [`CatAnimations`]
//!   with associated functions ("static methods").
//! - Swift `private static let` lazily-initialized values → module-level `OnceLock` statics
//!   (std only) with private accessor functions.
//! - Types nested inside the Swift enum (`PosePart`, `Keyframe`, `HermiteSequence`, and the
//!   `gaitFoot` tuple) → module-private items (Rust has no nested types).
//! - Swift default arguments → exact values passed at call sites, plus `*_default`
//!   convenience functions for the public API.

use std::sync::OnceLock;

use crate::pose::{
    CatPose, Ear, Eyes, Head, LegTarget, Mouth, Root, Shadow, Spinner, TailParams, TorsoJoint, DEG,
};
use crate::types::{CatClip, CatFXState};

/// Procedural 3D animation clip evaluator ported 1:1 from cat-cursor-xi.vercel.app (`clips.js`).
///
/// Swift `enum CatAnimations` → Rust unit struct with static (associated) methods.
pub struct CatAnimations;

// MARK: - Math Helpers (Exact `clips.js` primitives)

/// Swift `CatAnimations.tau`.
const TAU: f64 = std::f64::consts::PI * 2.0;

/// Swift `CatAnimations.defaultPreviewYaw` (`-45°` in radians), the default `yaw` argument.
const DEFAULT_PREVIEW_YAW: f64 = -45.0 * DEG;

#[inline(always)]
fn sin_tau(q: f64) -> f64 {
    (q * TAU).sin()
}

#[inline(always)]
fn cos_tau(q: f64) -> f64 {
    (q * TAU).cos()
}

#[inline(always)]
fn clamp(q: f64, lo: f64, hi: f64) -> f64 {
    if q < lo {
        lo
    } else if q > hi {
        hi
    } else {
        q
    }
}

/// `clamp(_:_:_:)` with the Swift default arguments `lo = 0.0, hi = 1.0`.
#[inline(always)]
fn clamp01(q: f64) -> f64 {
    clamp(q, 0.0, 1.0)
}

#[inline(always)]
fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

#[inline(always)]
fn ss(e0: f64, e1: f64, x: f64) -> f64 {
    let u = clamp01((x - e0) / (e1 - e0));
    u * u * (3.0 - 2.0 * u)
}

#[inline(always)]
fn frac(q: f64) -> f64 {
    q - q.floor()
}

#[inline(always)]
fn bump(q: f64, center: f64, half_w: f64) -> f64 {
    let a = (q - center).abs() / half_w;
    if a >= 1.0 {
        0.0
    } else {
        (1.0 + (a * std::f64::consts::PI).cos()) * 0.5
    }
}

#[inline(always)]
fn win(q: f64, start: f64, end: f64, ramp: f64) -> f64 {
    ss(start, start + ramp, q) * (1.0 - ss(end - ramp, end, q))
}

/// Swift `over(_:_:)` — copy the base pose, mutate the copy, return it.
fn over(base: CatPose, mutate: impl FnOnce(&mut CatPose)) -> CatPose {
    let mut copy = base;
    mutate(&mut copy);
    copy
}

// MARK: - Monotone Cubic Hermite Keyframe Sequencer (`Iq` in `clips.js`)

/// Pose part groups for follow-through lag (Swift `PosePart: Int, CaseIterable`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PosePart {
    Root = 0,
    Pelvis,
    Chest,
    Head,
    EarL,
    EarR,
    LegFL,
    LegFR,
    LegBL,
    LegBR,
    Tail,
    Eyes,
    Mouth,
    Spinner,
    Shadow,
    Fx,
}

impl PosePart {
    /// Swift `PosePart.allCases.count`.
    const COUNT: usize = 17;

    /// Swift `PosePart.rawValue`.
    #[inline(always)]
    fn index(self) -> usize {
        self as usize
    }
}

/// Number of packed pose channels (Swift: `packPose` array count).
const CHANNEL_COUNT: usize = 70;

/// Flat 70-channel serialization of `CatPose` preserving exact part groupings for follow-through lag.
/// (Swift `CatAnimations.packPose`; fixed-size array makes the 70-channel invariant type-level.)
fn pack_pose(p: &CatPose) -> [f64; CHANNEL_COUNT] {
    [
        p.root.x, p.root.y, p.root.z, p.root.yaw, p.root.pitch, p.root.roll, p.root.pivot_y, p.root.squash,
        p.pelvis.x, p.pelvis.y, p.pelvis.z, p.pelvis.roll,
        p.chest.x, p.chest.y, p.chest.z, p.chest.roll,
        p.head.x, p.head.y, p.head.z, p.head.yaw, p.head.pitch, p.head.roll,
        p.ear_l.pitch, p.ear_l.splay,
        p.ear_r.pitch, p.ear_r.splay,
        p.leg_fl.x, p.leg_fl.y, p.leg_fl.z, p.leg_fl.curl,
        p.leg_fr.x, p.leg_fr.y, p.leg_fr.z, p.leg_fr.curl,
        p.leg_bl.x, p.leg_bl.y, p.leg_bl.z, p.leg_bl.curl,
        p.leg_br.x, p.leg_br.y, p.leg_br.z, p.leg_br.curl,
        p.tail.lift, p.tail.side, p.tail.curl_up, p.tail.curl_side, p.tail.wave, p.tail.phase, p.tail.ground,
        p.eyes.open, p.eyes.look_x, p.eyes.look_y, p.eyes.happy, p.eyes.dizzy, p.eyes.phase,
        p.mouth.open,
        p.spinner.alpha, p.spinner.phase,
        p.shadow.alpha, p.shadow.scale,
        p.fx.zzz, p.fx.hearts, p.fx.stars, p.fx.impact_l, p.fx.impact_r, p.fx.purr, p.fx.meow, p.fx.loud, p.fx.boil, p.fx.phase,
    ]
}

/// Swift `CatAnimations.unpackPose` — inverse of [`pack_pose`].
fn unpack_pose(v: &[f64; CHANNEL_COUNT]) -> CatPose {
    CatPose {
        root: Root::new(v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7]),
        pelvis: TorsoJoint::new(v[8], v[9], v[10], v[11]),
        chest: TorsoJoint::new(v[12], v[13], v[14], v[15]),
        head: Head::new(v[16], v[17], v[18], v[19], v[20], v[21]),
        ear_l: Ear::new(v[22], v[23]),
        ear_r: Ear::new(v[24], v[25]),
        leg_fl: LegTarget::new(v[26], v[27], v[28], v[29]),
        leg_fr: LegTarget::new(v[30], v[31], v[32], v[33]),
        leg_bl: LegTarget::new(v[34], v[35], v[36], v[37]),
        leg_br: LegTarget::new(v[38], v[39], v[40], v[41]),
        tail: TailParams::new(v[42], v[43], v[44], v[45], v[46], v[47], v[48]),
        eyes: Eyes::new(v[49], v[50], v[51], v[52], v[53], v[54]),
        mouth: Mouth::new(v[55]),
        spinner: Spinner::new(v[56], v[57]),
        shadow: Shadow::new(v[58], v[59]),
        fx: CatFXState {
            zzz: v[60],
            hearts: v[61],
            stars: v[62],
            impact_l: v[63],
            impact_r: v[64],
            purr: v[65],
            meow: v[66],
            loud: v[67],
            boil: v[68],
            phase: v[69],
        },
    }
}

/// Swift `Keyframe` (`init(_ t:_ pose:_ hit: Bool = false)`; the default `hit` is passed
/// explicitly at call sites).
#[derive(Clone, Copy, Debug)]
struct Keyframe {
    t: f64,
    pose: CatPose,
    is_hit: bool,
}

impl Keyframe {
    fn new(t: f64, pose: CatPose, is_hit: bool) -> Keyframe {
        Keyframe { t, pose, is_hit }
    }
}

/// Monotone cubic Hermite keyframe sequence (Swift `HermiteSequence: Sendable`;
/// all fields are `Vec<f64>` / `f64` arrays, so it is automatically `Send + Sync`).
struct HermiteSequence {
    times: Vec<f64>,
    // Per channel: values, incoming tangents (mi), outgoing tangents (mo)
    values: Vec<Vec<f64>>,
    mi: Vec<Vec<f64>>,
    mo: Vec<Vec<f64>>,
    part_lag: [f64; PosePart::COUNT], // indexed by PosePart raw value
}

impl HermiteSequence {
    /// Swift `HermiteSequence.init(_ keys:lag:)`; the Swift `lag` dictionary `[PosePart: Double]`
    /// is passed as a slice of `(part, lag)` pairs.
    fn new(keys: &[Keyframe], lag: &[(PosePart, f64)]) -> HermiteSequence {
        let n = keys.len();
        debug_assert!(n >= 2);
        let ts: Vec<f64> = keys.iter().map(|k| k.t).collect();
        let packed: Vec<[f64; CHANNEL_COUNT]> = keys.iter().map(|k| pack_pose(&k.pose)).collect();
        let ch_count = packed[0].len();

        let mut vals = vec![vec![0.0; n]; ch_count];
        let mut in_t = vec![vec![0.0; n]; ch_count];
        let mut out_t = vec![vec![0.0; n]; ch_count];

        for ch in 0..ch_count {
            let mut z = vec![0.0; n];
            for k in 0..n {
                z[k] = packed[k][ch];
            }
            vals[ch] = z.clone();

            let mut slopes = vec![0.0; n - 1];
            for k in 0..(n - 1) {
                slopes[k] = (z[k + 1] - z[k]) / (ts[k + 1] - ts[k]);
            }
            for k in 1..(n - 1) {
                if keys[k].is_hit {
                    in_t[ch][k] = 2.0 * slopes[k - 1];
                    out_t[ch][k] = 0.0;
                    continue;
                }
                if slopes[k - 1] * slopes[k] > 0.0 {
                    let d0 = ts[k] - ts[k - 1];
                    let d1 = ts[k + 1] - ts[k];
                    let w0 = 2.0 * d1 + d0;
                    let w1 = d1 + 2.0 * d0;
                    let m = (w0 + w1) / (w0 / slopes[k - 1] + w1 / slopes[k]);
                    in_t[ch][k] = m;
                    out_t[ch][k] = m;
                }
            }
        }

        let mut lags = [0.0; PosePart::COUNT];
        for &(part, l) in lag {
            lags[part.index()] = l;
        }

        HermiteSequence {
            times: ts,
            values: vals,
            mi: in_t,
            mo: out_t,
            part_lag: lags,
        }
    }

    fn evaluate(&self, j: f64) -> CatPose {
        let n = self.times.len();
        let ch_count = self.values.len();
        debug_assert_eq!(ch_count, CHANNEL_COUNT);
        let mut out = [0.0; CHANNEL_COUNT];

        // Precompute lagged time per part
        let mut part_time = [j; PosePart::COUNT];
        for p in 0..part_time.len() {
            let lag = self.part_lag[p];
            if lag > 0.0 {
                part_time[p] = clamp(
                    j - lag * ss(0.0, 3.0 * lag, j) * (1.0 - ss(1.0 - 3.0 * lag, 1.0, j)),
                    0.0,
                    1.0,
                );
            }
        }

        for ch in 0..ch_count {
            let t_eval = part_time[CHANNEL_PART_FULL[ch].index()];
            let mut seg = 0usize;
            // Swift: `while seg < n - 2 && tEval >= times[seg + 1]`;
            // `seg + 2 < n` is identical for integers and cannot underflow usize.
            while seg + 2 < n && t_eval >= self.times[seg + 1] {
                seg += 1;
            }
            let dt = self.times[seg + 1] - self.times[seg];
            let u = clamp01((t_eval - self.times[seg]) / dt);
            let u2 = u * u;
            let u3 = u2 * u;
            let v = &self.values[ch];
            let m_out = &self.mo[ch];
            let m_in = &self.mi[ch];
            out[ch] = (2.0 * u3 - 3.0 * u2 + 1.0) * v[seg]
                + (u3 - 2.0 * u2 + u) * dt * m_out[seg]
                + (3.0 * u2 - 2.0 * u3) * v[seg + 1]
                + (u3 - u2) * dt * m_in[seg + 1];
        }
        unpack_pose(&out)
    }
}

// 70 channels total (matches packPose/unpackPose exact indices 0...69)
const CHANNEL_PART_FULL: [PosePart; CHANNEL_COUNT] = [
    PosePart::Root, PosePart::Root, PosePart::Root, PosePart::Root, PosePart::Root, PosePart::Root, PosePart::Root, PosePart::Root,
    PosePart::Pelvis, PosePart::Pelvis, PosePart::Pelvis, PosePart::Pelvis,
    PosePart::Chest, PosePart::Chest, PosePart::Chest, PosePart::Chest,
    PosePart::Head, PosePart::Head, PosePart::Head, PosePart::Head, PosePart::Head, PosePart::Head,
    PosePart::EarL, PosePart::EarL, PosePart::EarR, PosePart::EarR,
    PosePart::LegFL, PosePart::LegFL, PosePart::LegFL, PosePart::LegFL,
    PosePart::LegFR, PosePart::LegFR, PosePart::LegFR, PosePart::LegFR,
    PosePart::LegBL, PosePart::LegBL, PosePart::LegBL, PosePart::LegBL,
    PosePart::LegBR, PosePart::LegBR, PosePart::LegBR, PosePart::LegBR,
    PosePart::Tail, PosePart::Tail, PosePart::Tail, PosePart::Tail, PosePart::Tail, PosePart::Tail, PosePart::Tail,
    PosePart::Eyes, PosePart::Eyes, PosePart::Eyes, PosePart::Eyes, PosePart::Eyes, PosePart::Eyes,
    PosePart::Mouth,
    PosePart::Spinner, PosePart::Spinner,
    PosePart::Shadow, PosePart::Shadow,
    PosePart::Fx, PosePart::Fx, PosePart::Fx, PosePart::Fx, PosePart::Fx, PosePart::Fx, PosePart::Fx, PosePart::Fx, PosePart::Fx, PosePart::Fx,
];

/// Tuple `(z: y: curl: swing:)` returned by Swift `gaitFoot`.
#[derive(Clone, Copy, Debug)]
struct GaitFoot {
    z: f64,
    y: f64,
    curl: f64,
    swing: f64,
}

// MARK: - Lazy statics (Swift `private static let`, initialized on first use)

static IDLE_BASE: OnceLock<CatPose> = OnceLock::new();
static IDLE_ZERO: OnceLock<CatPose> = OnceLock::new();
static SIT_BASE: OnceLock<CatPose> = OnceLock::new();
static SLEEP_BASE: OnceLock<CatPose> = OnceLock::new();
static SLEEP_ZERO: OnceLock<CatPose> = OnceLock::new();
static ROLL_BASE: OnceLock<CatPose> = OnceLock::new();
static JUMP_SEQ: OnceLock<HermiteSequence> = OnceLock::new();
static LIE_DOWN_SEQ: OnceLock<HermiteSequence> = OnceLock::new();
static WAKE_SEQ: OnceLock<HermiteSequence> = OnceLock::new();
static LEFT_PAW_WIDE_SEQ: OnceLock<HermiteSequence> = OnceLock::new();
static LEFT_PAW_FRONT_SEQ: OnceLock<HermiteSequence> = OnceLock::new();
static RIGHT_PAW_WIDE_SEQ: OnceLock<HermiteSequence> = OnceLock::new();
static RIGHT_PAW_FRONT_SEQ: OnceLock<HermiteSequence> = OnceLock::new();
static BOTH_PAWS_SEQ: OnceLock<HermiteSequence> = OnceLock::new();
static PURR_SEQ: OnceLock<HermiteSequence> = OnceLock::new();
static SPIN_INTEGRAL_TABLE: OnceLock<[f64; 201]> = OnceLock::new();
static SPIN_FALL_SEQ: OnceLock<HermiteSequence> = OnceLock::new();

// MARK: - Public API (Swift `public static` members)

impl CatAnimations {
    /// Exact airborne window inside `CatClip::Jump` (normalized progress `0...1`)
    /// shared with the state machine so horizontal ballistics align tightly with foot liftoff & touchdown.
    pub const JUMP_TAKEOFF_PROGRESS: f64 = 0.22;
    /// See [`CatAnimations::JUMP_TAKEOFF_PROGRESS`].
    pub const JUMP_LAND_PROGRESS: f64 = 0.76;

    /// Normalized progress where `lieDown` is fully settled in `sitBase` (including all
    /// lagged secondary parts such as `.tail` lag 0.05 finishing at 0.31) and immediately
    /// begins lowering from sitting into sleep (`0.36 -> 1.00`). Used by the state machine
    /// when transitioning directly from `.sit` so the cat does not stand back up first.
    pub const LIE_DOWN_SEATED_PROGRESS: f64 = 0.36;

    /// Evaluates a `CatPose` for any clip at normalized phase `progress` (`0.0 ... 1.0`).
    ///
    /// - `clip`: The animation clip to evaluate.
    /// - `progress`: Normalized progress `0...1` (wrapped for looping clips, clamped for one-shots).
    /// - `yaw`: Current facing yaw in radians (used by `leftPaw`, `rightPaw`, `bothPaws` for silhouette-aware windups).
    /// - `ambient_time`: Optional clock (unused by deterministic clips; kept for call-site compatibility).
    pub fn evaluate(clip: CatClip, progress: f64, yaw: f64, ambient_time: f64) -> CatPose {
        // `ambientTime` is unused by deterministic clips; kept for call-site compatibility.
        let _ = ambient_time;
        let t = if clip.loops() {
            frac(progress)
        } else {
            clamp01(progress)
        };

        match clip {
            CatClip::Idle => Self::eval_idle(t),
            CatClip::Walk => Self::eval_walk(t),
            CatClip::Run => Self::eval_run(t),
            // Swift: `evaluateJump(progress: t)` with default `peakHeight`/`mirrorLead`.
            CatClip::Jump => Self::evaluate_jump_default(t),
            CatClip::Sit => Self::eval_sit(t),
            CatClip::Loading => Self::eval_loading(t),
            CatClip::LieDown => Self::eval_lie_down(t),
            CatClip::Sleep => Self::eval_sleep(t),
            CatClip::WakeUp => Self::eval_wake(t),
            CatClip::LeftPaw => Self::eval_paw_left(t, yaw),
            CatClip::RightPaw => Self::eval_paw_right(t, yaw),
            CatClip::BothPaws => Self::eval_paw_both(t, yaw),
            CatClip::Drag => Self::eval_drag(t),
            CatClip::SpinAndFall => Self::eval_spin_fall(t),
            CatClip::PurrAndTurn => Self::eval_purr360(t),
            CatClip::Stretch => Self::eval_stretch(t),
            CatClip::Meow => Self::eval_meow(t),
            CatClip::Roll => Self::eval_roll_cycle(t),
        }
    }

    /// `evaluate(clip:progress:)` with the Swift default arguments
    /// `yaw = -45°` (`defaultPreviewYaw`) and `ambientTime = 0`.
    pub fn evaluate_default(clip: CatClip, progress: f64) -> CatPose {
        Self::evaluate(clip, progress, DEFAULT_PREVIEW_YAW, 0.0)
    }

    /// Interpolates smoothly between two poses (`CatPose.lerp`).
    pub fn blend(a: CatPose, b: CatPose, weight: f64) -> CatPose {
        let w = clamp01(weight);
        if w <= 0.0005 {
            return a;
        }
        if w >= 0.9995 {
            return b;
        }
        CatPose::lerp(&a, &b, w)
    }

    /// Evaluates the fluid 3D quadruped jump clip with an exact gravity parabola (`4 * u * (1 - u)`).
    /// The renderer's shadow drawing automatically keeps the softened shadow grounded underneath at `y = 0`.
    ///
    /// Swift default arguments: `peakHeight = 46.0`, `mirrorLead = false`
    /// (see [`CatAnimations::evaluate_jump_default`]).
    pub fn evaluate_jump(progress: f64, peak_height: f64, mirror_lead: bool) -> CatPose {
        let q = clamp01(progress);
        let mut v = Self::jump_seq().evaluate(q);
        if mirror_lead {
            v = v.mirrored_x();
        }

        // Exact gravity parabola from liftoff (`jumpTakeoffProgress`) to front-paw touchdown (`jumpLandProgress`)
        let air_factor: f64 = if q > Self::JUMP_TAKEOFF_PROGRESS && q < Self::JUMP_LAND_PROGRESS {
            let u = (q - Self::JUMP_TAKEOFF_PROGRESS)
                / (Self::JUMP_LAND_PROGRESS - Self::JUMP_TAKEOFF_PROGRESS);
            0.0f64.max(4.0 * u * (1.0 - u))
        } else {
            0.0
        };

        let clamped_peak = 16.0f64.max(68.0f64.min(peak_height));
        v.root.y = clamped_peak * air_factor;
        v.tail.wave = 0.16 * air_factor;
        v.tail.phase = -TAU * q * 1.5;
        v.tail.side += 9.0 * DEG * sin_tau(q) * air_factor;
        v.shadow.alpha = 1.0 - 0.38 * air_factor;
        v.shadow.scale = 1.0 - 0.18 * air_factor;
        v
    }

    /// `evaluateJump(progress:)` with the Swift default arguments
    /// `peakHeight = 46.0`, `mirrorLead = false`.
    pub fn evaluate_jump_default(progress: f64) -> CatPose {
        Self::evaluate_jump(progress, 46.0, false)
    }

    /// Subtle stand-up perk-up anticipation when exiting Sit on a micro-move.
    pub fn evaluate_sit_stand_up_anticipation(weight: f64) -> CatPose {
        let w = clamp01(weight);
        let mut p = Self::idle_zero();
        p.pelvis.y += 1.5;
        p.chest.y -= 2.0;
        p.chest.z += 3.0;
        p.head.y -= 3.0;
        p.head.z += 3.5;
        p.head.pitch += 4.0 * DEG;
        p.tail.lift = 18.0 * DEG;
        p.tail.curl_up = 20.0 * DEG;
        Self::blend(Self::idle_zero(), p, w)
    }

    /// Exact `CatClips.stretchAt(q, height)` (`$A` in `clips.js`).
    ///
    /// Swift default argument: `height = 0` (see [`CatAnimations::eval_stretch_at_default`]).
    pub fn eval_stretch_at(q: f64, height: f64) -> CatPose {
        let c = clamp01(height / 34.0);
        let a = 0.5 - 0.5 * cos_tau(2.0 * q);
        let b = 0.5 - 0.5 * cos_tau(q);
        let mut p = over(Self::idle_zero(), |v| {
            v.pelvis = TorsoJoint::new(0.0, 32.0 - 2.0 * c, -20.0 - 1.5 * b, 0.0);
            v.chest = TorsoJoint::new(0.0, 15.5 + 8.0 * c + 0.6 * a, 11.0 - b, 0.0);
            v.head = Head::new(
                0.0,
                32.0 + 27.0 * c + 0.8 * a,
                21.0 - 9.0 * c - b,
                0.0,
                (4.0 - 2.0 * c) * DEG,
                3.0 * DEG * sin_tau(q),
            );
            v.ear_l = Ear::new(14.0 * DEG, 8.0 * DEG);
            v.ear_r = Ear::new(14.0 * DEG, 8.0 * DEG);
            v.tail.lift = 74.0 * DEG;
            v.tail.curl_up = 34.0 * DEG;
            v.tail.side = 12.0 * DEG * sin_tau(q);
            v.tail.curl_side = 34.0 * DEG * sin_tau(q - 0.14);
        });
        p.leg_fl = LegTarget::new(6.5 - c, height, Self::PAW_REACH_Z, 0.0);
        p.leg_fr = LegTarget::new(-(6.5 - c), height, Self::PAW_REACH_Z, 0.0);
        p.leg_bl.z = -22.0;
        p.leg_br.z = -22.0;
        p.eyes.open = 1.0 - bump(q, 0.5, 0.05);
        p
    }

    /// `evalStretchAt(_:)` with the Swift default argument `height = 0`.
    pub fn eval_stretch_at_default(q: f64) -> CatPose {
        Self::eval_stretch_at(q, 0.0)
    }

    pub fn meow_envelope(q: f64) -> f64 {
        ss(0.03, 0.17, q) * (1.0 - ss(0.72, 0.95, q)) - 0.16 * bump(q, 0.03, 0.05)
    }

    /// Layers expressive meow facial/posture animation and speech bubble onto any base pose (`scream` in `clips.js`).
    pub fn apply_scream(pose: &mut CatPose, env: f64, loudness: f64, clock_sec: f64) {
        let c = env * (0.6 + 0.4 * loudness);
        let clamped = clamp01(env);
        let pos_loud = 0.0f64.max(env) * loudness;

        pose.pelvis.y += -1.5 * c;
        pose.chest.y += 3.0 * c;
        pose.chest.z += 1.5 * c;
        pose.head.y += 6.0 * c;
        pose.head.z += 3.0 * c;
        pose.head.pitch += -19.0 * DEG * c;
        pose.ear_l.pitch += 20.0 * DEG * c;
        pose.ear_l.splay += 16.0 * DEG * c;
        pose.ear_r.pitch += 20.0 * DEG * c;
        pose.ear_r.splay += 16.0 * DEG * c;
        pose.tail.lift += 16.0 * DEG * c;
        pose.tail.curl_up += -22.0 * DEG * c;

        pose.mouth.open = pose.mouth.open.max(
            clamped * (0.62 + 0.38 * loudness) * (1.0 + 0.07 * (clock_sec * 41.0).sin()),
        );
        pose.head.x += 0.5 * pos_loud * (clock_sec * 67.0).sin();
        pose.head.roll += 1.6 * DEG * pos_loud * (clock_sec * 53.0).sin();
        pose.eyes.happy = pose.eyes.happy.max(ss(0.3, 0.7, env));
        pose.fx.meow = pose.fx.meow.max(clamped);
        pose.fx.loud = loudness;
        // Swift: `Double(Int(floor(clockSec * 7.0)) % 3)` (truncated remainder, same as Rust `%`).
        pose.fx.boil = (((clock_sec * 7.0).floor() as i64) % 3) as f64;
    }

    /// Evaluates continuous scroll-driven 3D roll with smooth curl-in/out between standing and `rollBase`.
    ///
    /// Swift default argument: `landingBounce = 0` (see [`CatAnimations::evaluate_roll_default`]).
    pub fn evaluate_roll(angle: f64, curl: f64, landing_bounce: f64) -> CatPose {
        let curl = clamp01(curl);
        let q = frac(angle / TAU);
        let rolled = Self::eval_roll_cycle(q);
        if curl >= 0.995 {
            return rolled;
        }

        let mut base = Self::idle_zero();
        if landing_bounce > 0.01 {
            let b = (1.0f64.min(landing_bounce) * std::f64::consts::PI).sin();
            base.root.squash = 1.0 - 0.05 * b;
            base.tail.lift = mix(base.tail.lift, 16.0 * DEG, b);
            base.tail.curl_up = mix(base.tail.curl_up, 18.0 * DEG, b);
        }
        CatPose::lerp(&base, &rolled, ss(0.0, 1.0, curl))
    }

    /// `evaluateRoll(angle:curl:)` with the Swift default argument `landingBounce = 0`.
    pub fn evaluate_roll_default(angle: f64, curl: f64) -> CatPose {
        Self::evaluate_roll(angle, curl, 0.0)
    }
}

// MARK: - Canonical Stances (`QV`, `mq`, `Jq`, `Bq`, `pA`, `EV` in `clips.js`)

impl CatAnimations {
    /// Swift `standBase()` (no mutation closure).
    fn stand_base() -> CatPose {
        Self::stand_base_with(|_| {})
    }

    /// Swift `standBase(_ mutate:)`.
    fn stand_base_with(mutate: impl FnOnce(&mut CatPose)) -> CatPose {
        let mut p = CatPose::rest();
        p.pelvis.y = 28.0;
        p.pelvis.z = -16.5;
        p.chest.y = 29.5;
        p.chest.z = 14.0;
        p.head.y = 53.0;
        p.head.z = 23.0;
        mutate(&mut p);
        p
    }

    /// Swift `idleBase`.
    fn idle_base() -> CatPose {
        *IDLE_BASE.get_or_init(|| {
            Self::stand_base_with(|p| {
                p.tail.lift = 50.0 * DEG;
                p.tail.curl_up = 55.0 * DEG;
                p.tail.side = 0.0;
                p.tail.curl_side = 0.0;
            })
        })
    }

    /// Swift `idleZero` (`evalIdle(0)`).
    fn idle_zero() -> CatPose {
        *IDLE_ZERO.get_or_init(|| Self::eval_idle(0.0))
    }

    /// Swift `sitBase`.
    fn sit_base() -> CatPose {
        *SIT_BASE.get_or_init(|| {
            let mut p = CatPose::rest();
            p.pelvis.y = 14.0;
            p.pelvis.z = -6.0;
            p.chest.y = 33.0;
            p.chest.z = 3.5;
            p.head = Head::new(0.0, 62.5, 12.0, 0.47, -0.04, 0.15);
            p.leg_fl = LegTarget::new(7.5, 0.0, 18.0, 0.0);
            p.leg_fr = LegTarget::new(-7.5, 0.0, 18.0, 0.0);
            p.leg_bl = LegTarget::new(16.0, 0.0, 8.0, 0.0);
            p.leg_br = LegTarget::new(-16.0, 0.0, 8.0, 0.0);
            p.tail.lift = 0.0;
            p.tail.side = 2.35;
            p.tail.curl_up = 0.0;
            p.tail.curl_side = -2.1;
            p
        })
    }

    /// Swift `sleepBase`.
    fn sleep_base() -> CatPose {
        *SLEEP_BASE.get_or_init(|| {
            let mut p = CatPose::rest();
            p.pelvis = TorsoJoint::new(6.0, 12.0, -15.0, 0.0);
            p.chest = TorsoJoint::new(-2.0, 12.0, 5.0, 0.0);
            p.head = Head::new(4.0, 14.0, 22.0, 52.0 * DEG, 10.0 * DEG, 14.0 * DEG);
            p.ear_l = Ear::new(8.0 * DEG, 6.0 * DEG);
            p.ear_r = Ear::new(8.0 * DEG, 4.0 * DEG);
            p.leg_fl = LegTarget::new(13.0, 0.0, 9.0, 1.0);
            p.leg_fr = LegTarget::new(-4.0, 0.0, 16.0, 1.0);
            p.leg_bl = LegTarget::new(17.0, 0.0, 1.0, 0.6);
            p.leg_br = LegTarget::new(-9.0, 0.0, -10.0, 0.6);
            p.tail.lift = -10.0 * DEG;
            p.tail.side = 84.0 * DEG;
            p.tail.curl_up = 0.0;
            p.tail.curl_side = 140.0 * DEG;
            p.eyes.open = 0.0;
            p.shadow.scale = 1.05;
            p
        })
    }

    /// Swift `sleepZero` (`evalSleep(0)`).
    fn sleep_zero() -> CatPose {
        *SLEEP_ZERO.get_or_init(|| Self::eval_sleep(0.0))
    }

    /// Swift `rollBase`.
    fn roll_base() -> CatPose {
        *ROLL_BASE.get_or_init(|| {
            let mut p = CatPose::rest();
            p.root.pivot_y = 22.0;
            p.pelvis = TorsoJoint::new(0.0, 18.0, -10.0, 0.0);
            p.chest = TorsoJoint::new(0.0, 26.0, 0.0, 0.0);
            p.head = Head::new(0.0, 21.0, 14.0, 0.0, 32.0 * DEG, 0.0);
            p.leg_fl = LegTarget::new(7.0, 3.0, 6.0, 1.0);
            p.leg_fr = LegTarget::new(-7.0, 3.0, 6.0, 1.0);
            p.leg_bl = LegTarget::new(9.0, 2.0, -2.0, 1.0);
            p.leg_br = LegTarget::new(-9.0, 2.0, -2.0, 1.0);
            p.tail.lift = -115.0 * DEG;
            p.tail.curl_up = -120.0 * DEG;
            p.tail.ground = 0.0;
            p
        })
    }
}

// MARK: - 1. Idle (`wV`)

impl CatAnimations {
    fn eval_idle(q: f64) -> CatPose {
        let mut v = Self::idle_base();
        let c = 0.5 - 0.5 * cos_tau(2.0 * q);
        v.chest.y += 0.9 * c;
        v.pelvis.y += 0.5 * c;
        v.head.y += 1.4 * (0.5 - 0.5 * cos_tau(2.0 * q - 0.08));
        v.head.x += 0.9 * sin_tau(q);
        v.head.yaw += 6.0 * DEG * bump(q, 0.62, 0.2);
        v.head.roll += 4.0 * DEG * bump(q, 0.62, 0.22);
        v.pelvis.x += 0.7 * sin_tau(q);
        v.chest.x += 0.7 * sin_tau(q);
        v.tail.side += 14.0 * DEG * sin_tau(q);
        v.tail.curl_side += 30.0 * DEG * sin_tau(q - 0.14);
        v.tail.curl_up += 8.0 * DEG * sin_tau(2.0 * q - 0.2);
        v.eyes.open = 1.0 - bump(q, 0.3, 0.035);
        let twitch = bump(q, 0.545, 0.022) + 0.7 * bump(q, 0.6, 0.022);
        v.ear_l.splay += 24.0 * DEG * twitch;
        v.ear_l.pitch += 14.0 * DEG * twitch;
        v
    }
}

// MARK: - 2. Walk (`Eq` + `OA`) & 3. Run (`DA`)

impl CatAnimations {
    fn gait_foot(raw_q: f64, stride: f64, duty: f64, lift_h: f64) -> GaitFoot {
        let q = frac(raw_q);
        let half_span = stride * duty * 0.5;
        if q < duty {
            return GaitFoot {
                z: half_span - stride * q,
                y: 0.0,
                curl: 0.0,
                swing: 0.0,
            };
        }
        let u = (q - duty) / (1.0 - duty);
        let swing_dur = 1.0 - duty;
        let vel = -stride * swing_dur;
        let u2 = u * u;
        let u3 = u2 * u;
        let z = (2.0 * u3 - 3.0 * u2 + 1.0) * (-half_span)
            + (u3 - 2.0 * u2 + u) * vel
            + (3.0 * u2 - 2.0 * u3) * half_span
            + (u3 - u2) * vel;
        let y = lift_h * (std::f64::consts::PI * u.powf(0.85)).sin().powf(1.25);
        let curl = (std::f64::consts::PI * u.powf(0.7)).sin().powf(2.0);
        GaitFoot {
            z,
            y,
            curl,
            swing: (std::f64::consts::PI * u).sin(),
        }
    }

    fn eval_walk(q: f64) -> CatPose {
        let mut v = Self::stand_base();
        let stride_len = 40.0;
        let duty = 0.62;

        let f_bl = Self::gait_foot(q - 0.00, stride_len, duty, 9.0);
        let f_fl = Self::gait_foot(q - 0.25, stride_len, duty, 10.5);
        let f_br = Self::gait_foot(q - 0.50, stride_len, duty, 9.0);
        let f_fr = Self::gait_foot(q - 0.75, stride_len, duty, 10.5);

        v.leg_bl.z += f_bl.z; v.leg_bl.y = f_bl.y; v.leg_bl.curl = 0.8 * f_bl.curl; v.leg_bl.x = 1.0 * (8.6 - 1.4 * f_bl.swing);
        v.leg_fl.z += f_fl.z; v.leg_fl.y = f_fl.y; v.leg_fl.curl = 0.8 * f_fl.curl; v.leg_fl.x = 1.0 * (8.6 - 1.4 * f_fl.swing);
        v.leg_br.z += f_br.z; v.leg_br.y = f_br.y; v.leg_br.curl = 0.8 * f_br.curl; v.leg_br.x = -1.0 * (8.6 - 1.4 * f_br.swing);
        v.leg_fr.z += f_fr.z; v.leg_fr.y = f_fr.y; v.leg_fr.curl = 0.8 * f_fr.curl; v.leg_fr.x = -1.0 * (8.6 - 1.4 * f_fr.swing);

        v.pelvis.y = 27.4 + 1.3 * cos_tau(2.0 * q - 0.62);
        v.chest.y = 29.0 + 1.3 * cos_tau(2.0 * q - 0.62 - 0.5);
        v.pelvis.x = 1.6 * cos_tau(q - 0.31);
        v.chest.x = 1.4 * cos_tau(q - 0.56);
        v.pelvis.roll = 6.0 * DEG * cos_tau(q - 0.31);
        v.chest.roll = 5.0 * DEG * cos_tau(q - 0.56);
        v.head.y = 52.0 + 1.2 * cos_tau(2.0 * q - 1.28);
        v.head.z = 24.5 + 0.8 * cos_tau(2.0 * q - 0.3);
        v.head.x = 1.0 * cos_tau(q - 0.62);
        v.head.pitch = 3.0 * DEG + 2.2 * DEG * cos_tau(2.0 * q - 0.2);
        v.head.roll = -2.0 * DEG * cos_tau(q - 0.6);
        let ear_p = 5.0 * DEG + 3.0 * DEG * cos_tau(2.0 * q - 0.45);
        v.ear_l.pitch = ear_p;
        v.ear_r.pitch = ear_p;
        v.tail.lift = 48.0 * DEG + 4.0 * DEG * cos_tau(2.0 * q - 0.8);
        v.tail.curl_up = 62.0 * DEG + 9.0 * DEG * cos_tau(2.0 * q - 1.05);
        v.tail.side = 12.0 * DEG * cos_tau(q - 0.45);
        v.tail.curl_side = 30.0 * DEG * cos_tau(q - 0.68);
        v
    }

    fn eval_run(q: f64) -> CatPose {
        let mut v = Self::stand_base();
        let stride_len = 100.0;
        let duty = 0.27;
        let c = cos_tau(q - 0.36);
        let a = 0.5 + 0.5 * cos_tau(2.0 * q - 0.74);

        let f_bl = Self::gait_foot(q - 0.00, stride_len, duty, 12.0);
        let f_br = Self::gait_foot(q - 0.07, stride_len, duty, 12.0);
        let f_fr = Self::gait_foot(q - 0.43, stride_len, duty, 13.0);
        let f_fl = Self::gait_foot(q - 0.51, stride_len, duty, 13.0);

        v.leg_bl.z = -16.0 + f_bl.z; v.leg_bl.y = f_bl.y; v.leg_bl.curl = 0.9 * f_bl.curl; v.leg_bl.x = 9.0;
        v.leg_br.z = -16.0 + f_br.z; v.leg_br.y = f_br.y; v.leg_br.curl = 0.9 * f_br.curl; v.leg_br.x = -9.0;
        v.leg_fr.z = 22.0 + f_fr.z;  v.leg_fr.y = f_fr.y; v.leg_fr.curl = 0.9 * f_fr.curl; v.leg_fr.x = -7.5;
        v.leg_fl.z = 22.0 + f_fl.z;  v.leg_fl.y = f_fl.y; v.leg_fl.curl = 0.9 * f_fl.curl; v.leg_fl.x = 7.5;

        v.pelvis.y = 26.0 + 4.0 * a + 4.5 * cos_tau(q - 0.86);
        v.chest.y = 27.0 + 4.0 * a + 4.0 * cos_tau(q - 0.3);
        v.pelvis.z = -16.0 - 4.5 * c;
        v.chest.z = 14.0 + 5.0 * c;
        v.head.y = 47.0 + 4.0 * a + 2.6 * cos_tau(q - 0.36);
        v.head.z = 27.0 + 5.0 * c;
        v.head.pitch = 7.0 * DEG - 6.0 * DEG * cos_tau(q - 0.42);
        let ear_p = 18.0 * DEG + 7.0 * DEG * cos_tau(q - 0.62);
        v.ear_l.pitch = ear_p; v.ear_r.pitch = ear_p;
        v.ear_l.splay = 6.0 * DEG; v.ear_r.splay = 6.0 * DEG;
        v.tail.lift = 20.0 * DEG + 13.0 * DEG * cos_tau(q - 0.16);
        v.tail.curl_up = 12.0 * DEG + 28.0 * DEG * cos_tau(q - 0.42);
        v.tail.side = 5.0 * DEG * sin_tau(q);
        v.tail.curl_side = 10.0 * DEG * sin_tau(q - 0.15);
        v.tail.wave = 0.1;
        v.tail.phase = -TAU * q;
        v.shadow.scale = 1.0 - 0.1 * a;
        v.shadow.alpha = 1.0 - 0.15 * a;
        v
    }
}

// MARK: - 3b. Jump (Spine-wave quadruped leap: coil -> staggered launch -> gravity parabola -> two-stage cushioned landing)

impl CatAnimations {
    /// Swift `jumpSeq`.
    fn jump_seq() -> &'static HermiteSequence {
        JUMP_SEQ.get_or_init(|| {
            let base = over(Self::idle_zero(), |p| {
                p.root.pivot_y = 24.0;
            });
            let crouch = over(base, |p| {
                p.root.squash = 0.86;
                p.root.pitch = 4.0 * DEG;
                p.pelvis = TorsoJoint::new(0.6, 15.8, -19.0, 2.0 * DEG);
                p.chest = TorsoJoint::new(-0.4, 19.5, 10.5, -2.0 * DEG);
                p.head = Head::new(0.0, 41.0, 24.5, 0.0, -9.0 * DEG, 2.0 * DEG);
                p.ear_l = Ear::new(6.0 * DEG, 4.0 * DEG);
                p.ear_r = Ear::new(6.0 * DEG, 4.0 * DEG);
                p.leg_fl = LegTarget::new(10.0, 0.0, 13.5, 0.0);
                p.leg_fr = LegTarget::new(-10.0, 0.0, 15.5, 0.0);
                p.leg_bl = LegTarget::new(10.8, 0.0, -15.5, 0.0);
                p.leg_br = LegTarget::new(-10.8, 0.0, -17.5, 0.0);
                p.tail.lift = 16.0 * DEG;
                p.tail.curl_up = 30.0 * DEG;
                p.tail.side = 7.0 * DEG;
                p.eyes.open = 1.06;
            });
            // Front paws already launching upward while hind legs drive hard off the ground
            let push_off = over(base, |p| {
                p.root.squash = 1.12;
                p.root.pitch = -8.0 * DEG;
                p.pelvis = TorsoJoint::new(0.4, 21.5, -18.5, 2.5 * DEG);
                p.chest = TorsoJoint::new(-0.4, 35.5, 19.0, -3.0 * DEG);
                p.head = Head::new(0.0, 56.0, 28.5, 0.0, -4.0 * DEG, -1.5 * DEG);
                p.ear_l = Ear::new(16.0 * DEG, 7.0 * DEG);
                p.ear_r = Ear::new(14.0 * DEG, 6.0 * DEG);
                p.leg_fl = LegTarget::new(8.2, 18.0, 28.5, 0.55);
                p.leg_fr = LegTarget::new(-8.6, 13.0, 25.0, 0.45);
                p.leg_bl = LegTarget::new(9.2, 0.5, -25.0, 0.06);
                p.leg_br = LegTarget::new(-9.2, 2.5, -28.0, 0.12);
                p.tail.lift = -4.0 * DEG;
                p.tail.curl_up = 20.0 * DEG;
                p.tail.ground = 0.0;
                p.eyes.open = 1.10;
            });
            // Full athletic stretch ascending into the arc
            let ascend = over(base, |p| {
                p.root.squash = 1.07;
                p.root.pitch = -9.0 * DEG;
                p.pelvis = TorsoJoint::new(0.3, 27.0, -21.5, 2.0 * DEG);
                p.chest = TorsoJoint::new(-0.3, 33.5, 19.5, -2.5 * DEG);
                p.head = Head::new(0.0, 54.5, 30.0, 0.0, 1.0 * DEG, -1.0 * DEG);
                p.ear_l = Ear::new(19.0 * DEG, 8.0 * DEG);
                p.ear_r = Ear::new(17.0 * DEG, 7.0 * DEG);
                p.leg_fl = LegTarget::new(8.0, 14.0, 36.0, 0.48);
                p.leg_fr = LegTarget::new(-8.4, 10.5, 32.5, 0.58);
                p.leg_bl = LegTarget::new(8.8, 6.5, -34.0, 0.22);
                p.leg_br = LegTarget::new(-8.8, 9.5, -30.5, 0.35);
                p.tail.lift = -10.0 * DEG;
                p.tail.curl_up = 18.0 * DEG;
                p.tail.ground = 0.0;
                p.eyes.open = 1.08;
            });
            // Buoyant weightless apex arch (pelvis catches up to chest height, hind legs curl neatly)
            let apex = over(base, |p| {
                p.root.squash = 1.02;
                p.root.pitch = 0.0;
                p.pelvis = TorsoJoint::new(0.0, 31.0, -18.5, 0.0);
                p.chest = TorsoJoint::new(0.0, 30.0, 17.5, 0.0);
                p.head = Head::new(0.0, 51.5, 29.5, 0.0, 4.0 * DEG, 0.0);
                p.ear_l = Ear::new(14.0 * DEG, 6.0 * DEG);
                p.ear_r = Ear::new(14.0 * DEG, 6.0 * DEG);
                p.leg_fl = LegTarget::new(8.4, 10.0, 30.0, 0.52);
                p.leg_fr = LegTarget::new(-8.4, 12.5, 27.0, 0.60);
                p.leg_bl = LegTarget::new(8.8, 13.5, -24.0, 0.72);
                p.leg_br = LegTarget::new(-8.8, 11.0, -21.5, 0.62);
                p.tail.lift = 14.0 * DEG;
                p.tail.curl_up = 42.0 * DEG;
                p.tail.ground = 0.0;
                p.eyes.open = 1.08;
            });
            // Descending: chest drops first while pelvis rides high; front paws extend staggered toward target
            let descend = over(base, |p| {
                p.root.squash = 1.05;
                p.root.pitch = 8.0 * DEG;
                p.pelvis = TorsoJoint::new(-0.3, 32.5, -15.5, -2.0 * DEG);
                p.chest = TorsoJoint::new(0.3, 24.5, 17.5, 2.0 * DEG);
                p.head = Head::new(0.0, 46.5, 27.5, 0.0, 7.0 * DEG, 1.5 * DEG);
                p.ear_l = Ear::new(10.0 * DEG, 5.0 * DEG);
                p.ear_r = Ear::new(12.0 * DEG, 5.0 * DEG);
                p.leg_fl = LegTarget::new(9.2, 1.5, 30.5, 0.08);
                p.leg_fr = LegTarget::new(-9.2, 4.0, 27.5, 0.18);
                p.leg_bl = LegTarget::new(9.4, 11.0, -15.5, 0.52);
                p.leg_br = LegTarget::new(-9.4, 8.0, -13.0, 0.42);
                p.tail.lift = 44.0 * DEG;
                p.tail.curl_up = 46.0 * DEG;
                p.tail.ground = 0.15;
                p.eyes.open = 1.04;
            });
            // Stage 1 landing: front paws plant & absorb impact while pelvis finishes descending
            let front_touch = over(base, |p| {
                p.root.squash = 0.90;
                p.root.pitch = 3.0 * DEG;
                p.pelvis = TorsoJoint::new(-0.4, 24.0, -15.5, -1.5 * DEG);
                p.chest = TorsoJoint::new(0.3, 20.5, 16.0, 1.5 * DEG);
                p.head = Head::new(0.0, 43.0, 25.5, 0.0, 6.0 * DEG, 1.0 * DEG);
                p.ear_l = Ear::new(11.0 * DEG, 6.0 * DEG);
                p.ear_r = Ear::new(11.0 * DEG, 6.0 * DEG);
                p.leg_fl = LegTarget::new(10.2, 0.0, 22.5, 0.0);
                p.leg_fr = LegTarget::new(-10.2, 0.0, 20.0, 0.0);
                p.leg_bl = LegTarget::new(10.4, 1.5, -15.0, 0.06);
                p.leg_br = LegTarget::new(-10.4, 0.0, -16.5, 0.0);
                p.tail.lift = 60.0 * DEG;
                p.tail.curl_up = 56.0 * DEG;
                p.tail.ground = 0.85;
            });
            // Stage 2 landing: pelvis bottoms out softly while chest is already beginning to rebound
            let settle_squash = over(base, |p| {
                p.root.squash = 0.89;
                p.root.pitch = 0.0;
                p.pelvis = TorsoJoint::new(0.0, 20.5, -16.5, 0.0);
                p.chest = TorsoJoint::new(0.0, 23.0, 15.0, 0.0);
                p.head = Head::new(0.0, 44.5, 24.5, 0.0, 5.0 * DEG, 0.0);
                p.ear_l = Ear::new(9.0 * DEG, 4.5 * DEG);
                p.ear_r = Ear::new(9.0 * DEG, 4.5 * DEG);
                p.leg_fl = LegTarget::new(10.2, 0.0, 19.5, 0.0);
                p.leg_fr = LegTarget::new(-10.2, 0.0, 19.0, 0.0);
                p.leg_bl = LegTarget::new(10.4, 0.0, -16.5, 0.0);
                p.leg_br = LegTarget::new(-10.4, 0.0, -16.5, 0.0);
                p.tail.lift = 68.0 * DEG;
                p.tail.curl_up = 60.0 * DEG;
                p.tail.ground = 1.0;
            });
            let rebound = over(base, |p| {
                p.root.squash = 1.02;
                p.pelvis.y = 29.0;
                p.chest.y = 31.0;
                p.head.y = 54.5;
                p.head.pitch = -2.0 * DEG;
                p.tail.lift = 56.0 * DEG;
                p.tail.curl_up = 58.0 * DEG;
            });
            HermiteSequence::new(
                &[
                    Keyframe::new(0.00, base, false),
                    Keyframe::new(0.14, crouch, false),
                    Keyframe::new(Self::JUMP_TAKEOFF_PROGRESS, push_off, false),
                    Keyframe::new(0.35, ascend, false),
                    Keyframe::new(0.50, apex, false),
                    Keyframe::new(0.65, descend, false),
                    Keyframe::new(Self::JUMP_LAND_PROGRESS, front_touch, true),
                    Keyframe::new(0.83, settle_squash, false),
                    Keyframe::new(0.92, rebound, false),
                    Keyframe::new(1.00, base, false),
                ],
                &[
                    (PosePart::Tail, 0.045),
                    (PosePart::EarL, 0.03),
                    (PosePart::EarR, 0.03),
                ],
            )
        })
    }
}

// MARK: - 4. Sit (`dA`) & 5. Loading (`yq`) & 6. Sleep (`Wq`)

impl CatAnimations {
    fn eval_sit(q: f64) -> CatPose {
        let mut v = Self::sit_base();
        let c = 0.5 - 0.5 * cos_tau(2.0 * q);
        v.chest.y += 0.9 * c;
        v.head.y += 1.3 * (0.5 - 0.5 * cos_tau(2.0 * q - 0.08));
        v.head.x += 0.5 * sin_tau(q);
        v.head.roll += 3.0 * DEG * sin_tau(q);
        v.tail.curl_side += 16.0 * DEG * sin_tau(q - 0.1);
        v.tail.side += 4.0 * DEG * sin_tau(q);
        v.tail.curl_up += 14.0 * DEG * bump(q, 0.55, 0.13);
        v.eyes.open = 1.0 - bump(q, 0.4, 0.035);
        let twitch = bump(q, 0.7, 0.025);
        v.ear_r.splay += 22.0 * DEG * twitch;
        v.ear_r.pitch += 12.0 * DEG * twitch;
        v
    }

    fn eval_loading(q: f64) -> CatPose {
        let mut v = Self::sit_base();
        let c = 0.5 - 0.5 * cos_tau(2.0 * q);
        v.chest.y += 0.8 * c;
        v.head.y += 1.3 * (0.5 - 0.5 * cos_tau(2.0 * q - 0.08));
        let a = win(q, 0.12, 0.46, 0.09);
        let b = win(q, 0.58, 0.92, 0.09);
        v.head.roll += 9.0 * DEG * a - 8.0 * DEG * b;
        v.head.x += 1.6 * a - 1.4 * b;
        v.ear_l.splay += 5.0 * DEG * a;
        v.ear_r.splay += 5.0 * DEG * b;
        v.eyes.look_x = 0.0;
        v.eyes.open = 1.0 - bump(q, 0.53, 0.03);
        v.tail.curl_side += 16.0 * DEG * sin_tau(q - 0.1);
        v.tail.side += 4.0 * DEG * sin_tau(q);
        v.spinner.alpha = 1.0;
        v.spinner.phase = frac(0.75 + 4.0 * q);
        v
    }

    fn eval_sleep(q: f64) -> CatPose {
        let mut v = Self::sleep_base();
        let c = 0.5 - 0.5 * cos_tau(q);
        v.root.squash = 1.0 + 0.035 * c;
        v.chest.y += 1.3 * c;
        v.pelvis.y += 1.0 * c;
        v.head.y += 0.7 * (0.5 - 0.5 * cos_tau(q - 0.08));
        v.tail.curl_side += 5.0 * DEG * c;
        let twitch = bump(q, 0.72, 0.03) + 0.6 * bump(q, 0.79, 0.03);
        v.ear_l.splay += 14.0 * DEG * twitch;
        v.fx.zzz = 1.0;
        v.fx.phase = q;
        v
    }
}

// MARK: - 7. Lie down (`Oq` + `Fq`)

impl CatAnimations {
    /// Swift `lieDownSeq`.
    fn lie_down_seq() -> &'static HermiteSequence {
        LIE_DOWN_SEQ.get_or_init(|| {
            let q = over(Self::sit_base(), |p| {
                p.eyes.open = 1.0;
                p.head.pitch = 3.0 * DEG;
            });
            let q2 = over(q, |p| {
                p.head.y = 61.0;
            });
            let v = over(Self::sit_base(), |p| {
                p.pelvis.y = 11.0; p.pelvis.z = -12.0;
                p.chest.y = 12.0; p.chest.z = 6.0;
                p.head.y = 32.0; p.head.z = 16.0; p.head.pitch = 6.0 * DEG; p.head.yaw = 8.0 * DEG;
                p.leg_fl.x = 8.0; p.leg_fl.z = 24.0;
                p.leg_fr.x = -8.0; p.leg_fr.z = 24.0;
                p.leg_bl.x = 13.0; p.leg_bl.z = -5.0;
                p.leg_br.x = -12.0; p.leg_br.z = -6.0;
                p.tail.side = 112.0 * DEG; p.tail.curl_side = 0.0;
                p.eyes.open = 0.78;
            });
            let c = over(Self::sleep_base(), |p| {
                p.pelvis.y = 13.0;
                p.head.y = 22.0; p.head.x = 5.0; p.head.z = 21.0;
                p.head.yaw = 36.0 * DEG; p.head.roll = 5.0 * DEG; p.head.pitch = 2.0 * DEG;
                p.chest.y = 13.0;
                p.leg_fl.z = 19.0; p.leg_fl.curl = 0.6;
                p.leg_fr.z = 19.0; p.leg_fr.curl = 0.6;
                p.tail.curl_side = 100.0 * DEG;
                p.eyes.open = 0.08;
            });
            let a = over(Self::sleep_zero(), |p| {
                p.root.squash = 0.95;
                p.head.y = 13.2;
                p.fx.zzz = 0.0;
            });
            HermiteSequence::new(
                &[
                    Keyframe::new(0.00, Self::idle_zero(), false),
                    Keyframe::new(0.26, q, false),
                    Keyframe::new(0.36, q2, false),
                    Keyframe::new(0.58, v, false),
                    Keyframe::new(0.78, c, false),
                    Keyframe::new(0.90, a, false),
                    Keyframe::new(1.00, Self::sleep_zero(), false),
                ],
                &[
                    (PosePart::Tail, 0.05),
                    (PosePart::EarL, 0.03),
                    (PosePart::EarR, 0.03),
                    (PosePart::Head, 0.02),
                ],
            )
        })
    }

    fn eval_lie_down(q: f64) -> CatPose {
        let mut v = Self::lie_down_seq().evaluate(q);
        v.eyes.open *= 1.0 - bump(q, 0.33, 0.045);
        v.leg_bl.y += 3.5 * bump(q, 0.12, 0.07);
        v.leg_br.y += 3.5 * bump(q, 0.19, 0.07);
        v.leg_fl.y += 3.0 * bump(q, 0.43, 0.05);
        v.leg_fr.y += 3.0 * bump(q, 0.50, 0.05);
        v.fx.zzz = ss(0.92, 1.0, q);
        v.fx.phase = 0.0;
        v
    }
}

// MARK: - 8. Wake up (`VV` + `hV` + `lV` head-shake)

impl CatAnimations {
    /// Swift `wakeSeq`.
    fn wake_seq() -> &'static HermiteSequence {
        WAKE_SEQ.get_or_init(|| {
            let q = over(Self::sleep_base(), |p| {
                p.head.y = 24.0; p.head.x = 8.0; p.head.yaw = 26.0 * DEG; p.head.roll = 4.0 * DEG; p.head.pitch = 0.0;
                p.eyes.open = 0.55;
                p.fx.zzz = 0.0;
            });
            let q2 = over(q, |p| {
                p.head.y = 24.6;
            });
            let v = over(Self::idle_zero(), |p| {
                p.pelvis.y = 21.0; p.pelvis.z = -14.0;
                p.chest.y = 19.0; p.chest.z = 7.0;
                p.head.y = 40.0; p.head.z = 18.0; p.head.pitch = 4.0 * DEG;
                p.leg_fl.z = 20.0; p.leg_fr.z = 20.0;
                p.tail.lift = 30.0 * DEG; p.tail.side = 20.0 * DEG; p.tail.curl_side = 30.0 * DEG;
                p.eyes.open = 0.6;
            });
            let c = over(Self::idle_zero(), |p| {
                p.pelvis.y = 32.0; p.pelvis.z = -18.0;
                p.chest.y = 13.0; p.chest.z = 7.0;
                p.head.y = 27.0; p.head.z = 21.0; p.head.pitch = -8.0 * DEG;
                p.leg_fl.x = 11.0; p.leg_fl.z = 38.0;
                p.leg_fr.x = -11.0; p.leg_fr.z = 38.0;
                p.leg_bl.x = 11.0; p.leg_bl.z = -18.0;
                p.leg_br.x = -11.0; p.leg_br.z = -18.0;
                p.ear_l.pitch = 13.0 * DEG; p.ear_l.splay = 10.0 * DEG;
                p.ear_r.pitch = 13.0 * DEG; p.ear_r.splay = 10.0 * DEG;
                p.tail.lift = 88.0 * DEG; p.tail.curl_up = 55.0 * DEG;
                p.eyes.open = 0.0;
            });
            let a = over(c, |p| {
                p.pelvis.y = 33.5; p.pelvis.z = -19.0;
                p.chest.y = 11.5;
                p.head.y = 25.0; p.head.pitch = -14.0 * DEG;
                p.leg_fl.z = 40.0; p.leg_fr.z = 40.0;
                p.tail.lift = 96.0 * DEG; p.tail.curl_up = 40.0 * DEG;
            });
            let big_c = over(Self::idle_zero(), |p| {
                p.pelvis.y = 27.0;
                p.chest.y = 31.0; p.chest.z = 15.0;
                p.head.y = 55.0; p.head.z = 24.0; p.head.pitch = -3.0 * DEG;
                p.eyes.open = 0.35;
            });
            HermiteSequence::new(
                &[
                    Keyframe::new(0.00, Self::sleep_zero(), false),
                    Keyframe::new(0.13, q, false),
                    Keyframe::new(0.20, q2, false),
                    Keyframe::new(0.34, v, false),
                    Keyframe::new(0.46, c, false),
                    Keyframe::new(0.60, a, false),
                    Keyframe::new(0.74, big_c, false),
                    Keyframe::new(0.90, Self::idle_zero(), false),
                    Keyframe::new(1.00, Self::idle_zero(), false),
                ],
                &[
                    (PosePart::Tail, 0.035),
                    (PosePart::EarL, 0.025),
                    (PosePart::EarR, 0.025),
                ],
            )
        })
    }

    /// Adorable brisk head-shake with flapping ears (`lV` in `clips.js`).
    fn apply_head_shake(p: &mut CatPose, q: f64, start: f64, end: f64, cycles: f64) {
        // Swift: `guard q > start && q < end else { return }`
        if !(q > start && q < end) {
            return;
        }
        let u = (q - start) / (end - start);
        let env = (std::f64::consts::PI * u).sin().powf(1.2);
        let j = sin_tau(cycles * u);
        let ea = sin_tau(cycles * u - 0.16);
        p.head.roll += 15.0 * DEG * env * j;
        p.head.yaw += 13.0 * DEG * env * j;
        p.ear_l.splay += 20.0 * DEG * env * (0.6 - ea);
        p.ear_r.splay += 20.0 * DEG * env * (0.6 + ea);
        p.chest.roll += 4.0 * DEG * env * sin_tau(cycles * u - 0.1);
        p.tail.curl_side -= 14.0 * DEG * env * sin_tau(cycles * u - 0.3);
        p.eyes.open *= 1.0 - 0.95 * ss(0.0, 0.2, u) * (1.0 - ss(0.8, 1.0, u));
    }

    fn eval_wake(q: f64) -> CatPose {
        let mut v = Self::wake_seq().evaluate(q);
        v.fx.zzz = 1.0 - ss(0.0, 0.09, q);
        v.fx.phase = 0.0;
        v.leg_fl.y += 4.0 * bump(q, 0.27, 0.05) + 3.0 * bump(q, 0.40, 0.05) + 5.0 * bump(q, 0.66, 0.05);
        v.leg_fr.y += 4.0 * bump(q, 0.31, 0.05) + 3.0 * bump(q, 0.43, 0.05) + 5.0 * bump(q, 0.70, 0.05);
        let quiver = win(q, 0.44, 0.62, 0.05) * (q * 230.0).sin();
        v.tail.curl_side += 8.0 * DEG * quiver;
        Self::apply_head_shake(&mut v, q, 0.76, 0.93, 3.5);
        v.eyes.open *= 1.0 - bump(q, 0.17, 0.03);
        v
    }
}

// MARK: - 9 & 10. Left Paw / Right Paw (`mA`, `lq`, `IA`, `fA`, `ZA`)

impl CatAnimations {
    const PAW_HIT_TIME: f64 = 0.4;
    const PAW_REACH_X: f64 = 5.0;
    const PAW_REACH_Z: f64 = 40.0;

    /// Swift `buildSinglePawSeq(base:wideTurn:)`.
    fn build_single_paw_seq(base: CatPose, wide_turn: bool) -> HermiteSequence {
        let mut windup: CatPose;
        if wide_turn {
            windup = over(base, |p| {
                p.root.yaw = 24.0 * DEG;
                p.pelvis.x = 0.0; p.pelvis.y = 21.0; p.pelvis.z = -13.0;
                p.chest.x = -4.0; p.chest.y = 36.0; p.chest.z = 7.0; p.chest.roll = 10.0 * DEG;
                p.head.x = -9.0; p.head.y = 57.0; p.head.z = 14.0;
                p.head.yaw = 2.0 * DEG; p.head.pitch = 2.0 * DEG; p.head.roll = -16.0 * DEG;
                p.leg_fl = LegTarget::new(38.0, 55.0, 10.0, 0.1);
            });
        } else {
            windup = over(base, |p| {
                p.root.yaw = 0.0;
                p.pelvis.x = 0.0; p.pelvis.y = 21.0; p.pelvis.z = -15.0;
                p.chest.x = -4.0; p.chest.y = 36.0; p.chest.z = 2.0; p.chest.roll = 10.0 * DEG;
                p.head.x = -9.0; p.head.y = 57.0; p.head.z = 6.0;
                p.head.yaw = 4.0 * DEG; p.head.pitch = 2.0 * DEG; p.head.roll = -14.0 * DEG;
                p.leg_fl = LegTarget::new(27.0, 47.0, 26.0, 0.15);
            });
        }
        windup.leg_fr.z = 16.0;
        windup.ear_l.pitch = 10.0 * DEG;
        windup.ear_r.pitch = 10.0 * DEG;
        windup.tail.side = -10.0 * DEG;
        windup.tail.curl_side = -24.0 * DEG;

        let strike = over(base, |p| {
            p.pelvis.x = 0.0; p.pelvis.y = 26.5; p.pelvis.z = -12.0;
            p.chest.x = 2.0; p.chest.y = 20.5; p.chest.z = 18.0; p.chest.roll = 7.0 * DEG;
            p.head.x = 0.0; p.head.y = 39.0; p.head.z = 25.0;
            p.head.yaw = 6.0 * DEG; p.head.pitch = 14.0 * DEG; p.head.roll = 5.0 * DEG;
            p.leg_fl = LegTarget::new(Self::PAW_REACH_X, 0.0, Self::PAW_REACH_Z, 0.0);
            p.leg_fr.z = 16.0;
            p.ear_l.pitch = 24.0 * DEG; p.ear_l.splay = 6.0 * DEG;
            p.ear_r.pitch = 24.0 * DEG; p.ear_r.splay = 6.0 * DEG;
            p.tail.lift = 60.0 * DEG; p.tail.side = 4.0 * DEG; p.tail.curl_side = 4.0 * DEG;
        });
        let follow = over(strike, |p| {
            p.chest.y = 19.8;
            p.head.y = 38.0;
            p.leg_fl.z = Self::PAW_REACH_Z + 0.6;
        });
        let recover = over(base, |p| {
            p.chest.y = 28.0; p.chest.z = 14.5;
            p.head.y = 50.0; p.head.z = 23.5; p.head.pitch = 4.0 * DEG;
            p.leg_fl = LegTarget::new(9.0, 7.0, 25.0, 0.5);
        });

        HermiteSequence::new(
            &[
                Keyframe::new(0.00, base, false),
                Keyframe::new(0.24, windup, false),
                Keyframe::new(Self::PAW_HIT_TIME, strike, true),
                Keyframe::new(0.55, follow, false),
                Keyframe::new(0.76, recover, false),
                Keyframe::new(1.00, base, false),
            ],
            &[
                (PosePart::Tail, 0.07),
                (PosePart::EarL, 0.03),
                (PosePart::EarR, 0.03),
            ],
        )
    }

    /// Swift `leftPawWideSeq`.
    fn left_paw_wide_seq() -> &'static HermiteSequence {
        LEFT_PAW_WIDE_SEQ.get_or_init(|| Self::build_single_paw_seq(Self::idle_zero(), true))
    }

    /// Swift `leftPawFrontSeq`.
    fn left_paw_front_seq() -> &'static HermiteSequence {
        LEFT_PAW_FRONT_SEQ.get_or_init(|| Self::build_single_paw_seq(Self::idle_zero(), false))
    }

    /// Swift `rightPawWideSeq`.
    fn right_paw_wide_seq() -> &'static HermiteSequence {
        RIGHT_PAW_WIDE_SEQ.get_or_init(|| Self::build_single_paw_seq(Self::idle_zero().mirrored_x(), true))
    }

    /// Swift `rightPawFrontSeq`.
    fn right_paw_front_seq() -> &'static HermiteSequence {
        RIGHT_PAW_FRONT_SEQ.get_or_init(|| Self::build_single_paw_seq(Self::idle_zero().mirrored_x(), false))
    }

    fn paw_turn_blend(yaw: f64, side: f64) -> f64 {
        ss(-0.6, 0.6, -side * yaw.sin()).max(ss(-0.1, 0.6, -yaw.cos()))
    }

    fn eval_single_paw(q: f64, yaw: f64, side: f64) -> CatPose {
        let blend_w = Self::paw_turn_blend(yaw, side);
        let mut a: CatPose = if side > 0.0 {
            CatPose::lerp(
                &Self::left_paw_front_seq().evaluate(q),
                &Self::left_paw_wide_seq().evaluate(q),
                blend_w,
            )
        } else {
            CatPose::lerp(
                &Self::right_paw_front_seq().evaluate(q),
                &Self::right_paw_wide_seq().evaluate(q),
                blend_w,
            )
        };
        let cy = a.root.yaw.cos();
        let sy = a.root.yaw.sin();
        // Pin non-striking feet while upper body twists
        let fr_x = a.leg_fr.x;
        let fr_z = a.leg_fr.z;
        a.leg_fr.x = fr_x * cy - fr_z * sy; a.leg_fr.z = fr_z * cy + fr_x * sy;
        let bl_x = a.leg_bl.x;
        let bl_z = a.leg_bl.z;
        a.leg_bl.x = bl_x * cy - bl_z * sy; a.leg_bl.z = bl_z * cy + bl_x * sy;
        let br_x = a.leg_br.x;
        let br_z = a.leg_br.z;
        a.leg_br.x = br_x * cy - br_z * sy; a.leg_br.z = br_z * cy + br_x * sy;

        a.fx.impact_l = if q < Self::PAW_HIT_TIME {
            0.0
        } else {
            clamp01(1.0 - (q - Self::PAW_HIT_TIME) / 0.36).powf(1.4)
        };
        if q >= Self::PAW_HIT_TIME {
            a.fx.phase = if q < 1.0 {
                clamp01((q - Self::PAW_HIT_TIME) / 0.36)
            } else {
                0.0
            };
        }
        if side > 0.0 {
            a
        } else {
            a.mirrored_x()
        }
    }

    fn eval_paw_left(q: f64, yaw: f64) -> CatPose {
        Self::eval_single_paw(q, yaw, 1.0)
    }

    fn eval_paw_right(q: f64, yaw: f64) -> CatPose {
        Self::eval_single_paw(q, yaw, -1.0)
    }
}

// MARK: - 11. Both Paws (`Mq` + `xq`)

impl CatAnimations {
    /// Swift `bothPawsSeq`.
    fn both_paws_seq() -> &'static HermiteSequence {
        BOTH_PAWS_SEQ.get_or_init(|| {
            // Swift nested helper `sym(_ leg:_ mutate:)`; a Rust nested `fn` cannot capture,
            // so it references `CatAnimations::idle_zero()` explicitly.
            fn sym(leg: LegTarget, mutate: impl FnOnce(&mut CatPose)) -> CatPose {
                over(CatAnimations::idle_zero(), |p| {
                    mutate(p);
                    p.leg_fl = leg;
                    p.leg_fr = LegTarget::new(-leg.x, leg.y, leg.z, leg.curl);
                })
            }
            let k1 = sym(LegTarget::new(11.0, 4.0, 19.0, 0.5), |p| {
                p.pelvis.y = 22.0; p.pelvis.z = -15.0;
                p.chest.y = 25.0; p.chest.z = 9.0;
                p.head.x = 0.0; p.head.y = 46.0; p.head.z = 19.0; p.head.pitch = 6.0 * DEG;
                p.ear_l.pitch = 8.0 * DEG; p.ear_r.pitch = 8.0 * DEG;
            });
            let k2 = sym(LegTarget::new(39.0, 58.0, 9.0, 0.1), |p| {
                p.pelvis.x = 0.0; p.pelvis.y = 21.0; p.pelvis.z = -13.0;
                p.chest.x = 0.0; p.chest.y = 43.0; p.chest.z = 0.0;
                p.head = Head::new(0.0, 65.0, 6.0, 0.0, -4.0 * DEG, 0.0);
                p.ear_l.pitch = 10.0 * DEG; p.ear_l.splay = 8.0 * DEG;
                p.ear_r.pitch = 10.0 * DEG; p.ear_r.splay = 8.0 * DEG;
                p.tail.lift = 25.0 * DEG; p.tail.curl_up = 50.0 * DEG; p.tail.side = 0.0; p.tail.curl_side = 0.0;
                p.eyes.open = 1.12;
            });
            let k3 = sym(LegTarget::new(7.5, 0.0, Self::PAW_REACH_Z, 0.0), |p| {
                p.pelvis.x = 0.0; p.pelvis.y = 28.0; p.pelvis.z = -11.0;
                p.chest.x = 0.0; p.chest.y = 19.5; p.chest.z = 18.0;
                p.head = Head::new(0.0, 37.0, 26.0, 0.0, 16.0 * DEG, 0.0);
                p.ear_l.pitch = 28.0 * DEG; p.ear_l.splay = 10.0 * DEG;
                p.ear_r.pitch = 28.0 * DEG; p.ear_r.splay = 10.0 * DEG;
                p.tail.lift = 72.0 * DEG; p.tail.side = 0.0; p.tail.curl_side = 0.0;
            });
            let k4 = over(k3, |p| {
                p.chest.y = 18.6;
                p.head.y = 35.5;
            });
            let k5 = sym(LegTarget::new(9.5, 6.0, 25.0, 0.5), |p| {
                p.chest.y = 28.0; p.chest.z = 14.5;
                p.head.x = 0.0; p.head.y = 50.0; p.head.z = 23.5; p.head.pitch = 4.0 * DEG;
            });
            HermiteSequence::new(
                &[
                    Keyframe::new(0.00, Self::idle_zero(), false),
                    Keyframe::new(0.07, k1, false),
                    Keyframe::new(0.27, k2, false),
                    Keyframe::new(Self::PAW_HIT_TIME, k3, true),
                    Keyframe::new(0.56, k4, false),
                    Keyframe::new(0.78, k5, false),
                    Keyframe::new(1.00, Self::idle_zero(), false),
                ],
                &[
                    (PosePart::Tail, 0.07),
                    (PosePart::EarL, 0.03),
                    (PosePart::EarR, 0.03),
                ],
            )
        })
    }

    fn eval_paw_both(q: f64, yaw: f64) -> CatPose {
        let mut c = Self::both_paws_seq().evaluate(q);
        let a = -38.0 * DEG * yaw.sin() * ss(0.04, 0.24, q) * (1.0 - ss(0.28, Self::PAW_HIT_TIME, q));
        c.root.yaw += a;
        let ca = a.cos();
        let sa = a.sin();
        let bl_x = c.leg_bl.x;
        let bl_z = c.leg_bl.z;
        c.leg_bl.x = bl_x * ca - bl_z * sa; c.leg_bl.z = bl_z * ca + bl_x * sa;
        let br_x = c.leg_br.x;
        let br_z = c.leg_br.z;
        c.leg_br.x = br_x * ca - br_z * sa; c.leg_br.z = br_z * ca + br_x * sa;

        let impact = if q < Self::PAW_HIT_TIME {
            0.0
        } else {
            clamp01(1.0 - (q - Self::PAW_HIT_TIME) / 0.36).powf(1.4)
        };
        c.fx.impact_l = impact;
        c.fx.impact_r = impact;
        if q >= Self::PAW_HIT_TIME {
            c.fx.phase = if q < 1.0 {
                clamp01((q - Self::PAW_HIT_TIME) / 0.36)
            } else {
                0.0
            };
        }
        c
    }
}

// MARK: - 12. Purr and turn (`Hq` + `oq` + `vq`)

impl CatAnimations {
    /// Pivoting foot-shuffle helper during in-place turns (`vq` in `clips.js`).
    fn apply_turn_steps(p: &mut CatPose, angle: f64, step_span: f64, duty: f64, lift_h: f64, weight: f64) {
        // Swift nested `stepLeg(_:phase:)` captures the outer parameters; a Rust nested `fn`
        // cannot capture, so those values are passed as extra parameters (same math).
        fn step_leg(
            leg: &mut LegTarget,
            phase: f64,
            angle: f64,
            step_span: f64,
            duty: f64,
            lift_h: f64,
            weight: f64,
        ) {
            let ea = frac(angle / step_span - phase);
            let mut qa: f64;
            let mut fa = 0.0;
            let mut qq = 0.0;
            if ea < duty {
                qa = step_span * (duty * 0.5 - ea);
            } else {
                let u = (ea - duty) / (1.0 - duty);
                qa = step_span * duty * (ss(0.0, 1.0, u) - 0.5);
                fa = (std::f64::consts::PI * u).sin();
                qq = fa * fa;
            }
            qa *= weight;
            let x0 = leg.x;
            let z0 = leg.z;
            let c = qa.cos();
            let s = qa.sin();
            leg.x = x0 * c + z0 * s;
            leg.z = z0 * c - x0 * s;
            leg.y += lift_h * weight * fa;
            leg.curl = leg.curl.max(0.9 * weight * qq);
        }
        step_leg(&mut p.leg_fl, 0.00, angle, step_span, duty, lift_h, weight);
        step_leg(&mut p.leg_br, 0.04, angle, step_span, duty, lift_h, weight);
        step_leg(&mut p.leg_fr, 0.50, angle, step_span, duty, lift_h, weight);
        step_leg(&mut p.leg_bl, 0.54, angle, step_span, duty, lift_h, weight);
    }

    /// Swift `purrSeq`.
    fn purr_seq() -> &'static HermiteSequence {
        PURR_SEQ.get_or_init(|| {
            let k1 = over(Self::idle_zero(), |p| {
                p.chest.y = 27.0;
                p.head.y = 49.0; p.head.pitch = 6.0 * DEG;
                p.pelvis.y = 26.0;
                p.tail.lift = 60.0 * DEG;
            });
            let k2 = over(Self::idle_zero(), |p| {
                p.chest.y = 32.0; p.chest.z = 14.0;
                p.pelvis.y = 29.5;
                p.head.y = 57.0; p.head.z = 22.0; p.head.pitch = -7.0 * DEG;
                p.tail.lift = 90.0 * DEG; p.tail.curl_up = 6.0 * DEG;
            });
            let k3 = over(Self::idle_zero(), |p| {
                p.chest.y = 28.5;
                p.head.y = 51.0;
            });
            HermiteSequence::new(
                &[
                    Keyframe::new(0.00, Self::idle_zero(), false),
                    Keyframe::new(0.07, k1, false),
                    Keyframe::new(0.17, k2, false),
                    Keyframe::new(0.84, k2, false),
                    Keyframe::new(0.93, k3, false),
                    Keyframe::new(1.00, Self::idle_zero(), false),
                ],
                &[
                    (PosePart::Tail, 0.03),
                    (PosePart::EarL, 0.02),
                    (PosePart::EarR, 0.02),
                ],
            )
        })
    }

    fn eval_purr360(q: f64) -> CatPose {
        let mut v = Self::purr_seq().evaluate(q);
        let c = win(q, 0.07, 0.95, 0.1);
        let a = clamp01((q - 0.09) / 0.8);
        let ramp = 0.16;
        let yaw_prog: f64 = if a < ramp {
            a * a / (2.0 * ramp)
        } else if a > 1.0 - ramp {
            1.0 - ramp - (1.0 - a) * (1.0 - a) / (2.0 * ramp)
        } else {
            a - ramp * 0.5
        };
        let yaw_angle = TAU * yaw_prog / (1.0 - ramp);
        v.root.yaw = if q >= 0.89 { TAU } else { yaw_angle };
        let step_count = 6.0;
        let j = v.root.yaw / TAU * step_count;
        // Swift passes `v.root.yaw` as the `angle` argument; read it before the `&mut` borrow.
        let root_yaw = v.root.yaw;
        Self::apply_turn_steps(&mut v, root_yaw, TAU / step_count, 0.56, 12.0, win(q, 0.08, 0.92, 0.07));

        let ea = 0.5 - 0.5 * cos_tau(2.0 * j - 0.05);
        v.chest.y += 1.9 * c * ea;
        v.pelvis.y += 1.6 * c * (0.5 - 0.5 * cos_tau(2.0 * j - 0.12));
        v.head.y += 2.0 * c * (0.5 - 0.5 * cos_tau(2.0 * j - 0.16));
        v.head.roll += 7.0 * DEG * c * sin_tau(j - 0.1);
        v.head.yaw += 14.0 * DEG * c;
        v.chest.roll += 4.0 * DEG * c * sin_tau(j);
        v.pelvis.roll -= 4.0 * DEG * c * sin_tau(j);
        v.tail.wave += 0.1 * c;
        v.tail.phase = -TAU * 9.0 * q;
        v.tail.curl_side += 9.0 * DEG * c * (TAU * 17.0 * q).sin() - 10.0 * DEG * c * win(q, 0.1, 0.9, 0.15);
        v.eyes.happy = ss(0.09, 0.14, q) * (1.0 - ss(0.9, 0.95, q));
        v.fx.purr = c;
        v.fx.hearts = win(q, 0.16, 0.97, 0.1);
        v.fx.phase = if q < 1.0 { frac(q * 2.0) } else { 0.0 };
        v
    }
}

// MARK: - 13. Spin and fall (`mV` + `rV` + `GA` + `aV`)

impl CatAnimations {
    const SPIN_A: f64 = 0.05;
    const SPIN_B: f64 = 0.40;
    const SPIN_TURNS: f64 = 3.0;

    /// Swift `spinIntegralTable` (201 entries).
    fn spin_integral_table() -> &'static [f64; 201] {
        SPIN_INTEGRAL_TABLE.get_or_init(|| {
            let mut c = [0.0; 201];
            for i in 0..200 {
                let u = (i as f64 + 0.5) / 200.0;
                let vel = 1.0f64.min(u / 0.14) * (1.0 - u).powf(0.75);
                c[i + 1] = c[i] + vel;
            }
            c
        })
    }

    fn spin_angle_at(q: f64) -> f64 {
        let table = Self::spin_integral_table();
        let idx_float = clamp01((q - Self::SPIN_A) / (Self::SPIN_B - Self::SPIN_A)) * 200.0;
        let i = (idx_float.floor() as i64).min(199) as usize;
        let t = idx_float - i as f64;
        Self::SPIN_TURNS * TAU * mix(table[i], table[i + 1], t) / table[200]
    }

    /// Swift `spinFallSeq`.
    fn spin_fall_seq() -> &'static HermiteSequence {
        SPIN_FALL_SEQ.get_or_init(|| {
            let wide_stance = over(Self::idle_zero(), |p| {
                p.leg_fl.x = 14.0; p.leg_fl.z = 19.0;
                p.leg_fr.x = -14.0; p.leg_fr.z = 19.0;
                p.leg_bl.x = 14.0; p.leg_bl.z = -19.0;
                p.leg_br.x = -14.0; p.leg_br.z = -19.0;
            });
            let k_v = over(Self::idle_zero(), |p| {
                p.root.yaw = -26.0 * DEG;
                p.chest.y = 22.0; p.pelvis.y = 21.0;
                p.head.y = 42.0; p.head.yaw = -14.0 * DEG;
                p.tail.side = 20.0 * DEG; p.tail.curl_side = 40.0 * DEG;
                p.ear_l.pitch = 8.0 * DEG; p.ear_r.pitch = 8.0 * DEG;
            });
            let k_c = over(wide_stance, |p| {
                p.chest.y = 26.0; p.pelvis.y = 24.0;
                p.head.y = 48.0; p.head.pitch = -2.0 * DEG;
                p.ear_l.pitch = 8.0 * DEG; p.ear_l.splay = 14.0 * DEG;
                p.ear_r.pitch = 8.0 * DEG; p.ear_r.splay = 14.0 * DEG;
                p.tail.lift = 30.0 * DEG; p.tail.curl_up = 10.0 * DEG; p.tail.side = -25.0 * DEG; p.tail.curl_side = -95.0 * DEG;
                p.eyes.dizzy = 0.7;
            });
            let k_a = over(wide_stance, |p| {
                p.root.roll = -10.0 * DEG;
                p.chest.x = 6.0; p.chest.y = 24.0;
                p.pelvis.x = 3.0; p.pelvis.y = 22.0;
                p.head.x = 12.0; p.head.y = 44.0; p.head.roll = -18.0 * DEG; p.head.pitch = 4.0 * DEG;
                p.tail.lift = 45.0 * DEG; p.tail.side = 25.0 * DEG; p.tail.curl_side = 60.0 * DEG;
                p.eyes.dizzy = 1.0;
                p.leg_fr = LegTarget::new(-14.0, 9.0, 21.0, 0.3);
                p.leg_br.y = 4.0;
            });
            let k_big_c = over(wide_stance, |p| {
                p.root.roll = 13.0 * DEG; p.root.yaw = -10.0 * DEG;
                p.chest.x = -6.0; p.chest.y = 25.0;
                p.pelvis.x = -4.0; p.pelvis.y = 22.0;
                p.head.x = -14.0; p.head.y = 45.0; p.head.roll = 20.0 * DEG; p.head.pitch = -6.0 * DEG;
                p.tail.lift = 60.0 * DEG; p.tail.side = -20.0 * DEG; p.tail.curl_side = -50.0 * DEG;
                p.eyes.dizzy = 1.0;
                p.leg_fl = LegTarget::new(18.0, 17.0, 22.0, 0.2);
                p.leg_bl.y = 9.0; p.leg_bl.x = 17.0;
            });
            let k_i = over(Self::idle_zero(), |p| {
                p.root.roll = 90.0 * DEG; p.root.yaw = -30.0 * DEG; p.root.x = 24.0; p.root.z = 6.0; p.root.y = 7.0;
                p.chest.y = 25.0; p.chest.z = 11.0;
                p.pelvis.y = 25.0;
                p.head.x = -2.0; p.head.y = 38.0; p.head.z = 27.0; p.head.yaw = 8.0 * DEG; p.head.pitch = 40.0 * DEG;
                p.leg_fl = LegTarget::new(12.0, -6.0, 18.0, 0.0);
                p.leg_fr = LegTarget::new(-6.0, -8.0, 23.0, 0.0);
                p.leg_bl = LegTarget::new(12.0, -6.0, -18.0, 0.0);
                p.leg_br = LegTarget::new(-6.0, -8.0, -23.0, 0.0);
                p.tail.lift = 25.0 * DEG; p.tail.side = -10.0 * DEG; p.tail.curl_up = 25.0 * DEG; p.tail.curl_side = 0.0;
                p.eyes.dizzy = 1.0;
            });
            let k_l = over(k_i, |p| {
                p.root.roll = 150.0 * DEG; p.root.yaw = -35.0 * DEG; p.root.x = 12.0; p.root.z = 9.0; p.root.y = 9.0;
                p.head.y = 34.0; p.head.yaw = -25.0 * DEG; p.head.pitch = 62.0 * DEG;
                p.leg_fl = LegTarget::new(24.0, -13.0, 13.0, 0.0);
                p.leg_fr = LegTarget::new(-24.0, -9.0, 12.0, 0.0);
                p.leg_bl = LegTarget::new(26.0, -8.0, -22.0, 0.0);
                p.leg_br = LegTarget::new(-18.0, -13.0, -22.0, 0.0);
                p.tail.side = 0.0; p.tail.curl_up = -20.0 * DEG; p.tail.curl_side = -55.0 * DEG;
            });
            let k_j = over(k_l, |p| {
                p.root.roll = 162.0 * DEG; p.root.y = 13.0;
                p.head.pitch = 50.0 * DEG;
                p.leg_fl = LegTarget::new(28.0, -14.0, 18.0, 0.0);
                p.leg_bl = LegTarget::new(30.0, -8.0, -28.0, 0.0);
                p.leg_fr.x = -23.0; p.leg_fr.y = -10.0;
                p.leg_br.x = -21.0; p.leg_br.y = -14.0;
                p.tail.curl_up = 20.0 * DEG;
            });
            let k_ea = over(Self::idle_zero(), |p| {
                p.root.roll = 34.0 * DEG; p.root.yaw = -14.0 * DEG; p.root.x = 8.0; p.root.y = 3.0;
                p.chest.y = 18.0; p.pelvis.y = 17.0;
                p.head.x = 5.0; p.head.y = 37.0; p.head.z = 21.0; p.head.pitch = 14.0 * DEG; p.head.roll = -16.0 * DEG;
                p.eyes.dizzy = 0.5;
                p.leg_fl.x = 15.0; p.leg_fl.z = 20.0;
                p.leg_fr.x = -6.0; p.leg_fr.z = 17.0;
                p.leg_bl.x = 14.0;
                p.leg_br.x = -7.0;
            });
            let k_z = over(wide_stance, |p| {
                p.chest.y = 25.0; p.pelvis.y = 23.5;
                p.head.y = 46.0; p.head.pitch = 5.0 * DEG;
            });

            HermiteSequence::new(
                &[
                    Keyframe::new(0.000, Self::idle_zero(), false),
                    Keyframe::new(0.050, k_v, false),
                    Keyframe::new(0.130, k_c, false),
                    Keyframe::new(0.340, k_c, false),
                    Keyframe::new(0.430, k_a, false),
                    Keyframe::new(0.510, k_big_c, false),
                    Keyframe::new(0.570, k_i, true),
                    Keyframe::new(0.610, k_j, false),
                    Keyframe::new(0.650, k_l, false),
                    Keyframe::new(0.820, k_l, false),
                    Keyframe::new(0.885, k_ea, false),
                    Keyframe::new(0.925, k_z, false),
                    Keyframe::new(1.000, Self::idle_zero(), false),
                ],
                &[
                    (PosePart::Tail, 0.02),
                    (PosePart::EarL, 0.012),
                    (PosePart::EarR, 0.012),
                ],
            )
        })
    }

    /// Transfers `root.x/z` into body-local coordinates across `root.roll` (`aV` in `clips.js`).
    fn bake_root_shift_into_body(q: &mut CatPose) {
        let vx = q.root.x;
        let vz = q.root.z;
        let cr = q.root.roll.cos();
        let sr = q.root.roll.sin();
        q.root.x = 0.0;
        q.root.z = 0.0;
        let dx = vx * cr;
        let dy = -vx * sr;
        q.pelvis.x += dx; q.pelvis.y += dy; q.pelvis.z += vz;
        q.chest.x += dx;  q.chest.y += dy;  q.chest.z += vz;
        q.head.x += dx;   q.head.y += dy;   q.head.z += vz;
        q.leg_fl.x += dx;  q.leg_fl.y += dy;  q.leg_fl.z += vz;
        q.leg_fr.x += dx;  q.leg_fr.y += dy;  q.leg_fr.z += vz;
        q.leg_bl.x += dx;  q.leg_bl.y += dy;  q.leg_bl.z += vz;
        q.leg_br.x += dx;  q.leg_br.y += dy;  q.leg_br.z += vz;
    }

    fn eval_spin_fall(q: f64) -> CatPose {
        let mut v = Self::spin_fall_seq().evaluate(q);
        Self::bake_root_shift_into_body(&mut v);
        let c = clamp01((q - Self::SPIN_A) / (Self::SPIN_B - Self::SPIN_A));
        let a = Self::spin_angle_at(q);
        let w = win(q, 0.07, 0.43, 0.05);

        v.root.yaw += a;
        Self::apply_turn_steps(&mut v, a, TAU * 0.42, 0.5, 12.0, w);
        v.root.x += 3.5 * w * sin_tau(a / TAU);
        v.root.z += 3.5 * w * cos_tau(a / TAU);
        v.root.roll += 6.0 * DEG * w * sin_tau(c * 3.0);
        v.head.roll += 9.0 * DEG * w * sin_tau(c * 3.0 - 0.12);

        let kick_env = win(q, 0.64, 0.85, 0.05);
        let kick_t = (q - 0.64) / 0.115;
        v.leg_fl.z += 3.5 * kick_env * sin_tau(kick_t);
        v.leg_bl.z += 3.0 * kick_env * sin_tau(kick_t - 0.3);
        v.leg_fr.z += 2.0 * kick_env * sin_tau(kick_t - 0.5);
        v.leg_br.y += 2.0 * kick_env * sin_tau(kick_t - 0.2);
        v.head.roll += 7.0 * DEG * kick_env * sin_tau(kick_t * 0.5);
        v.tail.curl_up += 40.0 * DEG * bump(q, 0.745, 0.05);
        v.eyes.dizzy = ss(0.12, 0.2, q) * (1.0 - ss(0.885, 0.9, q));
        Self::apply_head_shake(&mut v, q, 0.885, 0.985, 3.0);
        v.eyes.phase = if q < 0.92 { 3.0 * q * TAU } else { 0.0 };
        v.fx.stars = ss(0.52, 0.6, q) * (1.0 - ss(0.85, 0.9, q));
        v.fx.phase = if q < 0.95 { frac(q * 3.0) } else { 0.0 };
        v
    }
}

// MARK: - 14. Stretch (`MV` / `stretchAt`) & Drag

impl CatAnimations {
    fn eval_stretch(q: f64) -> CatPose {
        // Swift: `evalStretchAt(q, height: 0)`
        Self::eval_stretch_at(q, 0.0)
    }

    /// Drag clip matching `controller.js` (`kA` grab blend: `stretchAt` upper body + extended front paws clutching target + walking hind legs!).
    fn eval_drag(q: f64) -> CatPose {
        let mut walk = Self::eval_walk(q);
        let grip = Self::eval_stretch_at(q, 2.0);

        walk.pelvis.x = mix(walk.pelvis.x, grip.pelvis.x, 0.85);
        walk.pelvis.y = mix(walk.pelvis.y, grip.pelvis.y, 0.85);
        walk.pelvis.z = mix(walk.pelvis.z, grip.pelvis.z, 0.85);
        walk.chest.x = mix(walk.chest.x, grip.chest.x, 0.90);
        walk.chest.y = mix(walk.chest.y, grip.chest.y, 0.90);
        walk.chest.z = mix(walk.chest.z, grip.chest.z, 0.90);
        walk.head.x = mix(walk.head.x, grip.head.x, 0.90);
        walk.head.y = mix(walk.head.y, grip.head.y, 0.90);
        walk.head.z = mix(walk.head.z, grip.head.z, 0.90);
        walk.head.pitch = mix(walk.head.pitch, grip.head.pitch, 0.90);
        walk.head.roll = mix(walk.head.roll, grip.head.roll, 0.90);
        walk.ear_l = grip.ear_l;
        walk.ear_r = grip.ear_r;
        walk.tail.lift = mix(walk.tail.lift, grip.tail.lift, 0.90);
        walk.tail.curl_up = mix(walk.tail.curl_up, grip.tail.curl_up, 0.90);
        walk.leg_fl = grip.leg_fl;
        walk.leg_fr = grip.leg_fr;
        walk.leg_bl.z -= 5.0;
        walk.leg_br.z -= 5.0;
        walk
    }
}

// MARK: - 15. Meow (`wA` + `f` / `scream` + `rA`)

impl CatAnimations {
    fn eval_meow(q: f64) -> CatPose {
        let mut v = Self::idle_zero();
        Self::apply_scream(&mut v, Self::meow_envelope(q), 1.0, q * 1.1);
        v
    }
}

// MARK: - 16. Roll (`Y` + `l`, plus interactive scroll curl helper)

impl CatAnimations {
    fn eval_roll_cycle(q: f64) -> CatPose {
        let mut v = Self::roll_base();
        let c = TAU * q;
        v.root.pitch = c;
        let a = (0.5 + 0.5 * (c - 130.0 * DEG).cos()).powf(1.5);
        let ear_p = (10.0 + 85.0 * a) * DEG;
        v.ear_l.pitch = ear_p;
        v.ear_r.pitch = ear_p;
        v.root.y = 2.0 * a;
        v.shadow.scale = 1.0 - 0.06 * a;
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All 70 packed channels of a pose must be finite (no NaN/inf anywhere).
    fn assert_pose_finite(p: &CatPose) {
        for (i, v) in pack_pose(p).iter().enumerate() {
            assert!(v.is_finite(), "channel {i} is not finite: {v}");
        }
    }

    #[test]
    fn evaluate_idle_zero_is_finite() {
        let p = CatAnimations::evaluate_default(CatClip::Idle, 0.0);
        assert_pose_finite(&p);
        // At q=0 no blink bump is active, so the eyes are fully open.
        assert!((p.eyes.open - 1.0).abs() < 1e-12);
    }

    #[test]
    fn all_clips_produce_finite_poses() {
        for clip in CatClip::ALL {
            for &progress in &[0.0, 0.13, 0.5, 0.77, 1.0, 1.4, -0.2] {
                assert_pose_finite(&CatAnimations::evaluate_default(clip, progress));
                assert_pose_finite(&CatAnimations::evaluate(clip, progress, 0.7, 12.3));
            }
        }
    }

    #[test]
    fn pack_unpack_roundtrip() {
        for clip in CatClip::ALL {
            let p = CatAnimations::evaluate_default(clip, 0.37);
            assert_eq!(unpack_pose(&pack_pose(&p)), p);
        }
    }

    #[test]
    fn blend_endpoints() {
        let a = CatAnimations::evaluate_default(CatClip::Idle, 0.25);
        let b = CatAnimations::evaluate_default(CatClip::Sit, 0.6);
        assert_eq!(CatAnimations::blend(a, b, 0.0), a);
        assert_eq!(CatAnimations::blend(a, b, 1.0), b);
        // Out-of-range weights are clamped to the endpoints.
        assert_eq!(CatAnimations::blend(a, b, -3.0), a);
        assert_eq!(CatAnimations::blend(a, b, 42.0), b);
        assert_pose_finite(&CatAnimations::blend(a, b, 0.5));
    }

    #[test]
    fn public_constants_match_swift() {
        assert_eq!(CatAnimations::JUMP_TAKEOFF_PROGRESS, 0.22);
        assert_eq!(CatAnimations::JUMP_LAND_PROGRESS, 0.76);
        assert_eq!(CatAnimations::LIE_DOWN_SEATED_PROGRESS, 0.36);
    }

    #[test]
    fn looping_wraps_and_one_shot_clamps() {
        // Idle loops: progress 1.25 wraps to 0.25 (frac is exact for these values).
        assert_eq!(
            CatAnimations::evaluate_default(CatClip::Idle, 1.25),
            CatAnimations::evaluate_default(CatClip::Idle, 0.25)
        );
        // Negative progress on a looping clip wraps via frac.
        assert_eq!(
            CatAnimations::evaluate_default(CatClip::Walk, -0.25),
            CatAnimations::evaluate_default(CatClip::Walk, 0.75)
        );
        // Jump is a one-shot: progress 1.4 clamps to 1.0.
        assert_eq!(
            CatAnimations::evaluate_default(CatClip::Jump, 1.4),
            CatAnimations::evaluate_default(CatClip::Jump, 1.0)
        );
    }

    #[test]
    fn jump_sequence_endpoints_are_exact_keyframes() {
        // First and last keyframes of `jumpSeq` are both `base`; at j=0 and j=1 the
        // Hermite basis reduces exactly to the endpoint values (lag ramps are 0 there).
        let base = over(CatAnimations::idle_zero(), |p| p.root.pivot_y = 24.0);
        assert_eq!(CatAnimations::jump_seq().evaluate(0.0), base);
        assert_eq!(CatAnimations::jump_seq().evaluate(1.0), base);
    }

    #[test]
    fn jump_airborne_parabola() {
        // Mid-air (q=0.5) the root follows the gravity parabola with the default peak of 46.
        let p = CatAnimations::evaluate_jump_default(0.5);
        assert!(p.root.y > 40.0, "root.y = {}", p.root.y);
        // On the ground before takeoff and after landing.
        assert_eq!(CatAnimations::evaluate_jump_default(0.1).root.y, 0.0);
        assert_eq!(CatAnimations::evaluate_jump_default(0.9).root.y, 0.0);
        // Peak height is clamped to [16, 68].
        let clamped = CatAnimations::evaluate_jump(0.5, 500.0, false);
        let default_peak = CatAnimations::evaluate_jump_default(0.5);
        assert!((clamped.root.y - default_peak.root.y * (68.0 / 46.0)).abs() < 1e-9);
    }

    #[test]
    fn meow_envelope_shape() {
        assert!(CatAnimations::meow_envelope(0.5) > 0.0);
        // The `- 0.16 * bump(q, 0.03, 0.05)` term makes the envelope negative at q=0.
        assert!(CatAnimations::meow_envelope(0.0) < 0.0);
        for &q in &[0.0, 0.1, 0.3, 0.5, 0.8, 1.0] {
            assert!(CatAnimations::meow_envelope(q).is_finite());
        }
    }

    #[test]
    fn apply_scream_layers_meow_fx() {
        let mut p = CatAnimations::evaluate_default(CatClip::Idle, 0.0);
        let before_mouth = p.mouth.open;
        CatAnimations::apply_scream(&mut p, 1.0, 1.0, 0.5);
        assert!(p.mouth.open > before_mouth);
        assert_eq!(p.fx.meow, 1.0);
        assert_eq!(p.fx.loud, 1.0);
        assert!((0.0..=2.0).contains(&p.fx.boil));
        assert_pose_finite(&p);
    }

    #[test]
    fn sit_stand_up_anticipation_endpoints() {
        // weight = 0 returns the idle base exactly (blend shortcut).
        assert_eq!(
            CatAnimations::evaluate_sit_stand_up_anticipation(0.0),
            CatAnimations::idle_zero()
        );
        // weight = 1 returns the modified pose exactly.
        let mut expected = CatAnimations::idle_zero();
        expected.pelvis.y += 1.5;
        expected.chest.y -= 2.0;
        expected.chest.z += 3.0;
        expected.head.y -= 3.0;
        expected.head.z += 3.5;
        expected.head.pitch += 4.0 * DEG;
        expected.tail.lift = 18.0 * DEG;
        expected.tail.curl_up = 20.0 * DEG;
        assert_eq!(
            CatAnimations::evaluate_sit_stand_up_anticipation(1.0),
            expected
        );
    }

    #[test]
    fn roll_curl_endpoints() {
        let angle = 1.234;
        // curl = 0 → pure idle base (lerp t = ss(0,1,0) = 0, landingBounce = 0).
        assert_eq!(
            CatAnimations::evaluate_roll_default(angle, 0.0),
            CatAnimations::idle_zero()
        );
        // curl >= 0.995 → pure roll cycle.
        let q = frac(angle / TAU);
        assert_eq!(
            CatAnimations::evaluate_roll(angle, 1.0, 0.0),
            CatAnimations::eval_roll_cycle(q)
        );
        assert_eq!(
            CatAnimations::evaluate_roll(angle, 0.997, 0.0),
            CatAnimations::eval_roll_cycle(q)
        );
    }

    #[test]
    fn stretch_at_height_moves_front_paws() {
        let ground = CatAnimations::eval_stretch_at_default(0.3);
        let raised = CatAnimations::eval_stretch_at(0.3, 20.0);
        assert_eq!(ground.leg_fl.y, 0.0);
        assert_eq!(raised.leg_fl.y, 20.0);
        assert_eq!(raised.leg_fr.y, 20.0);
        assert_pose_finite(&ground);
        assert_pose_finite(&raised);
    }
}
