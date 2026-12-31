//! Port of the IK skeleton / rig / projection half of
//! `CatCursorCore/Core/CatSkeleton.swift` — everything from
//! `// MARK: - CatRig Dimensions & Analytical 3D IK Solver` (Swift line 391) to the end of
//! the file (line 1039).
//!
//! Contains the `CatRigSpec` dimension constants, `CatRootFrame`, the solved-rig value
//! types (`SolvedLeg`, `EarSlice`, `SolvedEar`, `SolvedCatRig`), the analytical 2-bone IK
//! solver and ground-colliding tail solver (`CatRigSolver`), and the `CatProjection`
//! camera helpers (`rigScale`, `renderAnchorYFactor`, projection entry points).
//!
//! The `CatPose` parameter half of the Swift file (lines 1-390) is ported in
//! [`crate::pose`]. Coordinate space is identical to the Swift original: Y-up,
//! +Z forward (toward viewer at yaw=0), +X cat's left (see PORTING.md coordinate policy).

use crate::geom::Point;
use crate::pose::{CatPose, Ear, LegTarget, Root};
use crate::types::{CatClip, Vec3};

// MARK: - CatRig Dimensions & Analytical 3D IK Solver (Ported 1:1 from `rig.js`)

/// Rig dimension constants. Swift declares this as a caseless `enum` used purely as a
/// namespace; it is mirrored here as an uninhabited enum with associated constants.
pub enum CatRigSpec {}

impl CatRigSpec {
    pub const ELEVATION_DEG: f64 = 22.0;
    pub const ELEVATION_RAD: f64 = Self::ELEVATION_DEG * std::f64::consts::PI / 180.0;
    /// `sin(elevationRad)`. Exposed as a function rather than a `const` because `f64::sin`
    /// is not `const` on stable Rust; call sites use `CatRigSpec::sin_elev()` where the
    /// Swift original reads the property `CatRigSpec.sinElev`.
    #[inline(always)]
    pub fn sin_elev() -> f64 {
        Self::ELEVATION_RAD.sin()
    }
    /// `cos(elevationRad)` — see [`Self::sin_elev`].
    #[inline(always)]
    pub fn cos_elev() -> f64 {
        Self::ELEVATION_RAD.cos()
    }

    pub const HEAD_SCALE: f64 = 0.8;
    pub const HEAD_PULL: f64 = 0.85;

    // Exact `Iq` (DIM) from `rig.js`
    pub const SKULL: (f64, f64, f64) = (26.0, 20.0, 21.5);
    pub const THIGH: f64 = 11.5;
    pub const SHIN: f64 = 11.0;
    pub const UPPER: f64 = 10.5;
    pub const FORE: f64 = 10.5;
    pub const TAIL_N: i32 = 12;
    pub const TAIL_LEN: f64 = 52.0;
    pub const TAIL_R0: f64 = 4.5;
    pub const TAIL_R1: f64 = 1.7;
    pub const OUTLINE: f64 = 3.1;
    pub const EYE_AZ: f64 = 0.485;
    pub const EYE_EL: f64 = 0.12;
    pub const EYE_R: f64 = 5.6;
    pub const EYE_W: f64 = 1.5;
    pub const SPIN_EL: f64 = 0.99;
    pub const SPIN_R: f64 = 7.4;
    pub const SPOKE_L: f64 = 5.4;
    pub const SPOKE_W: f64 = 3.5;

    // Exact `mq.body` from `rig.js`
    pub const BODY_PELVIS: (f64, f64) = (14.8, 19.0);
    pub const BODY_MID: (f64, f64) = (14.4, 19.0);
    pub const BODY_CHEST: (f64, f64) = (14.6, 16.4);
    pub const BODY_NECK: (f64, f64) = (10.6, 12.6);
    pub const BODY_FRONT: (f64, f64) = (7.4, 6.4);
    pub const BODY_BACK0: (f64, f64) = (8.6, 12.0);
    pub const BODY_BACK1: (f64, f64) = (7.2, 9.5);
    pub const BODY_PAW: f64 = 5.1;
    pub const BODY_FOOT: (f64, f64, f64) = (4.5, 7.0, 5.2);
    pub const EAR_MELT: f64 = 2.0;

    // Exact ear constants `ZA` from `rig.js`
    pub const EAR_TIP_X: f64 = 15.5;
    pub const EAR_TIP_Y: f64 = 41.0;
    pub const EAR_TIP_Z: f64 = -2.5;
    pub const EAR_H: f64 = 25.0;

    /// Conversion ratio between external `pixelsPerUnit` (legacy ~34pt cursor / ~118pt mechanism)
    /// and `CatRig`'s internal pixel scale (`1 rig unit = pixelsPerUnit / rigUnitsPerUnit` points).
    /// Calibrated so `ppu = 117.6` (Mechanism 280pt) yields `scale ≈ 1.96` matching `cat-cursor-xi.vercel.app`.
    pub const RIG_UNITS_PER_UNIT: f64 = 60.0;

    /// Exact front-paw strike reach in rig units (`CA.reach = 40 + 1.8 = 41.8` in `controller.js`).
    pub const PAW_REACH_RIG_UNITS: f64 = 41.8;
}

