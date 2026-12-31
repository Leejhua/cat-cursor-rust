//! Port of the `CatPose` portion of `CatCursorCore/Core/CatSkeleton.swift`.
//!
//! Exact 3D procedural cat pose parameter set ported 1:1 from cat-cursor-xi.vercel.app
//! (`pose.js`). Coordinate space: Y-up, +Z forward (toward viewer at yaw=0), +X cat's left.
//! Rig scale: feet at y=0, standing head at y≈53, ear tips at y≈86, front paw reach z≈41.8.

use crate::types::{CatExpression, CatFXState, Vec3};

/// Exact 3D procedural cat pose parameter set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CatPose {
    pub root: Root,
    pub pelvis: TorsoJoint,
    pub chest: TorsoJoint,
    pub head: Head,
    pub ear_l: Ear,
    pub ear_r: Ear,
    pub leg_fl: LegTarget,
    pub leg_fr: LegTarget,
    pub leg_bl: LegTarget,
    pub leg_br: LegTarget,
    pub tail: TailParams,
    pub eyes: Eyes,
    pub mouth: Mouth,
    pub spinner: Spinner,
    pub shadow: Shadow,
    pub fx: CatFXState,
}

/// `CatPose.deg` — degrees to radians.
pub const DEG: f64 = std::f64::consts::PI / 180.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Root {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw: f64,
    pub pitch: f64,
    pub roll: f64,
    pub pivot_y: f64,
    pub squash: f64,
}

impl Default for Root {
    fn default() -> Self {
        Root {
            x: 0.0,
            y: 0.0,
            z: 0.0,
            yaw: 0.0,
            pitch: 0.0,
            roll: 0.0,
            pivot_y: 0.0,
            squash: 1.0,
        }
    }
}