/// Root squash-stretch & Z-X-Y Euler transform (`aq` in `rig.js`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CatRootFrame {
    pub root_x: f64,
    pub root_y: f64,
    pub root_z: f64,
    pub pivot_y: f64,
    pub kx: f64,
    pub sq: f64,
    pub lift: f64,

    cy: f64,
    sy: f64,
    cp: f64,
    sp: f64,
    cr: f64,
    sr: f64,
}

impl CatRootFrame {
    pub fn new(root: Root) -> CatRootFrame {
        // Swift: `min(max(root.squash, 0.4), 2.0)`
        let sq_val = root.squash.max(0.4).min(2.0);
        CatRootFrame {
            root_x: root.x,
            root_y: root.y,
            root_z: root.z,
            pivot_y: root.pivot_y,
            kx: 1.0 / sq_val.sqrt(),
            sq: sq_val,
            lift: 0.0,
            cy: root.yaw.cos(),
            sy: root.yaw.sin(),
            cp: root.pitch.cos(),
            sp: root.pitch.sin(),
            cr: root.roll.cos(),
            sr: root.roll.sin(),
        }
    }

    #[inline(always)]
    fn rotate(&self, m: f64, w: f64, t: f64) -> Vec3 {
        let ma = m * self.cr - w * self.sr;
        let x = m * self.sr + w * self.cr;
        let b = x * self.cp - t * self.sp;
        let u = x * self.sp + t * self.cp;
        Vec3::new(ma * self.cy + u * self.sy, b, -ma * self.sy + u * self.cy)
    }

    #[inline(always)]
    pub fn dir(&self, v: Vec3) -> Vec3 {
        self.rotate(v.x, v.y, v.z)
    }

    #[inline(always)]
    pub fn vec(&self, v: Vec3) -> Vec3 {
        self.rotate(v.x * self.kx, v.y * self.sq, v.z * self.kx)
    }

    #[inline(always)]
    pub fn pt(&self, v: Vec3) -> Vec3 {
        let w = self.rotate(v.x * self.kx, v.y * self.sq - self.pivot_y, v.z * self.kx);
        Vec3::new(
            w.x + self.root_x,
            w.y + self.pivot_y + self.root_y + self.lift,
            w.z + self.root_z,
        )
    }
}

/// Solved 3D articulated leg joints (`tA[nq]` in `rig.js`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolvedLeg {
    pub hip: Vec3,
    pub knee: Vec3,
    pub paw: Vec3,
    pub foot: Vec3,
    pub toe: Vec3,
    pub dir: Vec3,
    pub side: f64, // +1 left, -1 right
    pub is_front: bool,
    pub floor: Vec3,
}

/// Solved 3D ear segment (`LA` in `rig.js`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EarSlice {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub hw: f64,
    pub th: f64,
    pub a: f64,
    pub b: f64,
}

/// Solved 3D ear endpoints.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolvedEar {
    pub base: Vec3,
    pub tip: Vec3,
}

/// Complete analytical IK solution produced by `CatRigSolver::solve` (`fA` in `rig.js`).
#[derive(Clone, Debug, PartialEq)]
pub struct SolvedCatRig {
    pub root: Vec3,
    pub pelvis: Vec3,
    pub spine: Vec3,
    pub chest: Vec3,
    pub neck: Vec3,
    pub head: Vec3,
    pub ear_l: SolvedEar,
    pub ear_r: SolvedEar,
    pub leg_fl: SolvedLeg,
    pub leg_fr: SolvedLeg,
    pub leg_bl: SolvedLeg,
    pub leg_br: SolvedLeg,
    pub tail: Vec<Vec3>, // tailN + 1 = 13 points

    pub head_axis_x: Vec3,
    pub head_axis_y: Vec3,
    pub head_axis_z: Vec3,

    // Internal solver intermediates used by `CatRenderer` (`e._` in `rig.js`)
    pub frame: CatRootFrame,
    pub mid: Vec3,
    pub neck_ctl: Vec3,
    pub back: Vec3,
    pub up: f64,
    pub spine_len: f64,
}

impl SolvedCatRig {
    #[inline(always)]
    pub fn head_point(&self, x: f64, y: f64, z: f64) -> Vec3 {
        Vec3::new(
            self.head.x + self.head_axis_x.x * x + self.head_axis_y.x * y + self.head_axis_z.x * z,
            self.head.y + self.head_axis_x.y * x + self.head_axis_y.y * y + self.head_axis_z.y * z,
            self.head.z + self.head_axis_x.z * x + self.head_axis_y.z * y + self.head_axis_z.z * z,
        )
    }

    #[inline(always)]
    pub fn tail_radius(index: f64) -> f64 {
        let u = (index / CatRigSpec::TAIL_N as f64).powf(0.9);
        CatRigSpec::TAIL_R0 + (CatRigSpec::TAIL_R1 - CatRigSpec::TAIL_R0) * u
    }
}

/// Analytical IK & rig solver ported 1:1 from `rig.js` (`fA`, `YV`, `LA`, `CA`, `dq`).
/// Swift declares this as a caseless `enum` namespace; mirrored as an uninhabited enum.
pub enum CatRigSolver {}

impl CatRigSolver {
    #[inline(always)]
    fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
        // Swift: `v < lo ? lo : (v > hi ? hi : v)`
        if v < lo {
            lo
        } else if v > hi {
            hi
        } else {
            v
        }
    }

    #[inline(always)]
    fn smooth(e0: f64, e1: f64, x: f64) -> f64 {
        let f = Self::clamp((x - e0) / (e1 - e0), 0.0, 1.0);
        f * f * (3.0 - 2.0 * f)
    }

    #[inline(always)]
    fn mix(a: f64, b: f64, t: f64) -> f64 {
        a + (b - a) * t
    }

    /// Ear profile curve (`eq` and `CA` in `rig.js`).
    /// The `y` parameter corresponds to the Swift external label `depth` (`depth y: Double`).
    pub fn ear_slice(side: f64, ear: Ear, y: f64) -> EarSlice {
        #[inline(always)]
        fn curve(e: f64, r: f64, p: f64) -> f64 {
            r * (1.0 - (1.0 - (e / 34.0).min(1.0)).powf(p)).powf(0.86)
        }
        let fo = 1.0 + curve(y, 10.4, 1.9);
        let fi = 1.0 + curve(y, 12.5, 1.6);
        let fth = 1.0 + curve(y, 9.5, 1.5);
        let k = Self::smooth(-34.0, -10.0, -y);

        let ax = CatRigSpec::EAR_TIP_X + (fo - fi) * 0.5;
        let ay = CatRigSpec::EAR_TIP_Y - y;
        let az = CatRigSpec::EAR_TIP_Z + 0.06 * y;
        let g = 15.0;
        let e = 13.0;
        let s = -2.0;
        let pitch_ang = -ear.pitch * k;
        let splay_ang = -ear.splay * k;

        let mut w = ax - g;
        let mut t = ay - e;
        let mut ma = az - s;
        let cp = pitch_ang.cos();
        let sp = pitch_ang.sin();
        let cs = splay_ang.cos();
        let ss = splay_ang.sin();

        let mut tmp = t * cp - ma * sp;
        ma = t * sp + ma * cp;
        t = tmp;

        tmp = w * cs - t * ss;
        t = w * ss + t * cs;
        w = tmp;

        EarSlice {
            x: side * (g + w),
            y: e + t,
            z: s + ma,
            hw: (fo + fi) * 0.5,
            th: fth,
            a: pitch_ang,
            b: side * splay_ang,
        }
    }

    /// 2-bone analytical leg IK (`YV` in `rig.js`).
    /// Returns the Swift labeled tuple `(knee, paw)` as a plain `(Vec3, Vec3)` tuple.
    fn solve_two_bone_ik(
        hip: Vec3,
        target: Vec3,
        raw_upper: f64,
        raw_lower: f64,
        bend_hint: Vec3,
    ) -> (Vec3, Vec3) {
        let mut upper_len = raw_upper;
        let mut lower_len = raw_lower;
        let mut diff = target - hip;
        let mut dist = diff.length();
        let max_reach = (upper_len + lower_len) * 0.985;
        let mut clamped_target = target;

        if dist > max_reach {
            let stretch = (dist / max_reach).min(1.7);
            upper_len *= stretch;
            lower_len *= stretch;
            if dist > max_reach * 1.7 {
                clamped_target = hip + diff * (max_reach * 1.7 / dist);
                diff = clamped_target - hip;
                dist = max_reach * 1.7;
            }
        }

        let dir = diff.normalized(Vec3::new(0.0, -1.0, 0.0));
        let safe_dist = dist.max((upper_len - lower_len).abs() + 0.5);
        let mut pole = bend_hint - dir * bend_hint.dot(dir);
        if pole.length() < 0.05 {
            pole = Vec3::new(0.0, 1.0, 0.0) - dir * dir.y;
        }
        pole = pole.normalized(Vec3::new(0.0, 1.0, 0.0));

        let along = Self::clamp(
            (upper_len * upper_len - lower_len * lower_len + safe_dist * safe_dist) / (2.0 * safe_dist),
            -upper_len,
            upper_len,
        );
        let perp = 0.0_f64.max(upper_len * upper_len - along * along).sqrt();
        let knee = hip + dir * along + pole * perp;
        (knee, clamped_target)
    }

    /// Exact orthographic elevated 22° projection in Canvas 2D Y-down rig space (`dq` in `rig.js`).
    /// Returns the Swift labeled tuple `(x, y, depth)` as a plain `(f64, f64, f64)` tuple.
    #[inline(always)]
    pub fn project_rig_y_down(v: Vec3) -> (f64, f64, f64) {
        (
            v.x,
            v.z * CatRigSpec::sin_elev() - v.y * CatRigSpec::cos_elev(),
            v.z * CatRigSpec::cos_elev() + v.y * CatRigSpec::sin_elev(),
        )
    }

    /// Solves the complete articulated 3D skeleton for `pose` (`fA` in `rig.js`).
    pub fn solve(pose: &CatPose) -> SolvedCatRig {
        let mut frame = CatRootFrame::new(pose.root);
        let f_pelvis = Vec3::new(pose.pelvis.x, pose.pelvis.y, pose.pelvis.z);
        let f_chest = Vec3::new(pose.chest.x, pose.chest.y, pose.chest.z);
        let spine_vec = f_chest - f_pelvis;
        let spine_dir = spine_vec.normalized_or_z();
        let spine_len = spine_vec.length();
        let up_factor = Self::smooth(0.05, 0.85, spine_dir.y);

        let fwd =
            Vec3::new(spine_vec.x, 0.0, spine_vec.z.max(-6.0) + 9.0 + 6.0 * up_factor).normalized_or_z();
        let side_axis = Vec3::new(fwd.z, 0.0, -fwd.x);

        let torso_offset = |origin: Vec3, side: f64, width: f64, drop: f64, forward: f64, roll: f64| -> Vec3 {
            let cr = roll.cos();
            let sr = roll.sin();
            let kv = side * width;
            let uv = -drop;
            let fv = kv * cr - uv * sr;
            let gv = kv * sr + uv * cr;
            Vec3::new(origin.x, origin.y + gv, origin.z) + side_axis * fv + fwd * forward
        };

        let mut back_vec = Vec3::new(-fwd.x * up_factor, 1.0 - up_factor, -fwd.z * up_factor);
        back_vec = (back_vec - spine_dir * back_vec.dot(spine_dir)).normalized(Vec3::new(0.0, 1.0, 0.0));
        let arch = Self::clamp(1.5 + (28.0 - spine_len) * 0.35, -2.0, 7.0);
        let mid_local = f_pelvis.lerped(f_chest, 0.5) + back_vec * arch;

        // Automatic body lift so pelvis/chest never sink below ground during pitch/roll/squash
        let min_torso_y = (frame.pt(f_pelvis).y - pose.root.y).min(frame.pt(f_chest).y - pose.root.y);
        frame.lift = 0.0_f64.max(8.0 - min_torso_y);

        // Head orientation & auto floor clearance
        let h = pose.head;
        let cy = h.yaw.cos();
        let sy = h.yaw.sin();
        let cp = h.pitch.cos();
        let sp = h.pitch.sin();
        let cr = h.roll.cos();
        let sr = h.roll.sin();
        let head_rot = |nx: f64, ny: f64, nz: f64| -> Vec3 {
            let pa = nx * cr - ny * sr;
            let cq = nx * sr + ny * cr;
            let dq = cq * cp - nz * sp;
            let nq = cq * sp + nz * cp;
            Vec3::new(pa * cy + nq * sy, dq, -pa * sy + nq * cy)
        };

        let u_head = CatRigSpec::HEAD_SCALE;
        let axis_x = frame.vec(head_rot(u_head, 0.0, 0.0));
        let axis_y = frame.vec(head_rot(0.0, u_head, 0.0));
        let axis_z = frame.vec(head_rot(0.0, 0.0, u_head));
        let mut head_pos = frame.pt(f_chest.lerped(Vec3::new(h.x, h.y, h.z), CatRigSpec::HEAD_PULL));
        let sk = CatRigSpec::SKULL;
        let skull_half_height = (axis_x.y * sk.0).hypot(axis_y.y * sk.1).hypot(axis_z.y * sk.2);
        head_pos.y += 0.0_f64.max(skull_half_height - (head_pos.y - pose.root.y));

        let hp = |x: f64, y: f64, z: f64| -> Vec3 {
            Vec3::new(
                head_pos.x + axis_x.x * x + axis_y.x * y + axis_z.x * z,
                head_pos.y + axis_x.y * x + axis_y.y * y + axis_z.y * z,
                head_pos.z + axis_x.z * x + axis_y.z * y + axis_z.z * z,
            )
        };

        // Solve 4 articulated legs
        let solve_leg = |side: f64, is_front: bool, target: LegTarget| -> SolvedLeg {
            let hip_local = if is_front {
                torso_offset(f_chest, side, 8.6, 5.0 + 1.0 * up_factor, 1.0 + 9.5 * up_factor, pose.chest.roll)
            } else {
                torso_offset(f_pelvis, side, 9.2 + 2.0 * up_factor, 5.0 - 4.0 * up_factor, 2.5 * up_factor, pose.pelvis.roll)
            };
            let lift_factor = Self::smooth(4.0, 16.0, target.y);
            let curl_val = Self::clamp(target.curl, 0.0, 1.0);
            let base_foot_dir = (Vec3::new(0.1 * side, 0.0, 1.0) + fwd * 0.6).normalized_or_z();
            let paw_target = Vec3::new(target.x, target.y + 4.6, target.z);
            let limb_dir = (paw_target - hip_local).normalized(Vec3::new(0.0, -1.0, 0.0));
            let bend_cross = limb_dir.cross(side_axis);
            let bend_sign = if is_front { -1.0 } else { 1.0 };
            let side_dot_sq = limb_dir.dot(side_axis) * limb_dir.dot(side_axis);
            let bend_hint = Vec3::new(bend_cross.x * bend_sign, bend_cross.y * bend_sign, bend_cross.z * bend_sign)
                + (if is_front { Vec3::new(0.0, 1.0, 0.0) } else { fwd }) * (0.7 * bend_sign * side_dot_sq)
                + side_axis * (0.28 * side);

            let (ik_knee, ik_paw) = if is_front {
                Self::solve_two_bone_ik(hip_local, paw_target, CatRigSpec::UPPER, CatRigSpec::FORE, bend_hint)
            } else {
                Self::solve_two_bone_ik(hip_local, paw_target, CatRigSpec::THIGH, CatRigSpec::SHIN, bend_hint)
            };

            let shin_dir = ((ik_paw - ik_knee).normalized(Vec3::new(0.0, -1.0, 0.0))
                + fwd * (if is_front { 0.9 } else { 0.0 }))
            .normalized_or_z();
            let mut foot_dir = base_foot_dir.lerped(shin_dir, lift_factor * 0.85).normalized(base_foot_dir);
            foot_dir = foot_dir.lerped(Vec3::new(0.0, -1.0, -0.25), curl_val * 0.8).normalized(base_foot_dir);
            let mut foot_local = ik_paw + foot_dir * 1.8;
            foot_local.y -= 0.2;

            SolvedLeg {
                hip: frame.pt(hip_local),
                knee: frame.pt(ik_knee),
                paw: frame.pt(ik_paw),
                foot: frame.pt(foot_local),
                toe: frame.pt(foot_local + foot_dir * 6.5),
                dir: foot_dir,
                side,
                is_front,
                floor: frame.pt(Vec3::new(target.x, target.y, target.z)),
            }
        };

        let leg_fl = solve_leg(1.0, true, pose.leg_fl);
        let leg_fr = solve_leg(-1.0, true, pose.leg_fr);
        let leg_bl = solve_leg(1.0, false, pose.leg_bl);
        let leg_br = solve_leg(-1.0, false, pose.leg_br);

        // Solve 12-segment ground-colliding tail
        let tail_p = pose.tail;
        let tail_n = CatRigSpec::TAIL_N;
        let seg_len = CatRigSpec::TAIL_LEN / tail_n as f64;

        let mut t_tan = Vec3::new(
            -fwd.x * tail_p.lift.cos(),
            tail_p.lift.sin(),
            -fwd.z * tail_p.lift.cos(),
        );
        let mut t_up = Vec3::new(
            fwd.x * tail_p.lift.sin(),
            tail_p.lift.cos(),
            fwd.z * tail_p.lift.sin(),
        );
        t_tan = t_tan.rotated(Vec3::new(0.0, 1.0, 0.0), -tail_p.side);
        t_up = t_up.rotated(Vec3::new(0.0, 1.0, 0.0), -tail_p.side);

        let tail_base_local = f_pelvis
            + spine_dir * (-9.0 - 1.0 * up_factor)
            + fwd * (-3.0 - 7.0 * up_factor)
            + back_vec * (3.0 * (1.0 - up_factor));
        t_tan = frame.dir(t_tan);
        t_up = frame.dir(t_up);

        let mut tail_pts: Vec<Vec3> = Vec::new();
        tail_pts.reserve((tail_n + 1) as usize);
        let mut p0 = frame.pt(tail_base_local);
        let root_y = pose.root.y;
        let ground_weight = Self::clamp(tail_p.ground, 0.0, 1.0);
        if ground_weight > 0.0 {
            p0.y = p0.y.max(Self::mix(p0.y, root_y + SolvedCatRig::tail_radius(0.0), ground_weight));
        }
        tail_pts.push(p0);

        let mut prev_wave = 0.0;
        // Swift: `var horizDir: (x: Double, z: Double)` — kept as two f64 locals (x, z).
        let (mut horiz_dir_x, mut horiz_dir_z) = {
            let init_h =
                frame.dir(Vec3::new(-fwd.x, 0.0, -fwd.z).rotated(Vec3::new(0.0, 1.0, 0.0), -tail_p.side));
            let len_h = init_h.x.hypot(init_h.z);
            if len_h > 0.05 {
                (init_h.x / len_h, init_h.z / len_h)
            } else {
                (0.0, 1.0)
            }
        };

        for idx in 1..=tail_n {
            let lat_axis = t_up.cross(t_tan);
            let u = idx as f64 / tail_n as f64;
            let wave_val = tail_p.wave * (tail_p.phase - 3.6 * u).sin() * (0.15 + 0.85 * u);
            let d_side = tail_p.curl_side / tail_n as f64 + (wave_val - prev_wave);
            let d_up = tail_p.curl_up / tail_n as f64;
            prev_wave = wave_val;

            let tan_side =
                (t_tan + lat_axis * (-Self::clamp(d_side, -1.2, 1.2).tan())).normalized_or_z();
            let tan_curved = Vec3::new(
                tan_side.x * d_up.cos(),
                tan_side.y * d_up.cos(),
                tan_side.z * d_up.cos(),
            ) + t_up * d_up.sin();
            t_up = (t_up - tan_side * (d_up.sin() / 0.2_f64.max(d_up.cos()))).normalized_or_z();
            t_tan = tan_curved.normalized_or_z();
            t_up = (t_up - t_tan * t_up.dot(t_tan)).normalized_or_z();

            let prev_pt = tail_pts[(idx - 1) as usize];
            let mut next_pt = prev_pt + t_tan * seg_len;
            let floor_y = root_y + SolvedCatRig::tail_radius(idx as f64);

            if ground_weight > 0.0 && next_pt.y < floor_y {
                let raw_pt = next_pt;
                let raw_up = t_up;
                let pen = 1.0_f64.min((floor_y - next_pt.y) / seg_len);
                let clamped_y = Self::mix(next_pt.y, floor_y, ground_weight);
                let dy = Self::clamp(clamped_y - prev_pt.y, -seg_len, seg_len);
                let horiz_len = 0.05_f64.max(seg_len * seg_len - dy * dy).sqrt();
                let push = 0.0_f64.max(0.45 - (t_tan.x * horiz_dir_x + t_tan.z * horiz_dir_z));
                let mut hx = t_tan.x + horiz_dir_x * push;
                let mut hz = t_tan.z + horiz_dir_z * push;
                let h_norm = hx.hypot(hz);
                if h_norm > 1e-6 {
                    hx /= h_norm;
                    hz /= h_norm;
                } else {
                    hx = horiz_dir_x;
                    hz = horiz_dir_z;
                }
                next_pt = Vec3::new(prev_pt.x + hx * horiz_len, clamped_y, prev_pt.z + hz * horiz_len);
                t_tan = (next_pt - prev_pt).normalized_or_z();
                t_up = t_up + Vec3::new(0.0, 1.0, 0.0) * (3.0 * pen * ground_weight);
                t_up = (t_up - t_tan * t_up.dot(t_tan)).normalized(Vec3::new(0.0, 1.0, 0.0));
                if ground_weight < 1.0 {
                    next_pt = raw_pt.lerped(next_pt, ground_weight);
                    t_tan = (next_pt - prev_pt).normalized_or_z();
                    t_up = raw_up.lerped(t_up, ground_weight);
                    t_up = (t_up - t_tan * t_up.dot(t_tan)).normalized(raw_up);
                }
            }

            let cur_horiz = t_tan.x.hypot(t_tan.z);
            let blend_x = horiz_dir_x * (1.0 - cur_horiz) + t_tan.x;
            let blend_z = horiz_dir_z * (1.0 - cur_horiz) + t_tan.z;
            let blend_len = blend_x.hypot(blend_z);
            if blend_len > 1e-6 {
                horiz_dir_x = blend_x / blend_len;
                horiz_dir_z = blend_z / blend_len;
            }
            tail_pts.push(next_pt);
        }

        let pelvis_w = frame.pt(f_pelvis);
        let chest_w = frame.pt(f_chest);
        let spine_w = frame.pt(f_pelvis.lerped(f_chest, 0.5).lerped(mid_local, 0.5));
        let neck_ctl_local = f_chest + spine_dir * 6.0;
        let neck_ctl_w = frame.pt(neck_ctl_local);
        let neck_w = neck_ctl_w.lerped(head_pos, 0.45);

        let solve_ear = |side: f64, ear: Ear| -> SolvedEar {
            let tip_s = Self::ear_slice(side, ear, 0.0);
            let base_s = Self::ear_slice(side, ear, CatRigSpec::EAR_H);
            SolvedEar {
                base: hp(base_s.x, base_s.y, base_s.z),
                tip: hp(tip_s.x, tip_s.y, tip_s.z),
            }
        };

        SolvedCatRig {
            root: Vec3::new(pose.root.x, pose.root.y, pose.root.z),
            pelvis: pelvis_w,
            spine: spine_w,
            chest: chest_w,
            neck: neck_w,
            head: head_pos,
            ear_l: solve_ear(1.0, pose.ear_l),
            ear_r: solve_ear(-1.0, pose.ear_r),
            leg_fl,
            leg_fr,
            leg_bl,
            leg_br,
            tail: tail_pts,
            head_axis_x: axis_x,
            head_axis_y: axis_y,
            head_axis_z: axis_z,
            frame,
            mid: frame.pt(mid_local),
            neck_ctl: neck_ctl_w,
            back: frame.dir(back_vec),
            up: up_factor,
            spine_len,
        }
    }
}