impl Root {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        x: f64,
        y: f64,
        z: f64,
        yaw: f64,
        pitch: f64,
        roll: f64,
        pivot_y: f64,
        squash: f64,
    ) -> Root {
        Root { x, y, z, yaw, pitch, roll, pivot_y, squash }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TorsoJoint {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub roll: f64,
}

impl TorsoJoint {
    #[inline(always)]
    pub const fn new(x: f64, y: f64, z: f64, roll: f64) -> TorsoJoint {
        TorsoJoint { x, y, z, roll }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Head {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw: f64,
    pub pitch: f64,
    pub roll: f64,
}

impl Default for Head {
    fn default() -> Self {
        Head { x: 0.0, y: 50.0, z: 22.0, yaw: 0.0, pitch: 0.0, roll: 0.0 }
    }
}

impl Head {
    pub fn new(x: f64, y: f64, z: f64, yaw: f64, pitch: f64, roll: f64) -> Head {
        Head { x, y, z, yaw, pitch, roll }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Ear {
    pub pitch: f64,
    pub splay: f64,
}

impl Ear {
    #[inline(always)]
    pub const fn new(pitch: f64, splay: f64) -> Ear {
        Ear { pitch, splay }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LegTarget {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub curl: f64,
}

impl LegTarget {
    #[inline(always)]
    pub const fn new(x: f64, y: f64, z: f64, curl: f64) -> LegTarget {
        LegTarget { x, y, z, curl }
    }

    #[inline(always)]
    pub fn vec3(self) -> Vec3 {
        Vec3::new(self.x, self.y, self.z)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TailParams {
    pub lift: f64,
    pub side: f64,
    pub curl_up: f64,
    pub curl_side: f64,
    pub wave: f64,
    pub phase: f64,
    pub ground: f64,
}

impl Default for TailParams {
    fn default() -> Self {
        TailParams {
            lift: 35.0 * DEG,
            side: 0.0,
            curl_up: 40.0 * DEG,
            curl_side: 0.0,
            wave: 0.0,
            phase: 0.0,
            ground: 1.0,
        }
    }
}

impl TailParams {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        lift: f64,
        side: f64,
        curl_up: f64,
        curl_side: f64,
        wave: f64,
        phase: f64,
        ground: f64,
    ) -> TailParams {
        TailParams { lift, side, curl_up, curl_side, wave, phase, ground }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Eyes {
    pub open: f64,
    pub look_x: f64,
    pub look_y: f64,
    pub happy: f64,
    pub dizzy: f64,
    pub phase: f64,
}

impl Default for Eyes {
    fn default() -> Self {
        Eyes { open: 1.0, look_x: 0.0, look_y: 0.0, happy: 0.0, dizzy: 0.0, phase: 0.0 }
    }
}

impl Eyes {
    pub fn new(open: f64, look_x: f64, look_y: f64, happy: f64, dizzy: f64, phase: f64) -> Eyes {
        Eyes { open, look_x, look_y, happy, dizzy, phase }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mouth {
    pub open: f64,
}

impl Mouth {
    #[inline(always)]
    pub const fn new(open: f64) -> Mouth {
        Mouth { open }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Spinner {
    pub alpha: f64,
    pub phase: f64,
}

impl Spinner {
    #[inline(always)]
    pub const fn new(alpha: f64, phase: f64) -> Spinner {
        Spinner { alpha, phase }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub alpha: f64,
    pub scale: f64,
}

impl Default for Shadow {
    fn default() -> Self {
        Shadow { alpha: 1.0, scale: 1.0 }
    }
}

impl Shadow {
    #[inline(always)]
    pub const fn new(alpha: f64, scale: f64) -> Shadow {
        Shadow { alpha, scale }
    }
}

impl Default for CatPose {
    /// Matches the Swift memberwise `CatPose()` default init exactly.
    fn default() -> Self {
        CatPose {
            root: Root::default(),
            pelvis: TorsoJoint::new(0.0, 25.0, -15.0, 0.0),
            chest: TorsoJoint::new(0.0, 27.0, 13.0, 0.0),
            head: Head::default(),
            ear_l: Ear::default(),
            ear_r: Ear::default(),
            leg_fl: LegTarget::new(10.0, 0.0, 17.0, 0.0),
            leg_fr: LegTarget::new(-10.0, 0.0, 17.0, 0.0),
            leg_bl: LegTarget::new(10.0, 0.0, -17.0, 0.0),
            leg_br: LegTarget::new(-10.0, 0.0, -17.0, 0.0),
            tail: TailParams::default(),
            eyes: Eyes::default(),
            mouth: Mouth::default(),
            spinner: Spinner::default(),
            shadow: Shadow::default(),
            fx: CatFXState::default(),
        }
    }
}

impl CatPose {
    /// Exact `CatPose.rest()` from `pose.js`.
    #[inline(always)]
    pub fn rest() -> CatPose {
        CatPose::default()
    }

    /// Standing pose matching `CatClips` idle neutral stance (`mq` in `clips.js`).
    pub fn neutral_standing() -> CatPose {
        let mut p = CatPose::default();
        p.pelvis.y = 28.0;
        p.pelvis.z = -16.5;
        p.chest.y = 29.5;
        p.chest.z = 14.0;
        p.head.y = 53.0;
        p.head.z = 23.0;
        p.tail.lift = 50.0 * DEG;
        p.tail.curl_up = 55.0 * DEG;
        p
    }

    /// High-level expression derived from continuous rig face channels.
    pub fn expression(&self) -> CatExpression {
        if self.eyes.dizzy > 0.45 {
            return CatExpression::Dizzy;
        }
        if self.spinner.alpha > 0.25 {
            return CatExpression::Loading;
        }
        if self.mouth.open > 0.15 || self.fx.meow > 0.15 {
            return CatExpression::Meow;
        }
        if self.eyes.happy > 0.45 {
            return CatExpression::Happy;
        }
        if self.eyes.open <= 0.08 {
            return if self.fx.zzz > 0.05 { CatExpression::Asleep } else { CatExpression::Blink };
        }
        if self.eyes.open < 0.72 {
            return CatExpression::Sleepy;
        }
        CatExpression::Neutral
    }

    /// Wraps an angle into `[-π, π]` (`CatPose.wrap`).
    #[inline(always)]
    pub fn wrap(a: f64) -> f64 {
        a.sin().atan2(a.cos())
    }

    /// Exact `CatPose.lerp(a, b, t)` with angular shortest-path wrapping on
    /// `root.yaw`, `root.roll`, `root.pitch`, `head.yaw`, and `tail.phase`.
    pub fn lerp(a: &CatPose, b: &CatPose, t: f64) -> CatPose {
        #[inline(always)]
        fn mix(x: f64, y: f64, t: f64) -> f64 {
            x + (y - x) * t
        }
        #[inline(always)]
        fn mix_a(x: f64, y: f64, t: f64) -> f64 {
            x + CatPose::wrap(y - x) * t
        }

        CatPose {
            root: Root::new(
                mix(a.root.x, b.root.x, t),
                mix(a.root.y, b.root.y, t),
                mix(a.root.z, b.root.z, t),
                mix_a(a.root.yaw, b.root.yaw, t),
                mix_a(a.root.pitch, b.root.pitch, t),
                mix_a(a.root.roll, b.root.roll, t),
                mix(a.root.pivot_y, b.root.pivot_y, t),
                mix(a.root.squash, b.root.squash, t),
            ),
            pelvis: TorsoJoint::new(
                mix(a.pelvis.x, b.pelvis.x, t),
                mix(a.pelvis.y, b.pelvis.y, t),
                mix(a.pelvis.z, b.pelvis.z, t),
                mix(a.pelvis.roll, b.pelvis.roll, t),
            ),
            chest: TorsoJoint::new(
                mix(a.chest.x, b.chest.x, t),
                mix(a.chest.y, b.chest.y, t),
                mix(a.chest.z, b.chest.z, t),
                mix(a.chest.roll, b.chest.roll, t),
            ),
            head: Head::new(
                mix(a.head.x, b.head.x, t),
                mix(a.head.y, b.head.y, t),
                mix(a.head.z, b.head.z, t),
                mix_a(a.head.yaw, b.head.yaw, t),
                mix(a.head.pitch, b.head.pitch, t),
                mix(a.head.roll, b.head.roll, t),
            ),
            ear_l: Ear::new(mix(a.ear_l.pitch, b.ear_l.pitch, t), mix(a.ear_l.splay, b.ear_l.splay, t)),
            ear_r: Ear::new(mix(a.ear_r.pitch, b.ear_r.pitch, t), mix(a.ear_r.splay, b.ear_r.splay, t)),
            leg_fl: LegTarget::new(
                mix(a.leg_fl.x, b.leg_fl.x, t),
                mix(a.leg_fl.y, b.leg_fl.y, t),
                mix(a.leg_fl.z, b.leg_fl.z, t),
                mix(a.leg_fl.curl, b.leg_fl.curl, t),
            ),
            leg_fr: LegTarget::new(
                mix(a.leg_fr.x, b.leg_fr.x, t),
                mix(a.leg_fr.y, b.leg_fr.y, t),
                mix(a.leg_fr.z, b.leg_fr.z, t),
                mix(a.leg_fr.curl, b.leg_fr.curl, t),
            ),
            leg_bl: LegTarget::new(
                mix(a.leg_bl.x, b.leg_bl.x, t),
                mix(a.leg_bl.y, b.leg_bl.y, t),
                mix(a.leg_bl.z, b.leg_bl.z, t),
                mix(a.leg_bl.curl, b.leg_bl.curl, t),
            ),
            leg_br: LegTarget::new(
                mix(a.leg_br.x, b.leg_br.x, t),
                mix(a.leg_br.y, b.leg_br.y, t),
                mix(a.leg_br.z, b.leg_br.z, t),
                mix(a.leg_br.curl, b.leg_br.curl, t),
            ),
            tail: TailParams::new(
                mix(a.tail.lift, b.tail.lift, t),
                mix(a.tail.side, b.tail.side, t),
                mix(a.tail.curl_up, b.tail.curl_up, t),
                mix(a.tail.curl_side, b.tail.curl_side, t),
                mix(a.tail.wave, b.tail.wave, t),
                mix_a(a.tail.phase, b.tail.phase, t),
                mix(a.tail.ground, b.tail.ground, t),
            ),
            eyes: Eyes::new(
                mix(a.eyes.open, b.eyes.open, t),
                mix(a.eyes.look_x, b.eyes.look_x, t),
                mix(a.eyes.look_y, b.eyes.look_y, t),
                mix(a.eyes.happy, b.eyes.happy, t),
                mix(a.eyes.dizzy, b.eyes.dizzy, t),
                mix(a.eyes.phase, b.eyes.phase, t),
            ),
            mouth: Mouth::new(mix(a.mouth.open, b.mouth.open, t)),
            spinner: Spinner::new(
                mix(a.spinner.alpha, b.spinner.alpha, t),
                mix(a.spinner.phase, b.spinner.phase, t),
            ),
            shadow: Shadow::new(
                mix(a.shadow.alpha, b.shadow.alpha, t),
                mix(a.shadow.scale, b.shadow.scale, t),
            ),
            fx: CatFXState {
                zzz: mix(a.fx.zzz, b.fx.zzz, t),
                hearts: mix(a.fx.hearts, b.fx.hearts, t),
                stars: mix(a.fx.stars, b.fx.stars, t),
                impact_l: mix(a.fx.impact_l, b.fx.impact_l, t),
                impact_r: mix(a.fx.impact_r, b.fx.impact_r, t),
                purr: mix(a.fx.purr, b.fx.purr, t),
                meow: mix(a.fx.meow, b.fx.meow, t),
                loud: mix(a.fx.loud, b.fx.loud, t),
                boil: mix(a.fx.boil, b.fx.boil, t),
                phase: mix(a.fx.phase, b.fx.phase, t),
            },
        }
    }

    /// Mirrors a pose left-to-right (`YV` in `clips.js`, used for `pawRight` from `pawLeft`).
    pub fn mirrored_x(&self) -> CatPose {
        let mut out = *self;
        out.ear_l = self.ear_r;
        out.ear_r = self.ear_l;
        out.leg_fl = self.leg_fr;
        out.leg_fr = self.leg_fl;
        out.leg_bl = self.leg_br;
        out.leg_br = self.leg_bl;

        out.root.x = -out.root.x;
        out.root.yaw = -out.root.yaw;
        out.root.roll = -out.root.roll;
        out.pelvis.x = -out.pelvis.x;
        out.pelvis.roll = -out.pelvis.roll;
        out.chest.x = -out.chest.x;
        out.chest.roll = -out.chest.roll;
        out.head.x = -out.head.x;
        out.head.yaw = -out.head.yaw;
        out.head.roll = -out.head.roll;
        out.leg_fl.x = -out.leg_fl.x;
        out.leg_fr.x = -out.leg_fr.x;
        out.leg_bl.x = -out.leg_bl.x;
        out.leg_br.x = -out.leg_br.x;
        out.tail.side = -out.tail.side;
        out.tail.curl_side = -out.tail.curl_side;
        out.eyes.look_x = -out.eyes.look_x;
        let tmp_impact = out.fx.impact_l;
        out.fx.impact_l = out.fx.impact_r;
        out.fx.impact_r = tmp_impact;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_swift() {
        let p = CatPose::default();
        assert_eq!(p.pelvis, TorsoJoint::new(0.0, 25.0, -15.0, 0.0));
        assert_eq!(p.chest, TorsoJoint::new(0.0, 27.0, 13.0, 0.0));
        assert_eq!(p.head.y, 50.0);
        assert_eq!(p.head.z, 22.0);
        assert_eq!(p.leg_fl, LegTarget::new(10.0, 0.0, 17.0, 0.0));
        assert_eq!(p.leg_br, LegTarget::new(-10.0, 0.0, -17.0, 0.0));
        assert!((p.tail.lift - 35.0 * DEG).abs() < 1e-12);
        assert_eq!(p.shadow.alpha, 1.0);
        assert_eq!(p.fx.loud, 1.0);
    }

    #[test]
    fn lerp_endpoints() {
        let a = CatPose::default();
        let b = CatPose::neutral_standing();
        let at_a = CatPose::lerp(&a, &b, 0.0);
        let at_b = CatPose::lerp(&a, &b, 1.0);
        assert_eq!(at_a, a);
        // t=1 must reproduce b exactly for non-angular channels
        assert_eq!(at_b.pelvis, b.pelvis);
        assert_eq!(at_b.head.y, b.head.y);
    }

    #[test]
    fn mirrored_x_swaps_sides() {
        let p = CatPose::default();
        let m = p.mirrored_x();
        assert_eq!(m.leg_fl.x, -p.leg_fr.x);
        assert_eq!(m.ear_l, p.ear_r);
        // mirroring twice restores the original
        assert_eq!(m.mirrored_x(), p);
    }
}