// MARK: - Projection & Paw-Hotspot Alignment

/// Projected 2D point + depth & scale returned by `CatProjection`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProjectedPoint {
    pub point: Point,
    pub depth: f64,
    pub scale: f64,
}

impl ProjectedPoint {
    pub fn new(point: Point, depth: f64, scale: f64) -> ProjectedPoint {
        ProjectedPoint { point, depth, scale }
    }
}

/// 3D-to-2D orthographic camera projection matching `CatRig` (22° elevation, Y-up CoreGraphics).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CatProjection {
    pub center: Point,
    pub pixels_per_unit: f64,
    pub yaw: f64,
    pub body_roll: f64,
    pub body_pitch: f64,
    pub root_offset: Vec3,
    pub camera_pitch: f64,
}

impl CatProjection {
    /// Swift's init has default arguments `bodyRoll = 0`, `bodyPitch = 0`,
    /// `rootOffset = .zero`, `cameraPitch = CatRigSpec.elevationRad`; Rust has no default
    /// arguments, so call sites pass them explicitly (use `0.0`, `0.0`, `Vec3::ZERO`,
    /// `CatRigSpec::ELEVATION_RAD` for the Swift defaults).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        center: Point,
        pixels_per_unit: f64,
        yaw: f64,
        body_roll: f64,
        body_pitch: f64,
        root_offset: Vec3,
        camera_pitch: f64,
    ) -> CatProjection {
        CatProjection {
            center,
            pixels_per_unit,
            yaw,
            body_roll,
            body_pitch,
            root_offset,
            camera_pitch,
        }
    }

    /// Standard anchor Y offset below rect midY used identically by `CatRenderer` and paw-hotspot alignment.
    pub const RENDER_ANCHOR_Y_FACTOR: f64 = 0.56;

    /// Scale multiplier converting `CatRig` coordinates into points.
    #[inline(always)]
    pub fn rig_scale(pixels_per_unit: f64) -> f64 {
        pixels_per_unit / CatRigSpec::RIG_UNITS_PER_UNIT
    }

    /// Local 3D contact point directly at the cat's front-paw reach (`z = 41.8` rig units).
    /// The `clip` argument is unused in the Swift original as well (kept for signature fidelity).
    pub fn paw_contact_anchor(_clip: CatClip) -> Vec3 {
        Vec3::new(0.0, 0.0, CatRigSpec::PAW_REACH_RIG_UNITS)
    }

    /// Transforms a rig-space point (`CatRig` units) into world space after roll/pitch/offset/yaw.
    #[inline(always)]
    pub fn to_world(&self, local: Vec3) -> Vec3 {
        let mut v = local;
        if self.body_roll.abs() > 1e-5 {
            v = v.rotated_z(self.body_roll);
        }
        if self.body_pitch.abs() > 1e-5 {
            v = v.rotated_x(self.body_pitch);
        }
        v = v + self.root_offset;
        v.rotated_y(self.yaw)
    }

    /// Projects a rig-space 3D point into CoreGraphics (Y-up) 2D coordinates.
    #[inline(always)]
    pub fn project(&self, local: Vec3) -> ProjectedPoint {
        let w = self.to_world(local);
        let cos_p = self.camera_pitch.cos();
        let sin_p = self.camera_pitch.sin();
        let rig_s = Self::rig_scale(self.pixels_per_unit);

        let cx = w.x;
        let cy = w.y * cos_p - w.z * sin_p;
        let cz = w.y * sin_p + w.z * cos_p;

        let screen_x = self.center.x + cx * rig_s;
        let screen_y = self.center.y + cy * rig_s;
        ProjectedPoint::new(Point::new(screen_x, screen_y), cz, 1.0)
    }

    /// Returns the exact screen-space displacement from a render rect's center `(midX, midY)`
    /// to the given rig-space 3D point (e.g. front paw strike point), matching `CatRenderer.draw`.
    /// Swift default arguments `bodyRoll = 0`, `bodyPitch = 0`, `rootOffset = .zero` are
    /// explicit parameters here; `cameraPitch` defaults to `CatRigSpec::ELEVATION_RAD` as in Swift.
    pub fn screen_offset_from_center(
        local_point: Vec3,
        yaw: f64,
        pixels_per_unit: f64,
        body_roll: f64,
        body_pitch: f64,
        root_offset: Vec3,
    ) -> Point {
        let proj = CatProjection::new(
            Point::new(0.0, -(pixels_per_unit * Self::RENDER_ANCHOR_Y_FACTOR)),
            pixels_per_unit,
            yaw,
            body_roll,
            body_pitch,
            root_offset,
            CatRigSpec::ELEVATION_RAD,
        );
        proj.project(local_point).point
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_vec3_finite(v: Vec3) {
        assert!(
            v.x.is_finite() && v.y.is_finite() && v.z.is_finite(),
            "non-finite Vec3: {:?}",
            v
        );
    }

    fn assert_rig_finite(rig: &SolvedCatRig) {
        assert_vec3_finite(rig.root);
        assert_vec3_finite(rig.pelvis);
        assert_vec3_finite(rig.spine);
        assert_vec3_finite(rig.chest);
        assert_vec3_finite(rig.neck);
        assert_vec3_finite(rig.head);
        assert_vec3_finite(rig.ear_l.base);
        assert_vec3_finite(rig.ear_l.tip);
        assert_vec3_finite(rig.ear_r.base);
        assert_vec3_finite(rig.ear_r.tip);
        for leg in [&rig.leg_fl, &rig.leg_fr, &rig.leg_bl, &rig.leg_br] {
            assert_vec3_finite(leg.hip);
            assert_vec3_finite(leg.knee);
            assert_vec3_finite(leg.paw);
            assert_vec3_finite(leg.foot);
            assert_vec3_finite(leg.toe);
            assert_vec3_finite(leg.dir);
            assert_vec3_finite(leg.floor);
            assert!(leg.side.is_finite());
        }
        assert_eq!(rig.tail.len(), CatRigSpec::TAIL_N as usize + 1);
        for p in &rig.tail {
            assert_vec3_finite(*p);
        }
        assert_vec3_finite(rig.head_axis_x);
        assert_vec3_finite(rig.head_axis_y);
        assert_vec3_finite(rig.head_axis_z);
        assert_vec3_finite(rig.mid);
        assert_vec3_finite(rig.neck_ctl);
        assert_vec3_finite(rig.back);
        assert!(rig.up.is_finite() && rig.spine_len.is_finite());
    }

    #[test]
    fn solve_default_pose_finite_and_feet_on_ground() {
        let rig = CatRigSolver::solve(&CatPose::default());
        assert_rig_finite(&rig);
        // The default pose has an identity root transform, so the floor contact points
        // sit exactly at the leg targets' y = 0.
        for leg in [&rig.leg_fl, &rig.leg_fr, &rig.leg_bl, &rig.leg_br] {
            assert!(leg.floor.y.abs() < 1e-9, "floor y = {}", leg.floor.y);
            // Paw joint rests ~4.6 rig units above its floor contact.
            assert!(leg.paw.y > 0.0 && leg.paw.y < 8.0, "paw y = {}", leg.paw.y);
        }
        // Head sits above the pelvis in the default pose.
        assert!(rig.head.y > rig.pelvis.y);
        // headPoint(0,0,0) is the head origin itself.
        assert_eq!(rig.head_point(0.0, 0.0, 0.0), rig.head);
    }

    #[test]
    fn solve_neutral_standing_finite() {
        let rig = CatRigSolver::solve(&CatPose::neutral_standing());
        assert_rig_finite(&rig);
        for leg in [&rig.leg_fl, &rig.leg_fr, &rig.leg_bl, &rig.leg_br] {
            assert!(leg.floor.y.abs() < 1e-9, "floor y = {}", leg.floor.y);
        }
    }

    #[test]
    fn solve_extreme_pose_finite() {
        // Out-of-reach leg target + rotated/squashed/translated root + waving tail with
        // partial ground weight exercises the IK stretch/clamp and tail-collision branches.
        let mut pose = CatPose::default();
        pose.root.yaw = 0.7;
        pose.root.pitch = -0.3;
        pose.root.roll = 0.4;
        pose.root.squash = 1.8;
        pose.root.y = 5.0;
        pose.leg_fl = LegTarget::new(200.0, 30.0, 200.0, 1.0);
        pose.tail.wave = 2.0;
        pose.tail.ground = 0.5;
        let rig = CatRigSolver::solve(&pose);
        assert_rig_finite(&rig);
    }

    #[test]
    fn tail_radius_endpoints() {
        assert_eq!(SolvedCatRig::tail_radius(0.0), CatRigSpec::TAIL_R0);
        let at_tip = SolvedCatRig::tail_radius(CatRigSpec::TAIL_N as f64);
        assert!((at_tip - CatRigSpec::TAIL_R1).abs() < 1e-12, "tip radius = {}", at_tip);
    }

    #[test]
    fn ear_slice_finite_and_mirrored() {
        let s = CatRigSolver::ear_slice(1.0, Ear::default(), 0.0);
        assert!(s.x.is_finite() && s.y.is_finite() && s.z.is_finite());
        assert!(s.hw.is_finite() && s.th.is_finite() && s.a.is_finite() && s.b.is_finite());
        let s2 = CatRigSolver::ear_slice(-1.0, Ear::new(0.3, -0.2), CatRigSpec::EAR_H);
        assert!(s2.x.is_finite() && s2.y.is_finite() && s2.z.is_finite());
        // Mirroring the side negates x and b, leaving y/z/hw/th/a untouched.
        let a = CatRigSolver::ear_slice(1.0, Ear::new(0.3, -0.2), 5.0);
        let b = CatRigSolver::ear_slice(-1.0, Ear::new(0.3, -0.2), 5.0);
        assert!((a.x + b.x).abs() < 1e-12);
        assert!((a.b + b.b).abs() < 1e-12);
        assert_eq!(a.y, b.y);
        assert_eq!(a.z, b.z);
    }

    #[test]
    fn projection_helpers() {
        // Documented calibration: ppu = 117.6 (Mechanism 280pt) yields scale ≈ 1.96.
        assert!((CatProjection::rig_scale(117.6) - 1.96).abs() < 1e-12);
        assert_eq!(CatProjection::RENDER_ANCHOR_Y_FACTOR, 0.56);

        // Projecting the rig origin lands exactly on the projection center.
        let proj = CatProjection::new(
            Point::new(100.0, 200.0),
            60.0,
            0.0,
            0.0,
            0.0,
            Vec3::ZERO,
            CatRigSpec::ELEVATION_RAD,
        );
        let p = proj.project(Vec3::ZERO);
        assert!((p.point.x - 100.0).abs() < 1e-12);
        assert!((p.point.y - 200.0).abs() < 1e-12);
        assert!(p.depth.abs() < 1e-12);
        assert_eq!(p.scale, 1.0);

        // projectRigYDown matches the elevated 22° orthographic projection formula.
        let (x, y, depth) = CatRigSolver::project_rig_y_down(Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(x, 1.0);
        assert!((y - (3.0 * CatRigSpec::sin_elev() - 2.0 * CatRigSpec::cos_elev())).abs() < 1e-12);
        assert!(
            (depth - (3.0 * CatRigSpec::cos_elev() + 2.0 * CatRigSpec::sin_elev())).abs() < 1e-12
        );
    }

    #[test]
    fn screen_offset_from_center_matches_projection() {
        let ppu = 117.6;
        let offset = CatProjection::screen_offset_from_center(
            CatProjection::paw_contact_anchor(CatClip::LeftPaw),
            0.0,
            ppu,
            0.0,
            0.0,
            Vec3::ZERO,
        );
        // Internally the center is (0, -ppu * 0.56) and the camera pitch is ELEVATION_RAD.
        let rig_s = CatProjection::rig_scale(ppu);
        let expected_y = -(ppu * CatProjection::RENDER_ANCHOR_Y_FACTOR)
            + (0.0 * CatRigSpec::ELEVATION_RAD.cos() - CatRigSpec::PAW_REACH_RIG_UNITS
                * CatRigSpec::ELEVATION_RAD.sin())
                * rig_s;
        assert!(offset.x.abs() < 1e-12, "offset x = {}", offset.x);
        assert!((offset.y - expected_y).abs() < 1e-9, "offset y = {}", offset.y);
    }
}
