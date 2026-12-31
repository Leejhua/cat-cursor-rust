//! SDF metaball + marching-squares sticker renderer.
//!
//! Faithful port of `CatCursorCore/Rendering/CatRenderer.swift` (ported from `rig.js`).
//! All drawing code keeps the Swift original's Y-up user-space semantics. The caller must
//! establish that user space on the Y-down device canvas before calling [`draw`]; see the
//! coordinate contract on [`draw`].

use std::cell::RefCell;

use crate::canvas::{CanvasPath, CatCanvas, Color, DrawMode, LineCap, LineJoin};
use crate::geom::{Point, Rect};
use crate::pose::{CatPose, Ear};
use crate::skeleton::{
    CatProjection, CatRigSolver, CatRigSpec, SolvedCatRig, SolvedLeg,
};
use crate::types::{CatCoat, CatFXState, Vec3};

const TAU: f64 = std::f64::consts::PI * 2.0;

#[inline(always)]
fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    if v < lo { lo } else if v > hi { hi } else { v }
}

#[inline(always)]
fn mix(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

#[inline(always)]
fn smooth(e0: f64, e1: f64, x: f64) -> f64 {
    let f = clamp((x - e0) / (e1 - e0), 0.0, 1.0);
    f * f * (3.0 - 2.0 * f)
}

#[inline(always)]
fn rgba(r: f64, g: f64, b: f64, a: f64) -> Color {
    Color::rgba(r as f32, g as f32, b as f32, a as f32)
}

/// Coat palette matching cat-cursor-xi.vercel.app `CatRig.COATS` (plus Snow, Tuxedo,
/// and Gray Tabby).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CatPalette {
    pub fur: Color,
    pub rim: Color,
    pub eye: Color,
    pub lid: Color,
    pub pupil: Option<Color>,
    pub spin_light: (f64, f64, f64),
    pub spin_dark: (f64, f64, f64),
    pub stripe: Option<Color>,
    pub mouth: Color,
    pub sticker: Color,
}

impl CatPalette {
    pub const COL_INK: Color = Color::rgba(5.0 / 255.0, 5.0 / 255.0, 5.0 / 255.0, 1.0);
    pub const COL_STICKER: Color = Color::rgba(246.0 / 255.0, 246.0 / 255.0, 243.0 / 255.0, 1.0);
    pub const COL_AMBER: Color = Color::rgba(234.0 / 255.0, 183.0 / 255.0, 60.0 / 255.0, 1.0);
    pub const COL_GREY: Color = Color::rgba(141.0 / 255.0, 141.0 / 255.0, 141.0 / 255.0, 1.0);

    #[inline(always)]
    fn hex(rgb: u32, alpha: f32) -> Color {
        Color::hex(rgb, alpha)
    }

    pub fn palette(coat: CatCoat) -> CatPalette {
        match coat {
            CatCoat::Black => {
                // Exact `QV.black` from cat-cursor-xi.vercel.app
                CatPalette {
                    fur: Self::hex(0x050505, 1.0),
                    rim: Self::hex(0x414141, 1.0),
                    eye: Self::hex(0xEAB73C, 1.0),
                    lid: Self::hex(0xEAB73C, 1.0),
                    pupil: None,
                    spin_light: (255.0, 255.0, 255.0),
                    spin_dark: (62.0, 62.0, 62.0),
                    stripe: None,
                    mouth: Self::hex(0xA32A38, 1.0),
                    sticker: Self::hex(0xF6F6F3, 1.0),
                }
            }
            CatCoat::Orange => {
                // Exact `QV.orange` from cat-cursor-xi.vercel.app
                CatPalette {
                    fur: Self::hex(0xEE8E35, 1.0),
                    rim: Self::hex(0xB4520F, 1.0),
                    eye: Self::hex(0xFFF3D6, 1.0),
                    lid: Self::hex(0x4A1F06, 1.0),
                    pupil: Some(Self::hex(0x1D0D04, 1.0)),
                    spin_light: (255.0, 255.0, 255.0),
                    spin_dark: (190.0, 92.0, 20.0),
                    stripe: Some(Self::hex(0xC55F14, 1.0)),
                    mouth: Self::hex(0x6B1420, 1.0),
                    sticker: Self::hex(0xF6F6F3, 1.0),
                }
            }
            CatCoat::Tuxedo => CatPalette {
                fur: Self::hex(0x101116, 1.0),
                rim: Self::hex(0x4D505C, 1.0),
                eye: Self::hex(0xEAB73C, 1.0),
                lid: Self::hex(0xEAB73C, 1.0),
                pupil: None,
                spin_light: (255.0, 255.0, 255.0),
                spin_dark: (72.0, 74.0, 84.0),
                stripe: None,
                mouth: Self::hex(0xA32A38, 1.0),
                sticker: Self::hex(0xF6F6F3, 1.0),
            },
            CatCoat::White => CatPalette {
                fur: Self::hex(0xF7F5F0, 1.0),
                rim: Self::hex(0xCBC7BE, 1.0),
                eye: Self::hex(0x285B8E, 1.0),
                lid: Self::hex(0x3D3A35, 1.0),
                pupil: Some(Self::hex(0x162E47, 1.0)),
                spin_light: (70.0, 70.0, 74.0),
                spin_dark: (205.0, 202.0, 196.0),
                stripe: None,
                mouth: Self::hex(0xB84A5A, 1.0),
                sticker: Self::hex(0xDCDAD4, 1.0),
            },
            CatCoat::Gray => CatPalette {
                fur: Self::hex(0x888D96, 1.0),
                rim: Self::hex(0x5E636C, 1.0),
                eye: Self::hex(0xFAF6E6, 1.0),
                lid: Self::hex(0x2A2D33, 1.0),
                pupil: Some(Self::hex(0x1B1E22, 1.0)),
                spin_light: (255.0, 255.0, 255.0),
                spin_dark: (92.0, 96.0, 106.0),
                stripe: Some(Self::hex(0x4E535E, 1.0)),
                mouth: Self::hex(0x8F2D3A, 1.0),
                sticker: Self::hex(0xF6F6F3, 1.0),
            },
        }
    }
}

/// Options for [`draw`], matching `CatRenderer.RenderOptions` and its Swift defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderOptions {
    pub coat: CatCoat,
    pub show_bones: bool,
    pub show_shadow: bool,
    pub show_platform: bool,
    /// 0..7 compass dots for Mechanism view.
    pub platform_active_direction: Option<i32>,
    pub sticker_outline_scale: f64,
}

impl RenderOptions {
    pub fn new(
        coat: CatCoat,
        show_bones: bool,
        show_shadow: bool,
        show_platform: bool,
        platform_active_direction: Option<i32>,
        sticker_outline_scale: f64,
    ) -> RenderOptions {
        RenderOptions {
            coat,
            show_bones,
            show_shadow,
            show_platform,
            platform_active_direction,
            sticker_outline_scale,
        }
    }
}

impl Default for RenderOptions {
    fn default() -> Self {
        RenderOptions {
            coat: CatCoat::Black,
            show_bones: false,
            show_shadow: true,
            show_platform: false,
            platform_active_direction: None,
            sticker_outline_scale: 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FXLayer {
    Back,
    Front,
}

#[derive(Clone, Copy, Debug)]
struct Span {
    part: usize,
    a: usize,
    b: usize,
    rim: usize,
}

type GridBounds = (i32, i32, i32, i32);
type Contour = Vec<f64>;
type ViewBounds = (f64, f64, f64, f64);

#[derive(Clone, Copy)]
enum GridSource {
    Merged,
    Part(usize),
}

// MARK: - Thread-Local Reusable SDF & Ellipsoid Scratch Workspace

/// Reusable scratch space. All grid and support buffers live in struct fields and are
/// retained across frames, like the Swift thread-local `RigWorkspace`.
struct RigWorkspace {
    // Precomputed unit circle directions (48 angles).
    cos_dir: Vec<f64>,
    sin_dir: Vec<f64>,

    // Ellipsoid arrays (`IA` entries).
    count: usize,
    spans: Vec<Span>,
    chest_at: usize,

    part: Vec<u8>,
    wy: Vec<f64>,
    cx: Vec<f64>,
    cy: Vec<f64>,
    cz: Vec<f64>,
    rad2: Vec<f64>,
    approx_r: Vec<f64>,
    cxx: Vec<f64>,
    cxy: Vec<f64>,
    cyy: Vec<f64>,
    cxz: Vec<f64>,
    cyz: Vec<f64>,
    inv00: Vec<f64>,
    inv01: Vec<f64>,
    inv11: Vec<f64>,
    dzx: Vec<f64>,
    dzy: Vec<f64>,
    z_var: Vec<f64>,

    // Shadow ellipse arrays.
    sh_x: Vec<f64>,
    sh_z: Vec<f64>,
    sh_xx: Vec<f64>,
    sh_xz: Vec<f64>,
    sh_zz: Vec<f64>,
    sh_min_r: Vec<f64>,

    // Projected directional support caches (`maxEllipsoids * 48`).
    sup_x: Vec<f64>,
    sup_y: Vec<f64>,
    sup_d: Vec<f64>,
    sup_aux: Vec<f64>,

    // SDF grid buffers.
    grid_w: usize,
    grid_h: usize,
    grid_x0: f64,
    grid_y0: f64,
    grid_step: f64,
    grid_cap: usize,

    part_sdf: Vec<Vec<f32>>,
    merged_sdf: Vec<f32>,
    sharp_sdf: Vec<f32>,
    blur_tmp: Vec<f32>,
    ms_next: Vec<i32>,
}

impl RigWorkspace {
    const MAX_ELLIPSOIDS: usize = 160;
    const NUM_DIRS: usize = 48;
    const PART_BODY: usize = 0;
    const PART_TAIL: usize = 5;
    const PART_SKULL: usize = 6;
    const PART_EAR_L: usize = 7;
    const PART_EAR_R: usize = 8;
    const SDF_PAD: f64 = 7.0;
    const SDF_FAR: f32 = 30.0;
}

impl RigWorkspace {
    fn new() -> RigWorkspace {
        let mut cos_dir = vec![0.0; Self::NUM_DIRS];
        let mut sin_dir = vec![0.0; Self::NUM_DIRS];
        for i in 0..Self::NUM_DIRS {
            let ang = i as f64 / Self::NUM_DIRS as f64 * TAU;
            cos_dir[i] = ang.cos();
            sin_dir[i] = ang.sin();
        }
        let n = Self::MAX_ELLIPSOIDS;
        let support_n = n * Self::NUM_DIRS;
        RigWorkspace {
            cos_dir,
            sin_dir,
            count: 0,
            spans: Vec::with_capacity(24),
            chest_at: 0,
            part: vec![0; n],
            wy: vec![0.0; n],
            cx: vec![0.0; n],
            cy: vec![0.0; n],
            cz: vec![0.0; n],
            rad2: vec![0.0; n],
            approx_r: vec![0.0; n],
            cxx: vec![0.0; n],
            cxy: vec![0.0; n],
            cyy: vec![0.0; n],
            cxz: vec![0.0; n],
            cyz: vec![0.0; n],
            inv00: vec![0.0; n],
            inv01: vec![0.0; n],
            inv11: vec![0.0; n],
            dzx: vec![0.0; n],
            dzy: vec![0.0; n],
            z_var: vec![0.0; n],
            sh_x: vec![0.0; n],
            sh_z: vec![0.0; n],
            sh_xx: vec![0.0; n],
            sh_xz: vec![0.0; n],
            sh_zz: vec![0.0; n],
            sh_min_r: vec![0.0; n],
            sup_x: vec![0.0; support_n],
            sup_y: vec![0.0; support_n],
            sup_d: vec![0.0; support_n],
            sup_aux: vec![0.0; support_n],
            grid_w: 0,
            grid_h: 0,
            grid_x0: 0.0,
            grid_y0: 0.0,
            grid_step: 1.0,
            grid_cap: 0,
            part_sdf: Vec::new(),
            merged_sdf: Vec::new(),
            sharp_sdf: Vec::new(),
            blur_tmp: Vec::new(),
            ms_next: Vec::new(),
        }
    }

    fn ensure_grid(&mut self, scale: f64) {
        let mut min_x: f64 = 1e9;
        let mut min_y: f64 = 1e9;
        let mut max_x: f64 = -1e9;
        let mut max_y: f64 = -1e9;
        for i in 0..self.count {
            let rx = self.cxx[i].sqrt();
            let ry = self.cyy[i].sqrt();
            min_x = min_x.min(self.cx[i] - rx);
            max_x = max_x.max(self.cx[i] + rx);
            min_y = min_y.min(self.cy[i] - ry);
            max_y = max_y.max(self.cy[i] + ry);
        }
        let step = if scale > 3.0 {
            0.55
        } else {
            clamp(3.2 / scale, 1.0, 1.25)
        };
        self.grid_step = step;
        self.grid_x0 = ((min_x - Self::SDF_PAD) / step).floor() * step;
        self.grid_y0 = ((min_y - Self::SDF_PAD) / step).floor() * step;
        self.grid_w = ((max_x + Self::SDF_PAD - self.grid_x0) / step).ceil() as usize + 1;
        self.grid_h = ((max_y + Self::SDF_PAD - self.grid_y0) / step).ceil() as usize + 1;
        let total = self.grid_w * self.grid_h;
        if total > self.grid_cap {
            self.grid_cap = (total as f64 * 1.3).ceil() as usize;
            self.part_sdf = (0..9)
                .map(|_| vec![Self::SDF_FAR; self.grid_cap])
                .collect();
            self.merged_sdf = vec![Self::SDF_FAR; self.grid_cap];
            self.sharp_sdf = vec![Self::SDF_FAR; self.grid_cap];
            self.blur_tmp = vec![Self::SDF_FAR; self.grid_cap];
            self.ms_next = vec![-1; self.grid_cap * 2];
        }
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn push_ellipsoid(
        &mut self,
        part_id: usize,
        r: Vec3,
        in_xx: f64,
        in_xy: f64,
        in_xz: f64,
        in_yy: f64,
        in_yz: f64,
        in_zz: f64,
        floor_y: Option<f64>,
    ) -> usize {
        let idx = self.count;
        self.count += 1;
        let mut y = in_xx;
        let mut f = in_xy;
        let mut k = in_xz;
        let mut a = in_yy;
        let mut i = in_yz;
        let mut h = in_zz;
        if let Some(floor_y) = floor_y {
            let m = a.sqrt();
            let p = r.y - floor_y;
            if p < m {
                let j = (p / m).max(0.3);
                let u = j.powf(-0.22);
                f *= j * u;
                i *= j * u;
                a *= j * j;
                y *= u * u;
                k *= u * u;
                h *= u * u;
            }
        }
        let sin_e = CatRigSpec::sin_elev();
        let cos_e = CatRigSpec::cos_elev();

        self.part[idx] = part_id as u8;
        self.wy[idx] = r.y;
        self.cx[idx] = r.x;
        self.cy[idx] = r.z * sin_e - r.y * cos_e;
        self.cz[idx] = r.z * cos_e + r.y * sin_e;

        let s00 = y;
        let s01 = k * sin_e - f * cos_e;
        let s11 = h * sin_e * sin_e - 2.0 * i * sin_e * cos_e + a * cos_e * cos_e;
        let s02 = k * cos_e + f * sin_e;
        let s12 = h * sin_e * cos_e + i * (sin_e * sin_e - cos_e * cos_e) - a * sin_e * cos_e;
        let s22 = h * cos_e * cos_e + 2.0 * i * sin_e * cos_e + a * sin_e * sin_e;

        self.cxx[idx] = s00;
        self.cxy[idx] = s01;
        self.cyy[idx] = s11;
        self.cxz[idx] = s02;
        self.cyz[idx] = s12;

        let det = (s00 * s11 - s01 * s01).max(1e-6);
        let i00 = s11 / det;
        let i01 = -s01 / det;
        let i11 = s00 / det;
        self.inv00[idx] = i00;
        self.inv01[idx] = i01;
        self.inv11[idx] = i11;

        let mx = i00 * s02 + i01 * s12;
        let my = i01 * s02 + i11 * s12;
        self.dzx[idx] = mx;
        self.dzy[idx] = my;
        self.z_var[idx] = (s22 - (mx * s02 + my * s12)).max(0.0);
        self.rad2[idx] = s00 + s11;
        self.approx_r[idx] = ((s00 + s11) * 0.5).sqrt();

        // Ground shadow covariance (`L = 0.34, j = 0.13, EA = 34`).
        let b = (-r.y.max(0.0) / 34.0).exp();
        let lx = 0.34 * b;
        let lz = 0.13 * b;
        let q = 34.0 * (1.0 - b);
        self.sh_x[idx] = r.x + 0.34 * q;
        self.sh_z[idx] = r.z + 0.13 * q;
        let wxx = y + 2.0 * lx * f + lx * lx * a;
        let wxz = k + lx * i + lz * f + lx * lz * a;
        let wzz = h + 2.0 * lz * i + lz * lz * a;
        self.sh_xx[idx] = wxx;
        self.sh_xz[idx] = wxz;
        self.sh_zz[idx] = wzz;
        let mid_eig = (wxx + wzz) * 0.5;
        let spread_eig = ((wxx - wzz) * 0.5).hypot(wxz);
        self.sh_min_r[idx] = if part_id >= Self::PART_EAR_L {
            (mid_eig + spread_eig).max(0.0).sqrt()
        } else {
            (mid_eig - spread_eig).max(0.0).sqrt()
        };
        idx
    }
}

impl RigWorkspace {
    #[inline(always)]
    fn add_sphere(
        &mut self,
        part_id: usize,
        pos: Vec3,
        r: f64,
        floor_y: Option<f64>,
        m: [f64; 6],
    ) {
        let r2 = r * r;
        self.push_ellipsoid(
            part_id,
            pos,
            m[0] * r2,
            m[1] * r2,
            m[2] * r2,
            m[3] * r2,
            m[4] * r2,
            m[5] * r2,
            floor_y,
        );
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn add_oriented(
        &mut self,
        part_id: usize,
        pos: Vec3,
        ax: Vec3,
        ay: Vec3,
        az: Vec3,
        rx: f64,
        ry: f64,
        rz: f64,
    ) {
        let x2 = rx * rx;
        let y2 = ry * ry;
        let z2 = rz * rz;
        self.push_ellipsoid(
            part_id,
            pos,
            ax.x * ax.x * x2 + ay.x * ay.x * y2 + az.x * az.x * z2,
            ax.x * ax.y * x2 + ay.x * ay.y * y2 + az.x * az.y * z2,
            ax.x * ax.z * x2 + ay.x * ay.z * y2 + az.x * az.z * z2,
            ax.y * ax.y * x2 + ay.y * ay.y * y2 + az.y * az.y * z2,
            ax.y * ax.z * x2 + ay.y * ay.z * y2 + az.y * az.z * z2,
            ax.z * ax.z * x2 + ay.z * ay.z * y2 + az.z * az.z * z2,
            None,
        );
    }

    fn build_ellipsoids(&mut self, rig: &SolvedCatRig, pose: &CatPose, hi: bool) {
        self.count = 0;
        self.spans.clear();

        let frame = rig.frame;
        let up = rig.up;
        let root_y = pose.root.y;
        let s0 = frame.vec(Vec3::new(1.0, 0.0, 0.0));
        let s1 = frame.vec(Vec3::new(0.0, 1.0, 0.0));
        let s2 = frame.vec(Vec3::new(0.0, 0.0, 1.0));
        let m00 = s0.x * s0.x + s1.x * s1.x + s2.x * s2.x;
        let m01 = s0.x * s0.y + s1.x * s1.y + s2.x * s2.y;
        let m02 = s0.x * s0.z + s1.x * s1.z + s2.x * s2.z;
        let m11 = s0.y * s0.y + s1.y * s1.y + s2.y * s2.y;
        let m12 = s0.y * s0.z + s1.y * s1.z + s2.y * s2.z;
        let m22 = s0.z * s0.z + s1.z * s1.z + s2.z * s2.z;
        let m = [m00, m01, m02, m11, m12, m22];

        // 1. Torso & Neck (`FA`).
        let mut start_idx = self.count;
        let sl_scale = clamp((28.0 / rig.spine_len.max(8.0)).powf(0.25), 0.93, 1.13);
        let r_pelvis = mix(CatRigSpec::BODY_PELVIS.0, CatRigSpec::BODY_PELVIS.1, up) * sl_scale;
        let r_mid = mix(CatRigSpec::BODY_MID.0, CatRigSpec::BODY_MID.1, up) * sl_scale;
        let r_chest = mix(CatRigSpec::BODY_CHEST.0, CatRigSpec::BODY_CHEST.1, up) * sl_scale;
        let r_neck = mix(CatRigSpec::BODY_NECK.0, CatRigSpec::BODY_NECK.1, up);
        let u_steps = if hi { 10 } else { 5 };
        let d_steps = if hi { 8 } else { 3 };

        for i in 0..=u_steps {
            let u = i as f64 / u_steps as f64;
            let r = (1.0 - u) * (1.0 - u) * r_pelvis
                + 2.0 * u * (1.0 - u) * r_mid
                + u * u * r_chest;
            self.add_sphere(
                Self::PART_BODY,
                Vec3::bezier(rig.pelvis, rig.mid, rig.chest, u),
                r,
                Some(root_y),
                m,
            );
        }
        for i in 1..=d_steps {
            let u = i as f64 / d_steps as f64;
            self.add_sphere(
                Self::PART_BODY,
                Vec3::bezier(rig.chest, rig.neck_ctl, rig.head, u),
                mix(r_chest, r_neck, u.sqrt()),
                Some(root_y),
                m,
            );
        }
        self.spans.push(Span {
            part: Self::PART_BODY,
            a: start_idx,
            b: self.count - 1,
            rim: 0,
        });
        self.chest_at = start_idx + u_steps;

        // 2. 4 Articulated Legs & Feet (`1..4`).
        let legs: [SolvedLeg; 4] = [rig.leg_fl, rig.leg_fr, rig.leg_bl, rig.leg_br];
        let leg_steps = if hi { 8 } else { 4 };
        for (idx, leg) in legs.into_iter().enumerate() {
            let part_id = 1 + idx;
            let root_anchor = leg.hip.lerped(
                if leg.is_front { rig.chest } else { rig.pelvis },
                0.22,
            );
            start_idx = self.count;
            let ctrl = Vec3::new(
                leg.knee.x * 1.7 - (leg.hip.x + leg.paw.x) * 0.35,
                leg.knee.y * 1.7 - (leg.hip.y + leg.paw.y) * 0.35,
                leg.knee.z * 1.7 - (leg.hip.z + leg.paw.z) * 0.35,
            );
            let r0 = if leg.is_front {
                CatRigSpec::BODY_FRONT.0
            } else {
                mix(CatRigSpec::BODY_BACK0.0, CatRigSpec::BODY_BACK0.1, up)
            };
            let r1 = if leg.is_front {
                CatRigSpec::BODY_FRONT.1
            } else {
                mix(CatRigSpec::BODY_BACK1.0, CatRigSpec::BODY_BACK1.1, up)
            };
            let r2 = CatRigSpec::BODY_PAW;
            for k in 0..=leg_steps {
                let u = k as f64 / leg_steps as f64;
                let rad = (1.0 - u) * (1.0 - u) * r0
                    + 2.0 * u * (1.0 - u) * r1
                    + u * u * r2;
                self.add_sphere(
                    part_id,
                    Vec3::bezier(root_anchor, ctrl, leg.paw, u),
                    rad,
                    Some(root_y),
                    m,
                );
            }
            let dir_w = frame.vec(leg.dir);
            let f0_sq = CatRigSpec::BODY_FOOT.0 * CatRigSpec::BODY_FOOT.0;
            let f1_diff = CatRigSpec::BODY_FOOT.1 * CatRigSpec::BODY_FOOT.1 - f0_sq;
            let side_local = Vec3::new(0.0, 1.0, 0.0)
                .cross(leg.dir)
                .normalized(Vec3::new(1.0, 0.0, 0.0));
            let side_w = frame.vec(side_local);
            let f2_diff = CatRigSpec::BODY_FOOT.2 * CatRigSpec::BODY_FOOT.2 - f0_sq;
            self.push_ellipsoid(
                part_id,
                leg.foot,
                m00 * f0_sq + dir_w.x * dir_w.x * f1_diff + side_w.x * side_w.x * f2_diff,
                m01 * f0_sq + dir_w.x * dir_w.y * f1_diff + side_w.x * side_w.y * f2_diff,
                m02 * f0_sq + dir_w.x * dir_w.z * f1_diff + side_w.x * side_w.z * f2_diff,
                m11 * f0_sq + dir_w.y * dir_w.y * f1_diff + side_w.y * side_w.y * f2_diff,
                m12 * f0_sq + dir_w.y * dir_w.z * f1_diff + side_w.y * side_w.z * f2_diff,
                m22 * f0_sq + dir_w.z * dir_w.z * f1_diff + side_w.z * side_w.z * f2_diff,
                Some(root_y),
            );
            self.spans.push(Span {
                part: part_id,
                a: start_idx,
                b: self.count - 1,
                rim: 1,
            });
        }

        // 3. 12-segment Tail (`Qq = 5`).
        start_idx = self.count;
        let tail_n = CatRigSpec::TAIL_N as usize;
        for i in 0..=tail_n {
            self.add_sphere(
                Self::PART_TAIL,
                rig.tail[i],
                SolvedCatRig::tail_radius(i as f64),
                None,
                m,
            );
            if hi && i < tail_n {
                let p_prev = rig.tail[i.saturating_sub(1)];
                let p_cur = rig.tail[i];
                let p_next = rig.tail[i + 1];
                let p_next2 = rig.tail[(i + 2).min(tail_n)];
                let mid_pt = Vec3::new(
                    (9.0 * (p_cur.x + p_next.x) - p_prev.x - p_next2.x) / 16.0,
                    (9.0 * (p_cur.y + p_next.y) - p_prev.y - p_next2.y) / 16.0,
                    (9.0 * (p_cur.z + p_next.z) - p_prev.z - p_next2.z) / 16.0,
                );
                self.add_sphere(
                    Self::PART_TAIL,
                    mid_pt,
                    SolvedCatRig::tail_radius(i as f64 + 0.5),
                    None,
                    m,
                );
            }
        }
        self.spans.push(Span {
            part: Self::PART_TAIL,
            a: start_idx,
            b: self.count - 1,
            rim: 1,
        });

        // 4. Skull (`lA = 6`).
        let hx = rig.head_axis_x;
        let hy = rig.head_axis_y;
        let hz = rig.head_axis_z;
        let sk = CatRigSpec::SKULL;
        start_idx = self.count;
        self.add_oriented(Self::PART_SKULL, rig.head, hx, hy, hz, sk.0, sk.1, sk.2);
        self.spans.push(Span {
            part: Self::PART_SKULL,
            a: start_idx,
            b: self.count - 1,
            rim: 2,
        });

        // 5. Ears (`EARL = 7`, `EARR = 8`) + skull base weld.
        let ear_specs: [(usize, f64, Ear); 2] = [
            (Self::PART_EAR_L, 1.0, pose.ear_l),
            (Self::PART_EAR_R, -1.0, pose.ear_r),
        ];
        let ear_steps = if hi { 12 } else { 6 };
        for (part_id, side, ear_param) in ear_specs {
            start_idx = self.count;
            for d in 0..ear_steps {
                let u = d as f64 / (ear_steps - 1) as f64;
                let wa = CatRigSpec::EAR_H * (0.4 * u + 0.6 * u * u);
                let sl = CatRigSolver::ear_slice(side, ear_param, wa);
                let ca = sl.a.cos();
                let sa = sl.a.sin();
                let cb = sl.b.cos();
                let sb = sl.b.sin();
                let ear_axis = |ex: f64, ey: f64, ez: f64| -> Vec3 {
                    let pv = ey * ca - ez * sa;
                    let ev = ey * sa + ez * ca;
                    let nq = ex * cb - pv * sb;
                    let xa = ex * sb + pv * cb;
                    Vec3::new(
                        hx.x * nq + hy.x * xa + hz.x * ev,
                        hx.y * nq + hy.y * xa + hz.y * ev,
                        hx.z * nq + hy.z * xa + hz.z * ev,
                    )
                };
                self.add_oriented(
                    part_id,
                    rig.head_point(sl.x, sl.y, sl.z),
                    ear_axis(1.0, 0.0, 0.0),
                    ear_axis(0.0, 1.0, 0.0),
                    ear_axis(0.0, 0.0, 1.0),
                    sl.hw,
                    1.0 + 0.03 * wa,
                    sl.th,
                );
            }
            self.spans.push(Span {
                part: part_id,
                a: start_idx,
                b: self.count - 1,
                rim: 3,
            });
            // Weld ear root smoothly into skull.
            let weld_start = self.count - 1;
            self.add_oriented(
                Self::PART_SKULL,
                rig.head,
                hx,
                hy,
                hz,
                sk.0 * 0.995,
                sk.1 * 0.995,
                sk.2 * 0.995,
            );
            self.spans.push(Span {
                part: part_id,
                a: weld_start,
                b: self.count - 1,
                rim: 0,
            });
        }
    }
}

impl RigWorkspace {
    /// Precomputes directional ellipse support projections (`bq` in `rig.js`).
    fn project_supports(&mut self, dir_step: usize) {
        let n = Self::NUM_DIRS;
        for r in 0..self.count {
            let s00 = self.cxx[r];
            let s01 = self.cxy[r];
            let s11 = self.cyy[r];
            let ax = self.cx[r];
            let ay = self.cy[r];
            let base = r * n;
            let mut g = 0;
            while g < n {
                let dx = self.cos_dir[g];
                let dy = self.sin_dir[g];
                let gx = s00 * dx + s01 * dy;
                let gy = s01 * dx + s11 * dy;
                let w = (gx * dx + gy * dy).max(1e-12).sqrt();
                self.sup_x[base + g] = ax + gx / w;
                self.sup_y[base + g] = ay + gy / w;
                self.sup_d[base + g] = ax * dx + ay * dy + w;
                g += dir_step;
            }
        }
    }

    /// Front-most ellipsoid ray-hit depth at 2D rig coordinate `(px, py)`, excluding
    /// bitmask `skip_mask` (`hq` in `rig.js`).
    #[inline(always)]
    fn depth_at(&self, px: f64, py: f64, skip_mask: usize) -> f64 {
        let mut best = -1e9;
        for k in 0..self.count {
            if (skip_mask >> self.part[k] as usize) & 1 != 0 {
                continue;
            }
            let dx = px - self.cx[k];
            let dy = py - self.cy[k];
            if dx * dx + dy * dy > self.rad2[k] {
                continue;
            }
            let h = 1.0
                - (dx * dx * self.inv00[k]
                    + 2.0 * dx * dy * self.inv01[k]
                    + dy * dy * self.inv11[k]);
            if h <= 0.0 {
                continue;
            }
            let d = self.cz[k]
                + self.dzx[k] * dx
                + self.dzy[k] * dy
                + (h * self.z_var[k]).sqrt();
            if d > best {
                best = d;
            }
        }
        best
    }

    /// Stamps the 2D signed distance of the capsule/hull between ellipsoids `r` and `y`
    /// onto one part grid (`zA` in `rig.js`). `grid_part` selects the Swift `inout` grid.
    fn stamp_segment_sdf(
        &mut self,
        grid_part: usize,
        r: usize,
        y: usize,
        dir_step: usize,
        smooth_k: f64,
        shrink: f64,
    ) {
        let n = Self::NUM_DIRS;
        let i_base = r * n;
        let h_base = y * n;
        let oct = n / 8;

        let mut d_idx = 0;
        while d_idx < n {
            self.sup_aux[d_idx] = self.sup_d[i_base + d_idx]
                .max(self.sup_d[h_base + d_idx])
                - shrink;
            d_idx += dir_step;
        }

        let s_col = ((-self.sup_aux[n / 2] - Self::SDF_PAD - self.grid_x0) / self.grid_step)
            .floor() as i32;
        let s_col = s_col.max(0);
        let e_col = ((self.sup_aux[0] + Self::SDF_PAD - self.grid_x0) / self.grid_step)
            .ceil() as i32;
        let e_col = e_col.min(self.grid_w as i32 - 1);
        let s_row = ((-self.sup_aux[n * 3 / 4] - Self::SDF_PAD - self.grid_y0) / self.grid_step)
            .floor() as i32;
        let s_row = s_row.max(0);
        let e_row = ((self.sup_aux[n / 4] + Self::SDF_PAD - self.grid_y0) / self.grid_step)
            .ceil() as i32;
        let e_row = e_row.min(self.grid_h as i32 - 1);
        if s_col > e_col || s_row > e_row {
            return;
        }

        let d0 = self.sup_aux[0];
        let d1 = self.sup_aux[oct];
        let d2 = self.sup_aux[2 * oct];
        let d3 = self.sup_aux[3 * oct];
        let d4 = self.sup_aux[4 * oct];
        let d5 = self.sup_aux[5 * oct];
        let d6 = self.sup_aux[6 * oct];
        let d7 = self.sup_aux[7 * oct];
        let mid_x = (self.cx[r] + self.cx[y]) * 0.5;
        let mid_y = (self.cy[r] + self.cy[y]) * 0.5;
        let bound_r = (self.cxx[r].max(self.cyy[r]) + self.cxy[r].abs())
            .sqrt()
            .max((self.cxx[y].max(self.cyy[y]) + self.cxy[y].abs()).sqrt())
            + (self.cx[r] - self.cx[y]).hypot(self.cy[r] - self.cy[y]) * 0.5
            - shrink;
        let inv_sqrt2 = 0.7071067811865476;
        let pad = Self::SDF_PAD;
        let gw = self.grid_w;
        let x0 = self.grid_x0;
        let y0 = self.grid_y0;
        let step = self.grid_step;

        for row in s_row..=e_row {
            let py = y0 + row as f64 * step;
            let dy2 = (py - mid_y) * (py - mid_y);
            let row_off = row as usize * gw;
            for col in s_col..=e_col {
                let off = row_off + col as usize;
                let cur = self.part_sdf[grid_part][off] as f64;
                if cur < -7.0 {
                    continue;
                }
                let px = x0 + col as f64 * step;
                let limit = bound_r
                    + if cur + smooth_k < pad { cur + smooth_k } else { pad };
                if limit < 0.0 || (px - mid_x) * (px - mid_x) + dy2 > limit * limit {
                    continue;
                }

                let diag1 = (px + py) * inv_sqrt2;
                let diag2 = (py - px) * inv_sqrt2;
                let mut best = px - d0;
                let mut best_idx = 0usize;
                let mut cand = diag1 - d1;
                if cand > best {
                    best = cand;
                    best_idx = oct;
                }
                cand = py - d2;
                if cand > best {
                    best = cand;
                    best_idx = 2 * oct;
                }
                cand = diag2 - d3;
                if cand > best {
                    best = cand;
                    best_idx = 3 * oct;
                }
                cand = -px - d4;
                if cand > best {
                    best = cand;
                    best_idx = 4 * oct;
                }
                cand = -diag1 - d5;
                if cand > best {
                    best = cand;
                    best_idx = 5 * oct;
                }
                cand = -py - d6;
                if cand > best {
                    best = cand;
                    best_idx = 6 * oct;
                }
                cand = -diag2 - d7;
                if cand > best {
                    best = cand;
                    best_idx = 7 * oct;
                }

                if best > cur + smooth_k || best > pad {
                    continue;
                }

                let mut nxt = best_idx + dir_step;
                if nxt == n {
                    nxt = 0;
                }
                let mut right_val = px * self.cos_dir[nxt] + py * self.sin_dir[nxt]
                    - self.sup_aux[nxt];
                let mut prv = if best_idx != 0 { best_idx - dir_step } else { n - dir_step };
                let mut left_val = px * self.cos_dir[prv] + py * self.sin_dir[prv]
                    - self.sup_aux[prv];

                if right_val > best {
                    loop {
                        left_val = best;
                        best = right_val;
                        best_idx = if best_idx + dir_step == n { 0 } else { best_idx + dir_step };
                        nxt = if best_idx + dir_step == n { 0 } else { best_idx + dir_step };
                        right_val = px * self.cos_dir[nxt] + py * self.sin_dir[nxt]
                            - self.sup_aux[nxt];
                        if right_val <= best {
                            break;
                        }
                    }
                } else {
                    while left_val > best {
                        right_val = best;
                        best = left_val;
                        best_idx = if best_idx != 0 { best_idx - dir_step } else { n - dir_step };
                        prv = if best_idx != 0 { best_idx - dir_step } else { n - dir_step };
                        left_val = px * self.cos_dir[prv] + py * self.sin_dir[prv]
                            - self.sup_aux[prv];
                    }
                }

                let curv = 2.0 * best - left_val - right_val;
                if curv > 1e-6 {
                    best += (right_val - left_val) * (right_val - left_val) / (8.0 * curv);
                }

                if smooth_k > 0.0 {
                    let h = (smooth_k - (best - cur).abs()).max(0.0) / smooth_k;
                    self.part_sdf[grid_part][off] =
                        (best.min(cur) - h * h * smooth_k * 0.25) as f32;
                } else if best < cur {
                    self.part_sdf[grid_part][off] = best as f32;
                }
            }
        }
    }

    fn part_bounds(&self, part_id: usize) -> GridBounds {
        let mut min_x: f64 = 1e9;
        let mut min_y: f64 = 1e9;
        let mut max_x: f64 = -1e9;
        let mut max_y: f64 = -1e9;
        for a in 0..self.count {
            let p = self.part[a] as usize;
            if p == part_id || (part_id >= Self::PART_EAR_L && p == Self::PART_SKULL) {
                let rad = self.approx_r[a] * 1.5 + 4.0;
                min_x = min_x.min(self.cx[a] - rad);
                max_x = max_x.max(self.cx[a] + rad);
                min_y = min_y.min(self.cy[a] - rad);
                max_y = max_y.max(self.cy[a] + rad);
            }
        }
        (
            (((min_x - self.grid_x0) / self.grid_step).floor() as i32).max(0),
            (((min_y - self.grid_y0) / self.grid_step).floor() as i32).max(0),
            (((max_x - self.grid_x0) / self.grid_step).ceil() as i32).min(self.grid_w as i32 - 1),
            (((max_y - self.grid_y0) / self.grid_step).ceil() as i32).min(self.grid_h as i32 - 1),
        )
    }

    /// Separable `[1, 2, 1] / 4` box blur (`_q` in `rig.js`). The grid and temporary
    /// buffer are separate field borrows, replacing Swift's two `inout` closures.
    fn blur_grid_into(
        grid: &mut [f32],
        tmp: &mut [f32],
        grid_w: usize,
        grid_h: usize,
        passes: usize,
        bounds: Option<GridBounds>,
    ) {
        if passes == 0 {
            return;
        }
        let (x_min, y_min, x_max, y_max) = match bounds {
            Some(bounds) => bounds,
            None => (0, 0, grid_w as i32 - 1, grid_h as i32 - 1),
        };
        if x_min >= x_max || y_min >= y_max {
            return;
        }
        let gw = grid_w;
        for _ in 0..passes {
            for row in y_min..=y_max {
                let g = row as usize * gw + x_min as usize;
                let end = row as usize * gw + x_max as usize;
                tmp[g] = grid[g];
                tmp[end] = grid[end];
                if g + 1 < end {
                    for s in g + 1..end {
                        tmp[s] = (grid[s - 1] + 2.0 * grid[s] + grid[s + 1]) * 0.25;
                    }
                }
            }
            if y_min + 1 < y_max {
                for row in y_min + 1..y_max {
                    let g = row as usize * gw + x_min as usize;
                    let end = row as usize * gw + x_max as usize;
                    for s in g..=end {
                        grid[s] = (tmp[s - gw] + 2.0 * tmp[s] + tmp[s + gw]) * 0.25;
                    }
                }
            }
        }
    }
}

impl RigWorkspace {
    /// Builds and smoothly blends the 9-part SDF fields into `merged_sdf` (`bA` in `rig.js`).
    fn evaluate_sdf(&mut self, scale: f64, dir_step: usize, rig: &SolvedCatRig, pose: &CatPose) {
        self.ensure_grid(scale);
        let total = self.grid_w * self.grid_h;
        let mut touched = [false; 9];

        for span_idx in 0..self.spans.len() {
            let sp = self.spans[span_idx];
            if !touched[sp.part] {
                touched[sp.part] = true;
                for i in 0..total {
                    self.part_sdf[sp.part][i] = Self::SDF_FAR;
                }
            }
            let last_start = sp.b.max(sp.a + 1);
            let is_leg = sp.rim == 1 && sp.part != Self::PART_TAIL;
            for j in sp.a..last_start {
                self.stamp_segment_sdf(
                    sp.part,
                    j,
                    (j + 1).min(sp.b),
                    dir_step,
                    if is_leg && j == last_start - 1 { 2.5 } else { 0.0 },
                    0.0,
                );
            }
        }

        // Crouch / loaf belly fill (`g` in `bA`).
        let root_y = pose.root.y;
        let up = rig.up;
        let crouch = (1.0 - smooth(17.0, 24.0, rig.pelvis.y - root_y))
            * (1.0 - smooth(0.2, 0.6, pose.root.roll.abs()));
        if crouch > 0.02 {
            let mut feet: Vec<(usize, f64)> = Vec::new();
            for sp in self.spans.iter() {
                if sp.rim == 1 && sp.part != Self::PART_TAIL {
                    feet.push((sp.b, (self.wy[sp.b] - root_y - 5.0).max(0.0)));
                }
            }
            if feet.len() >= 4 {
                for q in 0..4 {
                    for m in q + 1..4 {
                        self.stamp_segment_sdf(
                            Self::PART_BODY,
                            feet[q].0,
                            feet[m].0,
                            dir_step,
                            0.0,
                            14.0 * (1.0 - crouch) + 1.2 * feet[q].1.max(feet[m].1),
                        );
                    }
                    if q < 2 && up > 0.05 {
                        self.stamp_segment_sdf(
                            Self::PART_BODY,
                            self.chest_at,
                            feet[q].0,
                            dir_step,
                            0.0,
                            14.0 * (1.0 - crouch * up) + 1.2 * feet[q].1,
                        );
                    }
                }
            }
        }

        let step = self.grid_step;
        let blur_count = |r: f64| -> usize { (2.0 * r * r / (step * step)).round() as usize };
        for leg_part in 1..=4 {
            if touched[leg_part] {
                let bounds = self.part_bounds(leg_part);
                Self::blur_grid_into(
                    &mut self.part_sdf[leg_part],
                    &mut self.blur_tmp,
                    self.grid_w,
                    self.grid_h,
                    blur_count(1.1),
                    Some(bounds),
                );
            }
        }

        let leg_melt = (0.5 + 4.5 * (1.0 - crouch)) as f32;
        let ear_melt = CatRigSpec::EAR_MELT as f32;

        #[inline(always)]
        fn smin(a: f32, b: f32, k: f32) -> f32 {
            let h = k - (a - b).abs();
            (if a < b { a } else { b }) - if h > 0.0 { h * h / k * 0.25 } else { 0.0 }
        }

        for t in 0..total {
            let body_v = self.part_sdf[Self::PART_BODY][t];
            let skull_v = self.part_sdf[Self::PART_SKULL][t];
            let mut m = smin(body_v, skull_v, 4.0);
            for p in 1..=4 {
                let lv = smin(body_v, self.part_sdf[p][t], leg_melt);
                if lv < m {
                    m = lv;
                }
            }
            let ear_v = self.part_sdf[Self::PART_EAR_L][t].min(self.part_sdf[Self::PART_EAR_R][t]);
            let head_ear = smin(skull_v, ear_v, ear_melt);
            let v = m.min(head_ear);
            self.merged_sdf[t] = v;
            self.sharp_sdf[t] = v;
        }

        Self::blur_grid_into(
            &mut self.merged_sdf,
            &mut self.blur_tmp,
            self.grid_w,
            self.grid_h,
            blur_count(1.7),
            None,
        );

        // Restore crisp pointed ear tips & smooth-min merge tail.
        let tip_l = CatRigSolver::project_rig_y_down(rig.ear_l.tip);
        let tip_r = CatRigSolver::project_rig_y_down(rig.ear_r.tip);
        let gw = self.grid_w;
        let gh = self.grid_h;
        let x0 = self.grid_x0;
        let y0 = self.grid_y0;
        let step = self.grid_step;
        let mut q_idx = 0;
        for row in 0..gh {
            let py = y0 + row as f64 * step;
            for col in 0..gw {
                let px = x0 + col as f64 * step;
                let d_l = (px - tip_l.0) * (px - tip_l.0) + (py - tip_l.1) * (py - tip_l.1);
                let d_r = (px - tip_r.0) * (px - tip_r.0) + (py - tip_r.1) * (py - tip_r.1);
                let d_min = d_l.min(d_r);
                if d_min < 144.0 {
                    let blend = smooth(4.0, 12.0, d_min.sqrt()) as f32;
                    self.merged_sdf[q_idx] = self.sharp_sdf[q_idx]
                        + (self.merged_sdf[q_idx] - self.sharp_sdf[q_idx]) * blend;
                }
                self.merged_sdf[q_idx] = smin(
                    self.merged_sdf[q_idx],
                    self.part_sdf[Self::PART_TAIL][q_idx],
                    5.0,
                );
                q_idx += 1;
            }
        }
        Self::blur_grid_into(
            &mut self.merged_sdf,
            &mut self.blur_tmp,
            self.grid_w,
            self.grid_h,
            1,
            None,
        );
    }

    /// Marching Squares iso-contour extractor + Laplacian smoothing (`Pq` in `rig.js`).
    fn marching_squares(
        &mut self,
        source: GridSource,
        iso: f32,
        smooth_passes: usize,
        bounds: Option<GridBounds>,
    ) -> Vec<Contour> {
        match source {
            GridSource::Merged => Self::marching_squares_impl(
                &self.merged_sdf,
                &mut self.ms_next,
                self.grid_w,
                self.grid_h,
                self.grid_x0,
                self.grid_y0,
                self.grid_step,
                iso,
                smooth_passes,
                bounds,
            ),
            GridSource::Part(part) => Self::marching_squares_impl(
                &self.part_sdf[part],
                &mut self.ms_next,
                self.grid_w,
                self.grid_h,
                self.grid_x0,
                self.grid_y0,
                self.grid_step,
                iso,
                smooth_passes,
                bounds,
            ),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn marching_squares_impl(
        grid: &[f32],
        next: &mut [i32],
        gw: usize,
        gh: usize,
        x0: f64,
        y0: f64,
        step: f64,
        iso: f32,
        smooth_passes: usize,
        bounds: Option<GridBounds>,
    ) -> Vec<Contour> {
        let total = gw * gh;
        let (x_min, y_min, x_max, y_max) = match bounds {
            Some(b) => b,
            None => (0, 0, gw as i32 - 1, gh as i32 - 1),
        };
        if x_min >= x_max || y_min >= y_max {
            return Vec::new();
        }

        for i in 0..total * 2 {
            next[i] = -1;
        }
        for row in y_min..y_max {
            let mut g = row as usize * gw + x_min as usize;
            let end = row as usize * gw + x_max as usize;
            while g < end {
                let w = (if grid[g] < iso { 1 } else { 0 })
                    | (if grid[g + 1] < iso { 2 } else { 0 })
                    | (if grid[g + gw + 1] < iso { 4 } else { 0 })
                    | (if grid[g + gw] < iso { 8 } else { 0 });
                if w != 0 && w != 15 {
                    let top = (g * 2) as i32;
                    let right = ((g + 1) * 2 + 1) as i32;
                    let bot = ((g + gw) * 2) as i32;
                    let left = (g * 2 + 1) as i32;
                    match w {
                        1 => next[left as usize] = top,
                        2 => next[top as usize] = right,
                        3 => next[left as usize] = right,
                        4 => next[right as usize] = bot,
                        6 => next[top as usize] = bot,
                        7 => next[left as usize] = bot,
                        8 => next[bot as usize] = left,
                        9 => next[bot as usize] = top,
                        11 => next[bot as usize] = right,
                        12 => next[right as usize] = left,
                        13 => next[right as usize] = top,
                        14 => next[top as usize] = left,
                        5 => {
                            next[left as usize] = top;
                            next[right as usize] = bot;
                        }
                        10 => {
                            next[top as usize] = right;
                            next[bot as usize] = left;
                        }
                        _ => {}
                    }
                }
                g += 1;
            }
        }

        let mut loops: Vec<Contour> = Vec::new();
        let start_edge = y_min as usize * gw * 2;
        let end_edge = total.min((y_max + 1) as usize * gw) * 2;

        for s in start_edge..end_edge {
            if next[s] < 0 {
                continue;
            }
            let mut pts: Vec<f64> = Vec::new();
            let mut cur = s as i32;
            while cur >= 0 && next[cur as usize] >= 0 {
                let cell = (cur >> 1) as usize;
                let is_vert = (cur & 1) != 0;
                let v_a = grid[cell];
                let v_b = grid[if is_vert { cell + gw } else { cell + 1 }];
                let denom = v_b - v_a;
                let frac = if denom.abs() > 1e-12 {
                    clamp(((iso - v_a) / denom) as f64, 0.0, 1.0)
                } else {
                    0.5
                };
                let col = cell % gw;
                let row = (cell - col) / gw;
                pts.push(x0 + (col as f64 + if is_vert { 0.0 } else { frac }) * step);
                pts.push(y0 + (row as f64 + if is_vert { frac } else { 0.0 }) * step);
                let nxt = next[cur as usize];
                next[cur as usize] = -1;
                cur = nxt;
            }
            if pts.len() >= 12 {
                if smooth_passes > 0 {
                    for _ in 0..smooth_passes {
                        let m = pts.len();
                        let mut smoothed = vec![0.0; m];
                        for i in 0..m {
                            smoothed[i] = (pts[(i + m - 2) % m] + 2.0 * pts[i] + pts[(i + 2) % m])
                                * 0.25;
                        }
                        pts = smoothed;
                    }
                }
                loops.push(pts);
            }
        }
        loops
    }
}

/// Quadratic Bezier loop path builder (`Xq`).
fn make_smooth_contour_path(loops: &[Contour]) -> CanvasPath {
    let mut path = CanvasPath::new();
    for contour in loops {
        let n = contour.len();
        if n < 4 {
            continue;
        }
        path.move_to(
            (contour[n - 2] + contour[0]) * 0.5,
            (contour[n - 1] + contour[1]) * 0.5,
        );
        let mut k = 0;
        while k < n {
            let next = (k + 2) % n;
            // Swift addQuadCurve(to:control:) maps to quad_to(control, to:).
            path.quad_to(
                contour[k],
                contour[k + 1],
                (contour[k] + contour[next]) * 0.5,
                (contour[k + 1] + contour[next + 1]) * 0.5,
            );
            k += 2;
        }
        path.close();
    }
    path
}

thread_local! {
    static CURRENT_RIG_WORKSPACE: RefCell<RigWorkspace> = RefCell::new(RigWorkspace::new());
}

/// Renders the cat pose into a **caller-established CoreGraphics-style Y-up user space**,
/// using the exact SDF metaball silhouette, rim highlights, tabby stripes, facial decals,
/// and comic FX from the Swift renderer.
///
/// `rect` is expressed in that current Y-up user space, exactly like the Swift `CGRect`
/// parameter. This function deliberately does **not** flip the canvas itself and does not
/// alter any arc `clockwise` flags. Before calling, the application layer must do:
///
/// ```text
/// canvas.save();
/// canvas.translate(0.0, canvas_height);
/// canvas.scale(1.0, -1.0);
/// draw(canvas, Rect::new(0.0, 0.0, width, height), ...);
/// canvas.restore();
/// ```
///
/// The function still saves/restores its own graphics state and applies the same internal
/// `translate(anchor)` + `scale(rigScale, -rigScale)` rig-space transform as Swift.
pub fn draw(
    canvas: &mut CatCanvas,
    rect: Rect,
    pose: &CatPose,
    yaw: f64,
    pixels_per_unit: f64,
    options: &RenderOptions,
) {
    canvas.save();
    // A failed try_borrow only indicates re-entrant rendering on this thread; avoid a
    // RefCell panic in the frame path. try_with similarly handles thread-local teardown.
    let _ = CURRENT_RIG_WORKSPACE.try_with(|cell| {
        if let Ok(mut workspace) = cell.try_borrow_mut() {
            draw_with_workspace(canvas, rect, pose, yaw, pixels_per_unit, options, &mut workspace);
        }
    });
    canvas.restore();
}

/// Namespace-compatible associated entry point for callers ported from `CatRenderer.draw`.
pub enum CatRenderer {}

impl CatRenderer {
    pub fn draw(
        canvas: &mut CatCanvas,
        rect: Rect,
        pose: &CatPose,
        yaw: f64,
        pixels_per_unit: f64,
        options: &RenderOptions,
    ) {
        draw(canvas, rect, pose, yaw, pixels_per_unit, options);
    }
}

fn draw_with_workspace(
    canvas: &mut CatCanvas,
    rect: Rect,
    raw_pose: &CatPose,
    yaw: f64,
    pixels_per_unit: f64,
    options: &RenderOptions,
    workspace: &mut RigWorkspace,
) {
    let mut pose = *raw_pose;
    pose.root.yaw += yaw;

    let palette = CatPalette::palette(options.coat);
    let rig_scale = CatProjection::rig_scale(pixels_per_unit);
    let anchor_x = rect.mid_x();
    let anchor_y = rect.mid_y() - pixels_per_unit * CatProjection::RENDER_ANCHOR_Y_FACTOR;

    // Effective pixel density scale (`A` in `uV`), measured BEFORE applying `rigScale`.
    let backing_scale = canvas.transform_scale().max(1.0);
    let eff_scale = rig_scale * backing_scale;
    let hi = eff_scale > 3.0;
    let dir_step = if hi { 1 } else { 2 };

    // Flip into Canvas 2D Y-down rig space centered at (anchorX, anchorY). This is the
    // Swift renderer's internal rig transform, not the caller's outer Y-up device flip.
    canvas.translate(anchor_x, anchor_y);
    canvas.scale(rig_scale, -rig_scale);

    // View bounds in rig coordinates (used to keep MEOW! bubble inside rect).
    let view_rect_rig: ViewBounds = (
        (rect.min_x() - anchor_x) / rig_scale,
        (anchor_y - rect.max_y()) / rig_scale,
        (rect.max_x() - anchor_x) / rig_scale,
        (anchor_y - rect.min_y()) / rig_scale,
    );

    // 0. Optional turntable platform (matching Mechanism view in `ui.js`).
    if options.show_platform {
        draw_platform(canvas, options.platform_active_direction);
    }

    // Solve 3D skeleton IK & build initial low-res ellipsoids for ground shadow.
    let rig = CatRigSolver::solve(&pose);
    workspace.build_ellipsoids(&rig, &pose, false);

    // 1. Multi-layer projected 3D ellipsoid ground shadow (`Aq`).
    if options.show_shadow {
        draw_shadow(canvas, workspace, &pose, hi);
    }

    // 2. Back-layer FX (back orbiting stars, purr arcs, rear paw impact).
    draw_fx(canvas, &rig, &pose, FXLayer::Back, Some(view_rect_rig));

    // 3. Hi-res ellipsoids (if high scale) + support projection + 9-part SDF metaball blend.
    if hi {
        workspace.build_ellipsoids(&rig, &pose, true);
    }
    workspace.project_supports(dir_step);
    workspace.evaluate_sdf(eff_scale, dir_step, &rig, &pose);

    // 4. Die-cut white sticker outline (`iso = outline * stickerOutlineScale`, 6 smoothing passes).
    if options.sticker_outline_scale > 0.01 {
        let outline_iso = (CatRigSpec::OUTLINE * options.sticker_outline_scale) as f32;
        let outline_loops = workspace.marching_squares(GridSource::Merged, outline_iso, 6, None);
        let outline_path = make_smooth_contour_path(&outline_loops);
        canvas.set_fill_color(palette.sticker);
        canvas.add_path(outline_path);
        canvas.fill_path();
    }

    // 5. Fur silhouette (`iso = 0`, 1 smoothing pass).
    let fur_loops = workspace.marching_squares(GridSource::Merged, 0.0, 1, None);
    canvas.set_fill_color(palette.fur);
    canvas.add_path(make_smooth_contour_path(&fur_loops));
    canvas.fill_path();

    // 6. Optional coat markings clipped inside fur silhouette (3D surface-wrapped stripes
    // / tuxedo chest). CanvasPath is consumed by add_path, so rebuild the identical CGPath
    // value for clipping rather than cloning or changing canvas.rs.
    if let Some(stripe_color) = palette.stripe {
        canvas.save();
        canvas.add_path(make_smooth_contour_path(&fur_loops));
        canvas.clip();
        draw_stripes(canvas, workspace, &rig, &pose, stripe_color, hi);
        canvas.restore();
    } else if options.coat == CatCoat::Tuxedo {
        canvas.save();
        canvas.add_path(make_smooth_contour_path(&fur_loops));
        canvas.clip();
        draw_tuxedo_markings(canvas, &rig);
        canvas.restore();
    }

    // 7. 3D geodesic skull decals (eyes, mouth/tongue/fangs, forehead loading spinner).
    draw_face(canvas, workspace, &rig, &pose, &palette, eff_scale, hi);

    // 8. 3D depth-aware crease/rim highlights (`zq`).
    draw_depth_rim(canvas, workspace, &rig, palette.rim, eff_scale);

    // 9. Front-layer comic FX (front stars, Zzz, hearts, MEOW! bubble, front paw impact).
    draw_fx(canvas, &rig, &pose, FXLayer::Front, Some(view_rect_rig));

    // 10. Optional colorful 3D bone rig overlay (`xV`).
    if options.show_bones {
        draw_bones(canvas, &rig, rig_scale);
    }
}

// MARK: - Mechanism Turntable Platform (`ui.js`)

fn draw_platform(canvas: &mut CatCanvas, active_dir: Option<i32>) {
    let r = 66.0;
    let ry = r * CatRigSpec::sin_elev();
    canvas.save();
    canvas.set_fill_color(rgba(0.878, 0.878, 0.867, 1.0)); // #e0e0dd
    canvas.fill_ellipse(Rect::new(-r, -ry, r * 2.0, ry * 2.0));

    // Compass order matching MechanismInspectorWindow's 3x3 pad:
    // 0: NW (-3π/4), 1: N (π), 2: NE (3π/4), 3: W (-π/2), 4: E (π/2),
    // 5: SW (-π/4), 6: S (0), 7: SE (π/4).
    let compass_yaws = [
        -3.0 * std::f64::consts::PI / 4.0,
        std::f64::consts::PI,
        3.0 * std::f64::consts::PI / 4.0,
        -std::f64::consts::PI / 2.0,
        std::f64::consts::PI / 2.0,
        -std::f64::consts::PI / 4.0,
        0.0,
        std::f64::consts::PI / 4.0,
    ];
    let ring_r = r * 0.9;
    for (idx, a) in compass_yaws.into_iter().enumerate() {
        let is_active = active_dir == Some(idx as i32);
        let px = a.sin() * ring_r;
        let py = a.cos() * ring_r * CatRigSpec::sin_elev();
        let dr = if is_active { 5.2 } else { 2.6 };
        let dry = dr * CatRigSpec::sin_elev();
        canvas.set_fill_color(if is_active {
            rgba(0.914, 0.710, 0.227, 1.0)
        } else {
            rgba(0.741, 0.741, 0.729, 1.0)
        });
        canvas.fill_ellipse(Rect::new(px - dr, py - dry, dr * 2.0, dry * 2.0));
    }
    canvas.restore();
}

// MARK: - Multi-Layer Projected 3D Ground Shadow (`Aq`)

fn draw_shadow(canvas: &mut CatCanvas, workspace: &mut RigWorkspace, pose: &CatPose, hi: bool) {
    let total_alpha = clamp(pose.shadow.alpha, 0.0, 1.0) * 0.16;
    if !(total_alpha > 0.002) {
        return;
    }
    let sh_scale = pose.shadow.scale;
    let layers = if hi { 11 } else { 8 };
    let rx0 = pose.root.x;
    let rz0 = pose.root.z;
    let g_step = 4;
    let n = RigWorkspace::NUM_DIRS;

    canvas.save();
    canvas.scale(1.0, CatRigSpec::sin_elev());

    for e in 0..workspace.count {
        let base = e * n;
        let gx = rx0 + (workspace.sh_x[e] - rx0) * sh_scale;
        let gz = rz0 + (workspace.sh_z[e] - rz0) * sh_scale;
        let w00 = workspace.sh_xx[e] * sh_scale * sh_scale;
        let w01 = workspace.sh_xz[e] * sh_scale * sh_scale;
        let w11 = workspace.sh_zz[e] * sh_scale * sh_scale;
        let mut k = 0;
        while k < n {
            let dx = workspace.cos_dir[k];
            let dy = workspace.sin_dir[k];
            let tx = w00 * dx + w01 * dy;
            let ty = w01 * dx + w11 * dy;
            let m = (tx * dx + ty * dy).max(1e-12).sqrt();
            workspace.sup_x[base + k] = gx + tx / m;
            workspace.sup_y[base + k] = gz + ty / m;
            workspace.sup_d[base + k] = gx * dx + gz * dy + m;
            workspace.sup_aux[base + k] = m * 0.95;
            k += g_step;
        }
    }

    let per_layer_alpha = 1.0 - (1.0 - total_alpha).powf(1.0 / layers as f64);
    canvas.set_fill_color(rgba(0.0, 0.0, 0.0, per_layer_alpha));

    for layer in 0..layers {
        let spread = mix(-4.5, 4.5, layer as f64 / (layers - 1) as f64);
        canvas.begin_path();
        for sp in workspace.spans.iter().copied() {
            let stride = if sp.part >= RigWorkspace::PART_EAR_L && sp.b > sp.a {
                sp.b - sp.a
            } else if sp.a == sp.b {
                1
            } else if sp.part == RigWorkspace::PART_TAIL {
                2
            } else {
                1
            };
            let end_t = sp.b.max(sp.a + 1);
            let mut t = sp.a;
            while t < end_t {
                let t2 = (t + stride).min(sp.b);
                let x_base = t * n;
                let b_base = t2 * n;
                let e1 = spread * (0.55 + workspace.wy[t].max(0.0) / 38.0);
                let e2 = spread * (0.55 + workspace.wy[t2].max(0.0) / 38.0);
                if !(e1 < -workspace.sh_min_r[t] && e2 < -workspace.sh_min_r[t2]) {
                    let mut q = 0;
                    while q < n {
                        let dx = workspace.cos_dir[q];
                        let dy = workspace.sin_dir[q];
                        let d1 = e1.max(-workspace.sup_aux[x_base + q]);
                        let d2 = e2.max(-workspace.sup_aux[b_base + q]);
                        let use_first = workspace.sup_d[x_base + q] + d1
                            >= workspace.sup_d[b_base + q] + d2;
                        let idx = (if use_first { x_base } else { b_base }) + q;
                        let off = if use_first { d1 } else { d2 };
                        let pt = Point::new(
                            workspace.sup_x[idx] + dx * off,
                            workspace.sup_y[idx] + dy * off,
                        );
                        if q == 0 {
                            canvas.move_to(pt.x, pt.y);
                        } else {
                            canvas.line_to(pt.x, pt.y);
                        }
                        q += g_step;
                    }
                    canvas.close_path();
                }
                t += stride;
            }
        }
        canvas.fill_path();
    }
    canvas.restore();
}

// MARK: - 3D Depth-Aware Crease / Rim Highlights (`zq`)

fn morph_weights(weight: &mut Vec<f64>, rad: i32, use_max: bool) {
    let m = weight.len();
    let mut next_w = vec![0.0; m];
    for p in 0..m {
        let mut v = weight[p];
        for u in -rad..=rad {
            let idx = ((p as i32 + u + m as i32) % m as i32) as usize;
            let cand = weight[idx];
            v = if use_max { v.max(cand) } else { v.min(cand) };
        }
        next_w[p] = v;
    }
    *weight = next_w;
}

fn draw_depth_rim(
    canvas: &mut CatCanvas,
    workspace: &mut RigWorkspace,
    rig: &SolvedCatRig,
    rim_color: Color,
    eff_scale: f64,
) {
    let rim_width = (1.0 / eff_scale).max(0.85);
    canvas.set_fill_color(rim_color);
    canvas.begin_path();

    let gw = workspace.grid_w;
    let gh = workspace.grid_h;
    let x0 = workspace.grid_x0;
    let y0 = workspace.grid_y0;
    let step = workspace.grid_step;

    for span_idx in 0..workspace.spans.len() {
        let sp = workspace.spans[span_idx];
        if sp.rim == 0 {
            continue;
        }
        let rim_kind = sp.rim;
        let self_bit = 1usize << sp.part;
        let mask = if rim_kind == 1 {
            self_bit
        } else if rim_kind == 2 {
            self_bit | (1usize << RigWorkspace::PART_EAR_L) | (1usize << RigWorkspace::PART_EAR_R)
        } else {
            self_bit | (1usize << RigWorkspace::PART_SKULL)
        };
        let d_min = if rim_kind == 3 {
            5.0
        } else if rim_kind == 2 {
            0.8
        } else {
            0.6
        };
        let d_max = if rim_kind == 3 {
            14.0
        } else if rim_kind == 2 {
            5.0
        } else {
            3.6
        };
        let ear_tip = if rim_kind == 3 {
            Some(CatRigSolver::project_rig_y_down(if sp.part == RigWorkspace::PART_EAR_L {
                rig.ear_l.tip
            } else {
                rig.ear_r.tip
            }))
        } else {
            None
        };

        let bounds = workspace.part_bounds(sp.part);
        let loops = workspace.marching_squares(
            GridSource::Part(sp.part),
            0.0,
            3,
            Some(bounds),
        );
        for contour in loops {
            let m = contour.len() / 2;
            if m < 6 {
                continue;
            }
            let mut weight = vec![0.0; m];
            let mut nx = vec![0.0; m];
            let mut ny = vec![0.0; m];
            let mut any_positive = false;

            for q in 0..m {
                let prev = (q + m - 2) % m;
                let next = (q + 2) % m;
                let tx = contour[next * 2] - contour[prev * 2];
                let ty = contour[next * 2 + 1] - contour[prev * 2 + 1];
                let len = tx.hypot(ty).max(1e-6);
                let onx = ty / len;
                let ony = -tx / len;
                nx[q] = onx;
                ny[q] = ony;

                let ux = contour[q * 2];
                let uy = contour[q * 2 + 1];
                let mut depth_sum = 0.0;
                let mut w_sum = 0.0;
                for idx in sp.a..=sp.b {
                    let dx = ux - workspace.cx[idx];
                    let dy = uy - workspace.cy[idx];
                    let dist = (dx * dx + dy * dy).sqrt() - workspace.approx_r[idx];
                    if dist > 12.0 {
                        continue;
                    }
                    let wt = if dist > 0.0 { (-dist / 1.5).exp() } else { 1.0 };
                    depth_sum += wt
                        * (workspace.cz[idx] + workspace.dzx[idx] * dx + workspace.dzy[idx] * dy);
                    w_sum += wt;
                }
                if w_sum < 1e-9 {
                    continue;
                }
                let my_depth = depth_sum / w_sum;
                let bg_depth = workspace.depth_at(ux + onx * 0.6, uy + ony * 0.6, mask);
                let gc = (((ux - x0) / step).round() as i32)
                    .max(0)
                    .min(gw as i32 - 1) as usize;
                let gr = (((uy - y0) / step).round() as i32)
                    .max(0)
                    .min(gh as i32 - 1) as usize;
                let inside = -(workspace.merged_sdf[gr * gw + gc] as f64);
                if bg_depth > -1e8 && bg_depth < my_depth + 0.4 {
                    let mut val = smooth(d_min, d_max, my_depth - bg_depth)
                        * smooth(0.8, 2.6, inside);
                    if let Some(tip) = ear_tip {
                        val *= 1.0 - smooth(7.0, 15.0, (ux - tip.0).hypot(uy - tip.1));
                    }
                    weight[q] = val;
                    if val > 0.0 {
                        any_positive = true;
                    }
                }
            }
            if !any_positive {
                continue;
            }

            // Morphological close + open + 2 box smooths.
            let rad = ((2.6 / step).round() as i32).max(1);
            morph_weights(&mut weight, rad, true);
            morph_weights(&mut weight, rad, false);
            morph_weights(&mut weight, rad, false);
            morph_weights(&mut weight, rad, true);
            let denom = (2 * rad + 1) as f64;
            for _ in 0..2 {
                let mut next_w = vec![0.0; m];
                for p in 0..m {
                    let mut sum = 0.0;
                    for u in -rad..=rad {
                        let idx = ((p as i32 + u + m as i32) % m as i32) as usize;
                        sum += weight[idx];
                    }
                    next_w[p] = sum / denom;
                }
                weight = next_w;
            }

            let mut start = 0;
            while start < m && weight[start] > 0.04 {
                start += 1;
            }
            if start == m {
                start = 0;
            }

            let mut q = 0;
            while q < m {
                if weight[(start + q) % m] <= 0.04 {
                    q += 1;
                    continue;
                }
                let mut end = q;
                let mut arc_len = 0.0;
                let mut peak: f64 = 0.0;
                while end < m && weight[(start + end) % m] > 0.04 {
                    let d0 = (start + end) % m;
                    let d1 = (d0 + 1) % m;
                    arc_len += (contour[d1 * 2] - contour[d0 * 2])
                        .hypot(contour[d1 * 2 + 1] - contour[d0 * 2 + 1]);
                    peak = peak.max(weight[d0]);
                    end += 1;
                }
                if arc_len > 9.0 && peak > 0.45 {
                    for u in q..end {
                        let d = (start + u) % m;
                        let pt = Point::new(contour[d * 2], contour[d * 2 + 1]);
                        if u == q {
                            canvas.move_to(pt.x, pt.y);
                        } else {
                            canvas.line_to(pt.x, pt.y);
                        }
                    }
                    for u in (q..end).rev() {
                        let d = (start + u) % m;
                        let thick = weight[d] * rim_width;
                        canvas.line_to(
                            contour[d * 2] - nx[d] * thick,
                            contour[d * 2 + 1] - ny[d] * thick,
                        );
                    }
                    canvas.close_path();
                }
                q = end;
            }
        }
    }
    canvas.fill_path();
}

// MARK: - 3D Surface-Wrapped Tabby Stripes (`sV` + `Tq`)

#[derive(Clone, Copy)]
struct SurfaceSample {
    p: Vec3,
    n: Vec3,
    t: Vec3,
}

#[derive(Clone, Copy)]
struct EvalPt {
    k: f64,
    s: SurfaceSample,
    q: (f64, f64, f64),
    hidden: i32, // 0 visible, 1 backfacing, 2 occluded
}

struct SurfaceBandPainter<'a, 'b, 'c> {
    canvas: &'a mut CatCanvas,
    workspace: &'b RigWorkspace,
    sample_at: &'c dyn Fn(f64) -> SurfaceSample,
    half_width: f64,
    depth_bias: f64,
    taper: bool,
    run: Vec<EvalPt>,
    start_cut: bool,
}

impl<'a, 'b, 'c> SurfaceBandPainter<'a, 'b, 'c> {
    fn eval(&self, k: f64) -> EvalPt {
        let s = (self.sample_at)(k);
        let q = CatRigSolver::project_rig_y_down(s.p);
        let sin_e = CatRigSpec::sin_elev();
        let cos_e = CatRigSpec::cos_elev();
        let hidden = if s.n.y * sin_e + s.n.z * cos_e < -0.12 {
            1
        } else if self.workspace.depth_at(q.0, q.1, 0) > q.2 + self.depth_bias {
            2
        } else {
            0
        };
        EvalPt { k, s, q, hidden }
    }

    fn bisect(&self, vis: EvalPt, hid: EvalPt) -> (EvalPt, bool) {
        let mut a = vis;
        let mut b = hid;
        for _ in 0..4 {
            let mid = self.eval((a.k + b.k) * 0.5);
            if mid.hidden != 0 {
                b = mid;
            } else {
                a = mid;
            }
        }
        (a, b.hidden == 2)
    }

    fn flush(&mut self, end_cut: bool) {
        let w_count = self.run.len();
        if w_count < 2 {
            self.run.clear();
            return;
        }
        let mut dists = vec![0.0; w_count];
        for i in 1..w_count {
            dists[i] = dists[i - 1]
                + (self.run[i].q.0 - self.run[i - 1].q.0)
                    .hypot(self.run[i].q.1 - self.run[i - 1].q.1);
        }
        let total_len = dists[w_count - 1];
        let vis_scale = smooth(self.half_width * 1.4, self.half_width * 4.0, total_len);
        let end_fade = self.half_width * 4.0;
        if vis_scale > 0.05 {
            let mut side_a: Vec<Point> = Vec::with_capacity(w_count);
            let mut side_b: Vec<Point> = Vec::with_capacity(w_count);
            for i in 0..w_count {
                let pt = self.run[i];
                let mut hw = self.half_width
                    * vis_scale
                    * if self.taper {
                        (1.0 - pt.k * pt.k).max(0.0).powf(0.6)
                    } else {
                        1.0
                    };
                if self.taper && self.start_cut {
                    hw *= (dists[i] / end_fade).min(1.0).sqrt();
                }
                if self.taper && end_cut {
                    hw *= ((total_len - dists[i]) / end_fade).min(1.0).sqrt();
                }
                let pa = CatRigSolver::project_rig_y_down(pt.s.p + pt.s.t * hw);
                let pb = CatRigSolver::project_rig_y_down(pt.s.p - pt.s.t * hw);
                side_a.push(Point::new(pa.0, pa.1));
                side_b.push(Point::new(pb.0, pb.1));
            }
            self.canvas.move_to(side_a[0].x, side_a[0].y);
            trace_surface_side(self.canvas, &side_a);
            side_b.reverse();
            self.canvas.line_to(side_b[0].x, side_b[0].y);
            trace_surface_side(self.canvas, &side_b);
            self.canvas.close_path();
        }
        self.run.clear();
    }
}

fn trace_surface_side(canvas: &mut CatCanvas, pts: &[Point]) {
    for p in 1..pts.len() {
        // Swift addQuadCurve(to: midpoint, control: pts[p - 1]).
        canvas.quad_to(
            pts[p - 1].x,
            pts[p - 1].y,
            (pts[p - 1].x + pts[p].x) * 0.5,
            (pts[p - 1].y + pts[p].y) * 0.5,
        );
    }
    let last = pts[pts.len() - 1];
    canvas.line_to(last.x, last.y);
}

#[allow(clippy::too_many_arguments)]
fn draw_surface_band(
    canvas: &mut CatCanvas,
    workspace: &RigWorkspace,
    sample_at: &dyn Fn(f64) -> SurfaceSample,
    half_width: f64,
    steps: usize,
    depth_bias: f64,
    taper: bool,
) {
    let mut painter = SurfaceBandPainter {
        canvas,
        workspace,
        sample_at,
        half_width,
        depth_bias,
        taper,
        run: Vec::new(),
        start_cut: false,
    };
    let mut prev: Option<EvalPt> = None;
    for m in 0..=steps {
        let cur = painter.eval(m as f64 / steps as f64 * 2.0 - 1.0);
        if cur.hidden != 0 {
            if let Some(p) = prev {
                if p.hidden == 0 {
                    let edge = painter.bisect(p, cur);
                    if edge.0.k != p.k {
                        painter.run.push(edge.0);
                    }
                    painter.flush(edge.1);
                }
            }
        } else {
            if let Some(p) = prev {
                if p.hidden != 0 {
                    let edge = painter.bisect(cur, p);
                    painter.start_cut = edge.1;
                    if edge.0.k != cur.k {
                        painter.run.push(edge.0);
                    }
                } else {
                    // Visible after visible: no new cut.
                }
            } else {
                painter.start_cut = false;
            }
            painter.run.push(cur);
        }
        prev = Some(cur);
    }
    painter.flush(false);
}

fn ring_sampler(
    center: Vec3,
    tangent: Vec3,
    up_hint: Vec3,
    radius: f64,
    arc_span: f64,
) -> impl Fn(f64) -> SurfaceSample {
    let v = (up_hint - tangent * up_hint.dot(tangent)).normalized(Vec3::new(0.0, 1.0, 0.0));
    let o = tangent.cross(v);
    move |k| {
        let ang = k * arc_span;
        let n = v * ang.cos() + o * ang.sin();
        SurfaceSample {
            p: center + n * radius,
            n,
            t: tangent,
        }
    }
}

fn bez_tangent(a: Vec3, b: Vec3, c: Vec3, u: f64) -> Vec3 {
    (Vec3::bezier(a, b, c, (u + 0.05).min(1.0))
        - Vec3::bezier(a, b, c, (u - 0.05).max(0.0)))
    .normalized_or_z()
}

#[derive(Clone, Copy)]
struct SkullFrame<'a> {
    rig: &'a SolvedCatRig,
    sk: (f64, f64, f64),
    hx_n: Vec3,
    hy_n: Vec3,
    hz_n: Vec3,
}

impl<'a> SkullFrame<'a> {
    fn new(rig: &'a SolvedCatRig) -> SkullFrame<'a> {
        SkullFrame {
            rig,
            sk: CatRigSpec::SKULL,
            hx_n: rig.head_axis_x.normalized_or_z(),
            hy_n: rig.head_axis_y.normalized_or_z(),
            hz_n: rig.head_axis_z.normalized_or_z(),
        }
    }

    fn point(&self, az: f64, el: f64) -> (Vec3, Vec3) {
        let sk = self.sk;
        let sx = sk.0 * az.sin();
        let sy = sk.1 * az.cos() * el.sin();
        let sz = sk.2 * az.cos() * el.cos();
        let nx = sx / (sk.0 * sk.0);
        let ny = sy / (sk.1 * sk.1);
        let nz = sz / (sk.2 * sk.2);
        let n = (self.hx_n * nx + self.hy_n * ny + self.hz_n * nz).normalized_or_z();
        (self.rig.head_point(sx, sy, sz), n)
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_head_band(
    canvas: &mut CatCanvas,
    workspace: &RigWorkspace,
    frame: &SkullFrame,
    a0: f64,
    e0: f64,
    a1: f64,
    e1: f64,
    hw: f64,
    steps: usize,
) {
    let sampler = |k: f64| {
        let u = (k + 1.0) * 0.5;
        let p0 = frame.point(mix(a0, a1, u), mix(e0, e1, u));
        let p1 = frame.point(mix(a0, a1, u + 0.03), mix(e0, e1, u + 0.03));
        let t = (p1.0 - p0.0).cross(p0.1).normalized_or_z();
        SurfaceSample { p: p0.0, n: p0.1, t }
    };
    draw_surface_band(canvas, workspace, &sampler, hw, steps, 1.2, true);
}

fn draw_stripes(
    canvas: &mut CatCanvas,
    workspace: &RigWorkspace,
    rig: &SolvedCatRig,
    pose: &CatPose,
    stripe_color: Color,
    hi: bool,
) {
    let frame = rig.frame;
    let steps = if hi { 28 } else { 16 };
    canvas.set_fill_color(stripe_color);
    canvas.begin_path();

    // Torso stripes.
    let up = rig.up;
    let sl_scale = clamp((28.0 / rig.spine_len.max(8.0)).powf(0.25), 0.93, 1.13);
    let r_pelvis = mix(14.8, 19.0, up) * sl_scale;
    let r_mid = mix(14.4, 19.0, up) * sl_scale;
    let r_chest = mix(14.6, 16.4, up) * sl_scale;
    let torso_bands = [
        (-0.02, 1.5, 1.9),
        (0.24, 1.95, 2.1),
        (0.49, 1.5, 2.1),
        (0.74, 1.95, 2.1),
        (0.98, 1.45, 1.9),
    ];
    for (u, arc, hw) in torso_bands {
        let center = Vec3::bezier(rig.pelvis, rig.mid, rig.chest, u);
        let rad = (1.0 - u) * (1.0 - u) * r_pelvis
            + 2.0 * u * (1.0 - u) * r_mid
            + u * u * r_chest;
        let sampler = ring_sampler(
            center,
            bez_tangent(rig.pelvis, rig.mid, rig.chest, clamp(u, 0.0, 1.0)),
            rig.back,
            rad,
            arc,
        );
        draw_surface_band(canvas, workspace, &sampler, hw, steps, 4.0, true);
    }

    // Leg stripes.
    for leg in [rig.leg_fl, rig.leg_fr, rig.leg_bl, rig.leg_br] {
        let root_anchor = leg.hip.lerped(
            if leg.is_front { rig.chest } else { rig.pelvis },
            0.22,
        );
        let out_hint = frame.dir(Vec3::new(leg.side, 0.0, 0.35));
        let ctrl = Vec3::new(
            leg.knee.x * 1.7 - (leg.hip.x + leg.paw.x) * 0.35,
            leg.knee.y * 1.7 - (leg.hip.y + leg.paw.y) * 0.35,
            leg.knee.z * 1.7 - (leg.hip.z + leg.paw.z) * 0.35,
        );
        let r0 = if leg.is_front { 7.4 } else { mix(8.6, 12.0, up) };
        let r1 = if leg.is_front { 6.4 } else { mix(7.2, 9.5, up) };
        for u in [0.56, 0.86] {
            let rad = (1.0 - u) * (1.0 - u) * r0
                + 2.0 * u * (1.0 - u) * r1
                + u * u * 5.1;
            let sampler = ring_sampler(
                Vec3::bezier(root_anchor, ctrl, leg.paw, u),
                bez_tangent(root_anchor, ctrl, leg.paw, u),
                out_hint,
                rad,
                1.35,
            );
            draw_surface_band(canvas, workspace, &sampler, 1.35, 10, 2.5, true);
        }
    }

    // Tail stripes & tip.
    let tail_n = CatRigSpec::TAIL_N as usize;
    let view_up = Vec3::new(0.0, CatRigSpec::sin_elev(), CatRigSpec::cos_elev());
    for u in [2.5_f64, 4.7, 6.9, 9.1] {
        let idx = u.floor() as usize;
        let pos = rig.tail[idx].lerped(rig.tail[idx + 1], u - idx as f64);
        let tan = (rig.tail[idx + 1] - rig.tail[idx]).normalized(Vec3::new(0.0, 1.0, 0.0));
        let sampler = ring_sampler(
            pos,
            tan,
            view_up,
            SolvedCatRig::tail_radius(u),
            1.75,
        );
        draw_surface_band(canvas, workspace, &sampler, 1.25, 10, 2.0, false);
    }
    canvas.fill_path();

    let tip_proj = CatRigSolver::project_rig_y_down(rig.tail[tail_n]);
    if workspace.depth_at(tip_proj.0, tip_proj.1, 1usize << RigWorkspace::PART_TAIL)
        < tip_proj.2 + 1.0
    {
        canvas.begin_path();
        for u in [10.9_f64, 11.4, 12.0] {
            let idx = (tail_n - 1).min(u.floor() as usize);
            let pt = CatRigSolver::project_rig_y_down(
                rig.tail[idx].lerped(rig.tail[idx + 1], u - idx as f64),
            );
            let r = SolvedCatRig::tail_radius(u) + 0.9;
            canvas.move_to(pt.0 + r, pt.1);
            canvas.add_arc(pt.0, pt.1, r, 0.0, TAU, false);
        }
        canvas.fill_path();
    }

    // Head cheek, crown & forehead M stripes.
    let skull_frame = SkullFrame::new(rig);
    canvas.begin_path();
    for side in [1.0, -1.0] {
        draw_head_band(canvas, workspace, &skull_frame, side * 0.98, 0.02, side * 1.5, -0.25, 1.25, 8);
        draw_head_band(canvas, workspace, &skull_frame, side * 0.94, -0.42, side * 1.42, -0.95, 1.2, 8);
        draw_head_band(canvas, workspace, &skull_frame, side * 0.36, 1.85, side * 0.42, 2.75, 1.5, 10);
    }
    draw_head_band(canvas, workspace, &skull_frame, 0.0, 1.75, 0.0, 2.95, 1.7, 12);
    canvas.fill_path();

    // Forehead M-stripes fade smoothly out under the Loading spinner.
    let forehead_alpha = 1.0 - clamp(pose.spinner.alpha, 0.0, 1.0);
    if forehead_alpha > 0.01 {
        canvas.save();
        canvas.set_alpha(forehead_alpha);
        canvas.begin_path();
        draw_head_band(canvas, workspace, &skull_frame, 0.0, 0.62, 0.0, 1.6, 1.7, 12);
        for side in [1.0, -1.0] {
            draw_head_band(canvas, workspace, &skull_frame, side * 0.27, 0.68, side * 0.3, 1.5, 1.5, 12);
        }
        canvas.fill_path();
        canvas.restore();
    }
}

/// Subtle white chest bib & paw mittens for the Tuxedo coat, clipped cleanly inside the
/// SDF silhouette.
fn draw_tuxedo_markings(canvas: &mut CatCanvas, rig: &SolvedCatRig) {
    let sin_e = CatRigSpec::sin_elev();
    let cos_e = CatRigSpec::cos_elev();
    let forward_dot = rig.head_axis_z.y * sin_e + rig.head_axis_z.z * cos_e;
    canvas.set_fill_color(rgba(0.965, 0.965, 0.955, 1.0));

    if forward_dot > 0.05 {
        let bib_pos = CatRigSolver::project_rig_y_down(
            rig.chest + rig.head_axis_z.normalized_or_z() * 8.0 + Vec3::new(0.0, -3.5, 0.0),
        );
        let rx = 8.5 * (forward_dot * 1.4).min(1.0);
        let ry = 10.5;
        canvas.fill_ellipse(Rect::new(
            bib_pos.0 - rx,
            bib_pos.1 - ry,
            rx * 2.0,
            ry * 2.0,
        ));
    }
    for leg in [rig.leg_fl, rig.leg_fr, rig.leg_bl, rig.leg_br] {
        let p = CatRigSolver::project_rig_y_down(leg.foot);
        canvas.fill_ellipse(Rect::new(p.0 - 4.4, p.1 - 3.6, 8.8, 7.2));
    }
}

// MARK: - 3D Geodesic Skull Decals (`CV`, `BV`, `DV`)

#[derive(Clone, Copy)]
struct DecalPoint {
    u: f64,
    v: f64,
    f: f64,
    ok: bool,
}

fn make_skull_decal<'a>(
    workspace: &'a RigWorkspace,
    rig: &'a SolvedCatRig,
    az: f64,
    el: f64,
    depth_bias: f64,
) -> impl Fn(f64, f64) -> DecalPoint + 'a {
    let sk = CatRigSpec::SKULL;
    let hx = rig.head_axis_x;
    let hy = rig.head_axis_y;
    let hz = rig.head_axis_z;
    let sin_e = CatRigSpec::sin_elev();
    let cos_e = CatRigSpec::cos_elev();

    let h = az.sin() * el.cos();
    let g = el.sin();
    let e = az.cos() * el.cos();
    let s = 1.0
        / ((h / sk.0) * (h / sk.0) + (g / sk.1) * (g / sk.1) + (e / sk.2) * (e / sk.2)).sqrt();
    let gx = h * s;
    let gy = g * s;
    let gz = e * s;
    let normal = Vec3::new(
        gx / (sk.0 * sk.0),
        gy / (sk.1 * sk.1),
        gz / (sk.2 * sk.2),
    )
    .normalized_or_z();
    let tangent_u = Vec3::new(normal.z, 0.0, -normal.x).normalized(Vec3::new(1.0, 0.0, 0.0));
    let tangent_v = normal.cross(tangent_u);

    move |b, d| {
        let mut tx = gx + tangent_u.x * b + tangent_v.x * d;
        let mut ty = gy + tangent_u.y * b + tangent_v.y * d;
        let mut tz = gz + tangent_u.z * b + tangent_v.z * d;
        let p = 1.0
            / ((tx / sk.0) * (tx / sk.0)
                + (ty / sk.1) * (ty / sk.1)
                + (tz / sk.2) * (tz / sk.2))
                .sqrt();
        tx *= p;
        ty *= p;
        tz *= p;
        let nx = tx / (sk.0 * sk.0);
        let ny = ty / (sk.1 * sk.1);
        let nz = tz / (sk.2 * sk.2);
        let n_len = nx.hypot(ny).hypot(nz);
        let ky = hx.y * nx + hy.y * ny + hz.y * nz;
        let kz = hx.z * nx + hy.z * ny + hz.z * nz;
        let world = rig.head_point(tx, ty, tz);
        let facing = (ky * sin_e + kz * cos_e) / n_len.max(1e-9) / CatRigSpec::HEAD_SCALE;
        let u = world.x;
        let v = world.z * sin_e - world.y * cos_e;
        let depth = world.z * cos_e + world.y * sin_e;
        let ok = facing > 0.06
            && workspace.depth_at(u, v, 1usize << RigWorkspace::PART_SKULL) < depth + depth_bias;
        DecalPoint { u, v, f: facing, ok }
    }
}

fn stroke_decal(
    canvas: &mut CatCanvas,
    pts: &[DecalPoint],
    closed: bool,
    width: f64,
    min_width: f64,
) {
    let count = pts.len();
    let mut f_sum = 0.0;
    let mut ok_count = 0;
    for p in pts {
        if p.ok {
            f_sum += p.f;
            ok_count += 1;
        }
    }
    if ok_count < 2 {
        return;
    }
    canvas.set_line_width(
        (width * (0.45 + 0.55 * clamp(f_sum / ok_count as f64 * 1.15, 0.0, 1.0)))
            .max(min_width),
    );
    canvas.begin_path();
    if closed && ok_count == count {
        for (i, p) in pts.iter().enumerate() {
            if i == 0 {
                canvas.move_to(p.u, p.v);
            } else {
                canvas.line_to(p.u, p.v);
            }
        }
        canvas.close_path();
    } else {
        let mut start = 0;
        if closed {
            while start < count && pts[start].ok {
                start += 1;
            }
        }
        let mut drawing = false;
        for i in 0..count {
            let p = pts[(start + i) % count];
            if p.ok {
                if drawing {
                    canvas.line_to(p.u, p.v);
                } else {
                    canvas.move_to(p.u, p.v);
                }
                drawing = true;
            } else {
                drawing = false;
            }
        }
    }
    canvas.stroke_path();
}

fn fill_decal_poly<F>(
    canvas: &mut CatCanvas,
    coords: &[(f64, f64)],
    color: Color,
    decal: &F,
) where
    F: Fn(f64, f64) -> DecalPoint,
{
    let mapped: Vec<DecalPoint> = coords
        .iter()
        .map(|pt| decal(pt.0, pt.1))
        .filter(|pt| pt.ok)
        .collect();
    if mapped.len() < 3 {
        return;
    }
    canvas.set_fill_color(color);
    canvas.begin_path();
    for (i, pt) in mapped.iter().enumerate() {
        if i == 0 {
            canvas.move_to(pt.u, pt.v);
        } else {
            canvas.line_to(pt.u, pt.v);
        }
    }
    canvas.close_path();
    canvas.fill_path();
}

fn draw_face(
    canvas: &mut CatCanvas,
    workspace: &RigWorkspace,
    rig: &SolvedCatRig,
    pose: &CatPose,
    palette: &CatPalette,
    eff_scale: f64,
    hi: bool,
) {
    let eyes = pose.eyes;
    let min_w = 0.95 / eff_scale;
    canvas.set_line_cap(LineCap::Round);
    canvas.set_line_join(LineJoin::Round);

    let open_val = clamp(eyes.open, 0.0, 1.25);
    let happy_val = clamp(eyes.happy, 0.0, 1.0);
    let dizzy_val = clamp(eyes.dizzy, 0.0, 1.0);

    // 1. Eyes (left +1, right -1).
    for side in [1.0, -1.0] {
        let decal = make_skull_decal(
            workspace,
            rig,
            side * CatRigSpec::EYE_AZ + clamp(eyes.look_x, -1.0, 1.0) * 0.09,
            CatRigSpec::EYE_EL + clamp(eyes.look_y, -1.0, 1.0) * 0.09,
            0.3,
        );
        let vis = smooth(0.08, 0.26, decal(0.0, 0.0).f);
        if vis <= 0.0 {
            continue;
        }

        canvas.save();
        canvas.set_alpha(vis);

        let is_lid = happy_val.max(1.0 - smooth(0.3, 0.55, open_val));
        canvas.set_stroke_color(if dizzy_val > 0.5 || is_lid > 0.5 {
            palette.lid
        } else {
            palette.eye
        });

        if dizzy_val > 0.5 {
            let segs = if hi { 44 } else { 30 };
            let phase = eyes.phase * side;
            let max_r = CatRigSpec::EYE_R + 0.5;
            let mut pts: Vec<DecalPoint> = Vec::with_capacity(segs + 1);
            for i in 0..=segs {
                let u = i as f64 / segs as f64;
                let ang = u * TAU * 2.15 + phase;
                let rad = max_r * (0.06 + 0.94 * u);
                pts.push(decal(ang.cos() * rad * side, ang.sin() * rad));
            }
            stroke_decal(canvas, &pts, false, CatRigSpec::EYE_W * 0.92, min_w);
            canvas.restore();
            continue;
        }

        let radius = CatRigSpec::EYE_R * mix(1.0, 0.75, dizzy_val * 2.0);
        let segs = if hi { 40 } else { 26 };
        let p = open_val.min(1.0);
        let mut top_lift = if p > 0.12 {
            mix(0.3, 1.0, (p - 0.12) / 0.88)
        } else {
            mix(-0.5, 0.3, p / 0.12)
        };
        let mut bot_drop = mix(-0.5, -1.0, (p / 0.3).min(1.0));
        let tilt = 0.16
            * smooth(0.0, 0.3, p)
            * (1.0 - smooth(0.45, 0.95, p))
            * (1.0 - happy_val)
            * side;
        if open_val > 1.0 {
            top_lift = open_val;
            bot_drop = -open_val;
        }
        top_lift = mix(top_lift, 0.62, happy_val);
        bot_drop = mix(bot_drop, 0.62, happy_val);
        let y_off = mix(mix(1.2, 0.0, p), -2.0, happy_val);
        let x_scale = mix(1.0, 1.04, happy_val.max(1.0 - p));

        let mut pts: Vec<DecalPoint> = Vec::with_capacity(segs);
        for k in 0..segs {
            let ang = k as f64 / segs as f64 * TAU;
            let sv = ang.sin();
            let cv = ang.cos();
            let lx = cv * radius * x_scale;
            let ly = y_off
                + radius
                    * ((if sv > 0.0 { top_lift * sv } else { -bot_drop * sv })
                        - if sv > 0.0 { tilt * cv * sv } else { 0.0 });
            pts.push(decal(lx, ly));
        }

        if let Some(pupil_color) = palette.pupil {
            if is_lid <= 0.5 {
                let visible: Vec<DecalPoint> =
                    pts.iter().copied().filter(|pt| pt.ok).collect();
                if visible.len() > 5 {
                    canvas.set_fill_color(pupil_color);
                    canvas.begin_path();
                    for (i, pt) in visible.iter().enumerate() {
                        if i == 0 {
                            canvas.move_to(pt.u, pt.v);
                        } else {
                            canvas.line_to(pt.u, pt.v);
                        }
                    }
                    canvas.close_path();
                    canvas.fill_path();
                }
            }
        }
        stroke_decal(
            canvas,
            &pts,
            true,
            CatRigSpec::EYE_W * mix(1.0, 1.12, happy_val),
            min_w,
        );
        canvas.restore();
    }

    // 2. Open mouth with tongue & twin white fangs (`m > 0.03`).
    let m = clamp(pose.mouth.open, 0.0, 1.15);
    if m > 0.03 {
        let decal = make_skull_decal(workspace, rig, 0.0, -0.3, 0.6);
        let vis = smooth(0.06, 0.24, decal(0.0, 0.0).f);
        if vis > 0.0 {
            let b = mix(2.8, 8.0, m.min(1.0).sqrt());
            let depth = 12.5 * m;
            let top_y = 3.2;
            let segs = if hi { 36 } else { 22 };

            canvas.save();
            canvas.set_alpha(vis);

            let mut cavity: Vec<(f64, f64)> = Vec::with_capacity(segs);
            let mut tongue: Vec<(f64, f64)> = Vec::with_capacity(segs);
            for i in 0..segs {
                let u = i as f64 / segs as f64 * TAU;
                let su = u.sin();
                let cu = u.cos();
                cavity.push((
                    cu * b * if su < 0.0 { 1.0 - 0.1 * su * su } else { 1.0 },
                    top_y - 1.6 * m + su * if su > 0.0 { 2.2 * m } else { depth },
                ));
                tongue.push((
                    cu * b * 0.62,
                    top_y - 1.6 * m - depth * 0.72
                        + su * depth * if su > 0.0 { 0.26 } else { 0.2 },
                ));
            }

            fill_decal_poly(canvas, &cavity, palette.mouth, &decal);
            fill_decal_poly(canvas, &tongue, rgba(0.949, 0.529, 0.549, 1.0), &decal); // #F2878C
            if m > 0.35 {
                let white = rgba(1.0, 1.0, 1.0, 1.0);
                for side in [1.0, -1.0] {
                    fill_decal_poly(
                        canvas,
                        &[
                            (side * b * 0.74, top_y - 0.5 * m),
                            (side * b * 0.34, top_y + 0.3 * m),
                            (side * b * 0.52, top_y - 4.2 * m),
                        ],
                        white,
                        &decal,
                    );
                }
            }
            canvas.restore();
        }
    }

    // 3. Forehead 8-spoke loading spinner.
    let sin_e = CatRigSpec::sin_elev();
    let cos_e = CatRigSpec::cos_elev();
    let spin_vis = clamp(pose.spinner.alpha, 0.0, 1.0)
        * smooth(
            -0.5,
            -0.15,
            rig.head_axis_z.y * sin_e + rig.head_axis_z.z * cos_e,
        );
    if spin_vis > 0.01 {
        let decal = make_skull_decal(workspace, rig, 0.0, CatRigSpec::SPIN_EL, 5.0);
        let spin_r = CatRigSpec::SPIN_R;
        let half_seg = (CatRigSpec::SPOKE_L - CatRigSpec::SPOKE_W) * 0.5;
        let cap_r = CatRigSpec::SPOKE_W * 0.5;
        let phase = pose.spinner.phase - pose.spinner.phase.floor();

        for q in 0..8 {
            let ang = q as f64 / 8.0 * TAU;
            let sa = ang.sin();
            let ca = ang.cos();
            let spoke_pt = |o: f64, oa: f64| decal(-(sa * o) - ca * oa, ca * o - sa * oa);
            let center_pt = spoke_pt(spin_r, 0.0);
            let spoke_vis = if center_pt.ok {
                smooth(0.16, 0.42, center_pt.f)
            } else {
                0.0
            };
            if spoke_vis < 0.02 {
                continue;
            }

            let k = (phase - q as f64 / 8.0) - (phase - q as f64 / 8.0).floor();
            let shade = smooth(0.12, 0.98, k);
            let r = mix(palette.spin_light.0, palette.spin_dark.0, shade) / 255.0;
            let g = mix(palette.spin_light.1, palette.spin_dark.1, shade) / 255.0;
            let b = mix(palette.spin_light.2, palette.spin_dark.2, shade) / 255.0;
            canvas.set_fill_color(rgba(r, g, b, spin_vis * spoke_vis));
            canvas.begin_path();
            for o in 0..14 {
                let dir = if o < 7 { 1.0 } else { -1.0 };
                let cap_ang = (o % 7) as f64 / 6.0 * std::f64::consts::PI
                    - std::f64::consts::PI * 0.5
                    + if dir < 0.0 { std::f64::consts::PI } else { 0.0 };
                let pt = spoke_pt(
                    spin_r + dir * half_seg + cap_ang.cos() * cap_r,
                    cap_ang.sin() * cap_r,
                );
                if o == 0 {
                    canvas.move_to(pt.u, pt.v);
                } else {
                    canvas.line_to(pt.u, pt.v);
                }
            }
            canvas.close_path();
            canvas.fill_path();
        }
    }
}

// MARK: - Comic & Atmospheric FX (`qV`, `yV`, `cV`, `AV`)

#[derive(Clone, Copy)]
struct LetterGlyph {
    width: f64,
    strokes: &'static [&'static [(f64, f64)]],
}

const GLYPH_M: &[&[(f64, f64)]] = &[&[
    (0.2, 10.3),
    (0.9, 0.1),
    (4.7, 6.6),
    (8.5, -0.3),
    (9.5, 10.0),
]];
const GLYPH_E: &[&[(f64, f64)]] = &[
    &[(6.3, 0.2), (0.5, 0.0), (0.0, 9.8), (6.6, 10.1)],
    &[(-0.3, 5.1), (5.3, 4.6)],
];
const GLYPH_O: &[&[(f64, f64)]] = &[&[
    (5.4, -0.2),
    (1.5, 0.9),
    (-0.1, 5.2),
    (1.8, 9.4),
    (5.2, 10.1),
    (8.8, 8.0),
    (9.3, 4.0),
    (7.3, 0.6),
    (4.0, 0.1),
]];
const GLYPH_W: &[&[(f64, f64)]] = &[&[
    (0.0, -0.2),
    (2.8, 10.1),
    (6.0, 2.6),
    (8.9, 9.8),
    (12.1, -0.6),
]];
const GLYPH_EXCLAMATION: &[&[(f64, f64)]] = &[
    &[(0.9, -0.9), (0.4, 6.3)],
    &[(0.1, 9.7), (0.4, 10.0)],
];

fn letter_glyph(ch: char) -> Option<LetterGlyph> {
    match ch {
        'M' => Some(LetterGlyph { width: 10.6, strokes: GLYPH_M }),
        'E' => Some(LetterGlyph { width: 6.6, strokes: GLYPH_E }),
        'O' => Some(LetterGlyph { width: 9.4, strokes: GLYPH_O }),
        'W' => Some(LetterGlyph { width: 12.0, strokes: GLYPH_W }),
        '!' => Some(LetterGlyph { width: 1.2, strokes: GLYPH_EXCLAMATION }),
        _ => None,
    }
}

const LETTER_JITTER: [(f64, f64); 5] =
    [(-7.0, 0.7), (4.0, -0.8), (-3.0, 0.5), (6.0, -0.3), (9.0, -0.9)];

#[inline(always)]
fn hash_noise(e: f64) -> f64 {
    let r = (e * 127.1 + 3.7).sin() * 43758.5453;
    (r - r.floor()) * 2.0 - 1.0
}

fn draw_tapered_ink_line(
    canvas: &mut CatCanvas,
    pts: &[(f64, f64)],
    width_at: &dyn Fn(f64) -> f64,
) {
    let n = pts.len();
    if n < 2 {
        return;
    }
    let mut side_a: Vec<Point> = Vec::with_capacity(n);
    let mut side_b: Vec<Point> = Vec::with_capacity(n);
    for i in 0..n {
        let p_prev = pts[i.saturating_sub(1)];
        let p_next = pts[(i + 1).min(n - 1)];
        let len = (p_next.0 - p_prev.0).hypot(p_next.1 - p_prev.1).max(1e-6);
        let hw = width_at(i as f64 / (n - 1) as f64) * 0.5;
        let nx = -(p_next.1 - p_prev.1) / len * hw;
        let ny = (p_next.0 - p_prev.0) / len * hw;
        side_a.push(Point::new(pts[i].0 + nx, pts[i].1 + ny));
        side_b.push(Point::new(pts[i].0 - nx, pts[i].1 - ny));
    }
    canvas.begin_path();
    for (i, pt) in side_a.iter().enumerate() {
        if i == 0 {
            canvas.move_to(pt.x, pt.y);
        } else {
            canvas.line_to(pt.x, pt.y);
        }
    }
    for pt in side_b.iter().rev() {
        canvas.line_to(pt.x, pt.y);
    }
    canvas.close_path();
    canvas.fill_path();

    for (pt, u) in [(pts[0], 0.0), (pts[n - 1], 1.0)] {
        let r = width_at(u) * 0.5;
        canvas.begin_path();
        canvas.add_arc(pt.0, pt.1, r, 0.0, TAU, false);
        canvas.fill_path();
    }
}

fn draw_sticker_shape(
    canvas: &mut CatCanvas,
    mut build_path: impl FnMut(&mut CatCanvas),
    fill_color: Option<Color>,
    stroke_color: Option<Color>,
    stroke_width: f64,
) {
    canvas.set_line_join(LineJoin::Round);
    canvas.set_line_cap(LineCap::Round);
    canvas.set_stroke_color(CatPalette::COL_STICKER);
    canvas.set_line_width((if stroke_color.is_some() { stroke_width } else { 0.0 }) + 2.6);
    build_path(canvas);
    canvas.stroke_path();
    if let Some(fill) = fill_color {
        canvas.set_fill_color(fill);
        build_path(canvas);
        canvas.fill_path();
    }
    if let Some(stroke) = stroke_color {
        canvas.set_stroke_color(stroke);
        canvas.set_line_width(stroke_width);
        build_path(canvas);
        canvas.stroke_path();
    }
}

#[allow(clippy::too_many_arguments)]
fn wobble_pt(
    cx: f64,
    cy: f64,
    k: f64,
    n: f64,
    ang: f64,
    seed: f64,
    amp: f64,
    scale: f64,
) -> (f64, f64) {
    let ca = ang.cos();
    let sa = ang.sin();
    let w = 1.0
        + amp
            * ((2.0 * ang + seed).sin() * 0.5
                + (3.0 * ang + seed * 1.7).sin() * 0.35
                + (5.0 * ang + seed * 2.3).sin() * 0.18);
    let exp_p = if k > 9.0 * scale { 0.86 } else { 1.0 };
    let sx = (if ca < 0.0 {
        -1.0
    } else if ca > 0.0 {
        1.0
    } else {
        0.0
    }) * ca.abs().powf(exp_p);
    let sy = (if sa < 0.0 {
        -1.0
    } else if sa > 0.0 {
        1.0
    } else {
        0.0
    }) * sa.abs().powf(exp_p);
    (cx + sx * k * w, cy + sy * n * w)
}

#[allow(clippy::too_many_arguments)]
fn draw_bubble_oval(
    canvas: &mut CatCanvas,
    cx: f64,
    cy: f64,
    k: f64,
    n: f64,
    seed: f64,
    amp: f64,
    overlap: f64,
    ink_w: f64,
    scale: f64,
) {
    let segs = if k > 9.0 * scale { 64 } else { 24 };
    let start_a = -2.2;
    canvas.set_fill_color(rgba(1.0, 1.0, 1.0, 1.0));
    canvas.begin_path();
    for i in 0..segs {
        let pt = wobble_pt(
            cx,
            cy,
            k,
            n,
            start_a + i as f64 / segs as f64 * TAU,
            seed,
            amp,
            scale,
        );
        if i == 0 {
            canvas.move_to(pt.0, pt.1);
        } else {
            canvas.line_to(pt.0, pt.1);
        }
    }
    canvas.close_path();
    if k < 9.0 * scale {
        canvas.save();
        canvas.set_stroke_color(rgba(1.0, 1.0, 1.0, 1.0));
        canvas.set_line_width(ink_w + 3.0 * scale);
        canvas.draw_path(DrawMode::FillStroke);
        canvas.restore();
    } else {
        canvas.fill_path();
    }

    let mut outline_pts: Vec<(f64, f64)> = Vec::with_capacity(segs + 1);
    for i in 0..=segs {
        let u = i as f64 / segs as f64;
        let pt = wobble_pt(
            cx,
            cy,
            k,
            n,
            start_a + u * (TAU + overlap),
            seed,
            amp,
            scale,
        );
        let grow = 1.0
            + amp * 1.5
                * (smooth(0.8, 1.0, u) - smooth(0.86, 1.0, 1.0 - u) * 0.5);
        outline_pts.push((cx + (pt.0 - cx) * grow, cy + (pt.1 - cy) * grow));
    }
    canvas.set_fill_color(CatPalette::COL_INK);
    let width_at = |u: f64| {
        ink_w
            * (0.8 + 0.3 * (u * 9.0 + seed).sin() * (u * 4.0 + 1.0).sin())
            * (0.45 + 0.55 * smooth(0.0, 0.09, u.min(1.0 - u)))
    };
    draw_tapered_ink_line(canvas, &outline_pts, &width_at);
}

fn draw_meow_bubble(
    canvas: &mut CatCanvas,
    rig: &SolvedCatRig,
    fx: &CatFXState,
    view_bounds: Option<ViewBounds>,
) {
    let loud = clamp(fx.loud, 0.0, 1.0);
    let meow_val = clamp(fx.meow, 0.0, 1.0);
    let word = if loud > 0.5 { "MEOW!" } else { "MEOW" };
    let spacing = 3.1;
    let boil_seed = fx.boil * 31.0;
    let scale = mix(0.72, 1.0, loud) * mix(0.35, 1.0, meow_val);

    let chars: Vec<char> = word.chars().collect();
    let mut text_width = -spacing;
    for ch in chars.iter().copied() {
        let width = match letter_glyph(ch) {
            Some(glyph) => glyph.width,
            None => 8.0,
        };
        text_width += width + spacing;
    }
    let rx = (text_width * 0.5 + 10.5) * scale;
    let ry = 13.6 * scale;
    let head_2d = CatRigSolver::project_rig_y_down(rig.head);
    let bias_x = clamp(rig.head_axis_z.x / CatRigSpec::HEAD_SCALE * 1.5, -1.0, 1.0);
    let mut bx = head_2d.0 + bias_x * 24.0;
    let mut by = head_2d.1 - 53.5 - 4.0 * loud;
    if let Some(vb) = view_bounds {
        bx = clamp(
            bx,
            vb.0 + rx + 5.0,
            (vb.0 + rx + 5.0).max(vb.2 - rx - 5.0),
        );
        by = clamp(
            by,
            vb.1 + ry + 4.5,
            (vb.1 + ry + 4.5).max(vb.3),
        );
    }

    canvas.save();
    canvas.set_alpha(smooth(0.05, 0.4, meow_val));
    canvas.set_line_join(LineJoin::Round);
    canvas.set_line_cap(LineCap::Round);

    let qx = head_2d.0 + bias_x * 5.0;
    let mx = bx + clamp((qx - bx) * 0.55, -rx * 0.62, rx * 0.62);
    let ratio = (mx - bx) / rx.max(1e-6);
    let py = ry * (1.0 - ratio * ratio).max(0.0).sqrt() + 1.2 * scale;
    let jx = clamp(qx - mx, -8.0, 8.0) * scale;

    draw_bubble_oval(
        canvas,
        mx + jx * 0.35,
        by + py + 4.6 * scale,
        3.9 * scale,
        3.0 * scale,
        1.3 + boil_seed,
        0.1,
        0.4,
        1.7 * scale,
        scale,
    );
    draw_bubble_oval(
        canvas,
        mx + jx,
        by + py + 11.2 * scale,
        2.2 * scale,
        1.8 * scale,
        4.1 + boil_seed,
        0.1,
        0.4,
        1.4 * scale,
        scale,
    );
    draw_bubble_oval(
        canvas,
        bx,
        by,
        rx,
        ry,
        0.6 + boil_seed * 0.4,
        0.045,
        0.3,
        3.0 * scale,
        scale,
    );

    canvas.set_stroke_color(CatPalette::COL_INK);
    let mut cursor_x = bx - text_width * 0.5 * scale;
    for (u_idx, ch) in chars.iter().copied().enumerate() {
        let Some(glyph) = letter_glyph(ch) else {
            continue;
        };
        let jit = LETTER_JITTER[u_idx % LETTER_JITTER.len()];
        let rot = (jit.0 + 1.6 * hash_noise(u_idx as f64 + boil_seed))
            * std::f64::consts::PI
            / 180.0;
        let cr = rot.cos();
        let sr = rot.sin();
        for (s_idx, stroke) in glyph.strokes.iter().enumerate() {
            let mut pts: Vec<Point> = Vec::with_capacity(stroke.len());
            for (d_idx, raw_pt) in stroke.iter().enumerate() {
                let seed = (u_idx * 40 + s_idx * 9 + d_idx) as f64 + boil_seed;
                let lx = (raw_pt.0 - glyph.width * 0.5 + hash_noise(seed) * 0.32) * scale;
                let ly = (raw_pt.1 - 5.0 + hash_noise(seed + 0.5) * 0.32) * scale;
                pts.push(Point::new(
                    cursor_x + glyph.width * 0.5 * scale + lx * cr - ly * sr,
                    by + jit.1 * scale + lx * sr + ly * cr,
                ));
            }
            canvas.set_line_width(
                (2.45 + 0.35 * hash_noise((u_idx * 3 + s_idx) as f64)) * scale,
            );
            canvas.begin_path();
            canvas.move_to(pts[0].x, pts[0].y);
            for r in 1..pts.len() {
                let prev = pts[r - 1];
                let curr = pts[r];
                if ch == 'O' {
                    if r + 1 < pts.len() {
                        let nxt = pts[r + 1];
                        // Swift addQuadCurve(to: midpoint, control: curr).
                        canvas.quad_to(
                            curr.x,
                            curr.y,
                            (curr.x + nxt.x) * 0.5,
                            (curr.y + nxt.y) * 0.5,
                        );
                    } else {
                        canvas.line_to(curr.x, curr.y);
                    }
                } else {
                    let bend = 0.045 * hash_noise((u_idx * 7 + s_idx * 3 + r) as f64);
                    let ctrl = Point::new(
                        (prev.x + curr.x) * 0.5 - (curr.y - prev.y) * bend,
                        (prev.y + curr.y) * 0.5 + (curr.x - prev.x) * bend,
                    );
                    canvas.quad_to(ctrl.x, ctrl.y, curr.x, curr.y);
                }
            }
            canvas.stroke_path();
        }
        cursor_x += (glyph.width + spacing) * scale;
    }
    canvas.restore();
}

fn make_heart_path() -> CanvasPath {
    let mut path = CanvasPath::new();
    path.move_to(0.0, 1.0);
    path.curve_to(-1.5, -0.05, -1.15, -1.15, -0.5, -1.05);
    path.curve_to(-0.2, -1.0, 0.0, -0.75, 0.0, -0.5);
    path.curve_to(0.0, -0.75, 0.2, -1.0, 0.5, -1.05);
    path.curve_to(1.15, -1.15, 1.5, -0.05, 0.0, 1.0);
    path.close();
    path
}

fn draw_fx(
    canvas: &mut CatCanvas,
    rig: &SolvedCatRig,
    pose: &CatPose,
    layer: FXLayer,
    view_bounds: Option<ViewBounds>,
) {
    let fx = pose.fx;
    if !(fx.zzz > 0.01
        || fx.hearts > 0.01
        || fx.stars > 0.01
        || fx.impact_l > 0.01
        || fx.impact_r > 0.01
        || fx.purr > 0.01
        || fx.meow > 0.01)
    {
        return;
    }
    let g_phase = fx.phase - fx.phase.floor();
    let is_front = layer == FXLayer::Front;
    let is_back = layer == FXLayer::Back;
    let head_2d = CatRigSolver::project_rig_y_down(rig.head);

    canvas.save();

    // 1. Orbiting 3D dizzy stars (depth-split across back & front layers!).
    if fx.stars > 0.01 {
        let orbit_r = 24.0 * (0.7 + 0.3 * fx.stars);
        let star_y = rig.head.y + 40.0;
        let mut stars: Vec<Vec3> = Vec::with_capacity(5);
        for i in 0..5 {
            let ang = (i as f64 / 5.0 + g_phase) * TAU;
            stars.push(Vec3::new(
                rig.head.x + ang.cos() * orbit_r,
                star_y + 1.5 * (ang * 2.0).sin(),
                rig.head.z + ang.sin() * orbit_r,
            ));
        }
        stars.sort_by(|a, b| a.z.total_cmp(&b.z));
        for st in stars {
            let behind_head = st.z < rig.head.z;
            if behind_head {
                if !is_back {
                    continue;
                }
            } else if !is_front {
                continue;
            }
            let pt = CatRigSolver::project_rig_y_down(st);
            let rad = 4.1
                * (0.85 + 0.15 * (st.z - rig.head.z) / orbit_r)
                * mix(0.4, 1.0, fx.stars);
            canvas.save();
            canvas.set_alpha(clamp(fx.stars * 1.5, 0.0, 1.0));
            draw_sticker_shape(
                canvas,
                |canvas| {
                    canvas.begin_path();
                    for d in 0..10 {
                        let ang = -std::f64::consts::PI * 0.5
                            + d as f64 * std::f64::consts::PI / 5.0;
                        let r = if d & 1 != 0 { rad * 0.52 } else { rad };
                        let cg = Point::new(pt.0 + ang.cos() * r, pt.1 + ang.sin() * r);
                        if d == 0 {
                            canvas.move_to(cg.x, cg.y);
                        } else {
                            canvas.line_to(cg.x, cg.y);
                        }
                    }
                    canvas.close_path();
                },
                Some(CatPalette::COL_AMBER),
                None,
                0.0,
            );
            canvas.restore();
        }
    }

    // 2. Sleep Zzz (front layer).
    if is_front && fx.zzz > 0.01 {
        let z_stroke = rgba(0.227, 0.227, 0.227, 1.0); // #3a3a3a
        for b in 0..3 {
            let u = (g_phase + b as f64 / 3.0) % 1.0;
            let alpha = smooth(0.0, 0.18, u) * (1.0 - smooth(0.72, 1.0, u)) * fx.zzz;
            if alpha < 0.02 {
                continue;
            }
            let sz = mix(2.4, 5.4, u);
            let px = head_2d.0 + 17.0 + u * 17.0 + (u * 7.0).sin() * 2.2;
            let py = head_2d.1 - 20.0 - u * 30.0;
            let rot = -0.14 + 0.1 * (u * 6.0).sin();
            canvas.save();
            canvas.set_alpha(alpha);
            canvas.translate(px, py);
            canvas.rotate(rot);
            draw_sticker_shape(
                canvas,
                |canvas| {
                    canvas.begin_path();
                    canvas.move_to(-sz * 0.8, -sz);
                    canvas.line_to(sz * 0.8, -sz);
                    canvas.line_to(-sz * 0.8, sz);
                    canvas.line_to(sz * 0.8, sz);
                },
                None,
                Some(z_stroke),
                mix(1.5, 2.2, u),
            );
            canvas.restore();
        }
    }

    // 3. Rising golden hearts (front layer).
    if is_front && fx.hearts > 0.01 {
        for b in 0..3 {
            let u = (g_phase + b as f64 / 3.0) % 1.0;
            let alpha = smooth(0.0, 0.15, u) * (1.0 - smooth(0.7, 1.0, u)) * fx.hearts;
            if alpha < 0.02 {
                continue;
            }
            let side = if b == 1 { -1.0 } else { 1.0 };
            let sz = mix(2.6, 4.8, smooth(0.0, 0.5, u));
            let px = head_2d.0
                + side * (22.0 + 9.0 * u + 2.5 * (u * 9.0 + b as f64).sin());
            let py = head_2d.1 - 14.0 - u * 32.0;
            let rot = 0.16 * (u * 8.0 + b as f64).sin();
            canvas.save();
            canvas.set_alpha(alpha);
            canvas.translate(px, py);
            canvas.rotate(rot);
            canvas.scale(sz, sz);

            canvas.set_line_join(LineJoin::Round);
            canvas.set_stroke_color(CatPalette::COL_STICKER);
            canvas.set_line_width(2.6 / sz);
            // CanvasPath is consumed by add_path; rebuild the identical path for filling.
            canvas.add_path(make_heart_path());
            canvas.stroke_path();
            canvas.set_fill_color(CatPalette::COL_AMBER);
            canvas.add_path(make_heart_path());
            canvas.fill_path();
            canvas.restore();
        }
    }

    // 4. Hand-drawn MEOW! speech bubble (front layer).
    if is_front && fx.meow > 0.01 {
        draw_meow_bubble(canvas, rig, &fx, view_bounds);
    }

    // 5. Flanking purr vibration arcs (back layer).
    if is_back && fx.purr > 0.01 {
        let body_2d = CatRigSolver::project_rig_y_down(rig.chest.lerped(rig.head, 0.15));
        let left_edge = (rig.pelvis.x - 17.0).min((rig.chest.x - 18.0).min(head_2d.0 - 24.0));
        let right_edge = (rig.pelvis.x + 17.0).max((rig.chest.x + 18.0).max(head_2d.0 + 24.0));
        canvas.set_line_cap(LineCap::Round);
        let span = 0.3;
        for side in [-1.0, 1.0] {
            for j in 0..3 {
                let u = (g_phase * 2.0 + j as f64 / 3.0) % 1.0;
                let rad = 29.0 + u * 11.0;
                let alpha = smooth(0.0, 0.25, u) * (1.0 - smooth(0.55, 1.0, u)) * fx.purr;
                if alpha < 0.02 {
                    continue;
                }
                canvas.save();
                canvas.set_alpha(alpha);
                canvas.set_stroke_color(CatPalette::COL_GREY);
                canvas.set_line_width(1.5);
                canvas.begin_path();
                canvas.add_arc(
                    if side > 0.0 { right_edge - 24.0 } else { left_edge + 24.0 },
                    body_2d.1,
                    rad,
                    if side > 0.0 { -span } else { std::f64::consts::PI - span },
                    if side > 0.0 { span } else { std::f64::consts::PI + span },
                    false,
                );
                canvas.stroke_path();
                canvas.restore();
            }
        }
    }

    // 6. Radial paw-strike impact lines (layer chosen by facing Z).
    let fwd_w = rig.frame.dir(Vec3::new(0.0, 0.0, 1.0));
    let imp_l = fx.impact_l;
    let imp_r = fx.impact_r;
    let both = imp_l > 0.01 && imp_r > 0.01;
    let impact_layer = if fwd_w.z > 0.1 { is_front } else { is_back };
    if impact_layer {
        let strikes: Vec<(f64, Vec3)> = if both {
            vec![(imp_l.max(imp_r), rig.leg_fl.foot.lerped(rig.leg_fr.foot, 0.5))]
        } else {
            vec![(imp_l, rig.leg_fl.foot), (imp_r, rig.leg_fr.foot)]
        };
        let sin_e = CatRigSpec::sin_elev();
        let cos_e = CatRigSpec::cos_elev();
        let core_ink = rgba(0.169, 0.169, 0.169, 1.0); // #2b2b2b

        for (strength, foot) in strikes {
            if strength < 0.01 {
                continue;
            }
            let root_y = pose.root.y;
            let inner_r = (if both { 17.0 } else { 11.0 }) + (1.0 - strength) * 7.0;
            let ray_len = (3.0 + 5.0 * strength) * if both { 1.15 } else { 1.0 };
            let base_ang = fwd_w.x.atan2(fwd_w.z);

            canvas.save();
            canvas.set_alpha(clamp(strength * 1.8, 0.0, 1.0));
            canvas.set_line_cap(LineCap::Round);
            for pass in 0..=1 {
                canvas.begin_path();
                for d in -2..=2 {
                    let ang = base_ang + d as f64 * 0.62;
                    let len_scale = if d & 1 != 0 { 0.6 } else { 1.0 };
                    let sa = ang.sin();
                    let ca = ang.cos();
                    let r1 = inner_r + ray_len * len_scale;
                    canvas.move_to(
                        foot.x + sa * inner_r,
                        (foot.z + ca * inner_r) * sin_e - root_y * cos_e,
                    );
                    canvas.line_to(
                        foot.x + sa * r1,
                        (foot.z + ca * r1) * sin_e - root_y * cos_e,
                    );
                }
                canvas.set_stroke_color(if pass == 1 { core_ink } else { CatPalette::COL_STICKER });
                canvas.set_line_width(if pass == 1 { 2.0 } else { 4.4 });
                canvas.stroke_path();
            }
            canvas.restore();
        }
    }
    canvas.restore();
}

// MARK: - 5-Color Skeleton Debug Overlay (`xV`)

fn draw_bone_chain(
    canvas: &mut CatCanvas,
    _rig: &SolvedCatRig,
    pts: &[Vec3],
    color: Color,
    inv_scale: f64,
    white: Color,
) {
    canvas.set_stroke_color(color);
    canvas.set_line_width((1.4 * inv_scale).max(1.1));
    canvas.begin_path();
    for (i, v) in pts.iter().enumerate() {
        let p = CatRigSolver::project_rig_y_down(*v);
        if i == 0 {
            canvas.move_to(p.0, p.1);
        } else {
            canvas.line_to(p.0, p.1);
        }
    }
    canvas.stroke_path();

    let r = (1.5 * inv_scale).max(1.15);
    canvas.set_fill_color(white);
    canvas.set_line_width((0.7 * inv_scale).max(0.5));
    for v in pts {
        let p = CatRigSolver::project_rig_y_down(*v);
        canvas.begin_path();
        canvas.add_arc(p.0, p.1, r, 0.0, TAU, false);
        canvas.draw_path(DrawMode::FillStroke);
    }
}

fn draw_bones(canvas: &mut CatCanvas, rig: &SolvedCatRig, scale: f64) {
    let inv_scale = 1.0 / scale.max(0.25);
    canvas.save();
    canvas.set_line_cap(LineCap::Round);
    canvas.set_line_join(LineJoin::Round);

    let cyan = rgba(0.200, 0.710, 0.898, 1.0); // #33b5e5
    let pink = rgba(1.000, 0.365, 0.451, 1.0); // #ff5d73
    let violet = rgba(0.690, 0.486, 1.000, 1.0); // #b07cff
    let mint = rgba(0.373, 0.827, 0.553, 1.0); // #5fd38d
    let amber = CatPalette::COL_AMBER; // #EAB73C
    let white = rgba(1.0, 1.0, 1.0, 1.0);

    draw_bone_chain(
        canvas,
        rig,
        &[rig.chest, rig.leg_fl.hip, rig.leg_fl.knee, rig.leg_fl.paw, rig.leg_fl.toe],
        cyan,
        inv_scale,
        white,
    );
    draw_bone_chain(
        canvas,
        rig,
        &[rig.pelvis, rig.leg_bl.hip, rig.leg_bl.knee, rig.leg_bl.paw, rig.leg_bl.toe],
        cyan,
        inv_scale,
        white,
    );
    draw_bone_chain(
        canvas,
        rig,
        &[rig.chest, rig.leg_fr.hip, rig.leg_fr.knee, rig.leg_fr.paw, rig.leg_fr.toe],
        pink,
        inv_scale,
        white,
    );
    draw_bone_chain(
        canvas,
        rig,
        &[rig.pelvis, rig.leg_br.hip, rig.leg_br.knee, rig.leg_br.paw, rig.leg_br.toe],
        pink,
        inv_scale,
        white,
    );
    let mut tail_chain = Vec::with_capacity(rig.tail.len() + 1);
    tail_chain.push(rig.pelvis);
    tail_chain.extend(rig.tail.iter().copied());
    draw_bone_chain(canvas, rig, &tail_chain, violet, inv_scale, white);
    draw_bone_chain(
        canvas,
        rig,
        &[rig.head, rig.ear_l.base, rig.ear_l.tip],
        mint,
        inv_scale,
        white,
    );
    draw_bone_chain(
        canvas,
        rig,
        &[rig.head, rig.ear_r.base, rig.ear_r.tip],
        mint,
        inv_scale,
        white,
    );
    draw_bone_chain(
        canvas,
        rig,
        &[rig.pelvis, rig.spine, rig.chest, rig.neck, rig.head],
        amber,
        inv_scale,
        white,
    );
    canvas.restore();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn optional_hex(value: Option<u32>) -> Option<Color> {
        value.map(|rgb| Color::hex(rgb, 1.0))
    }

    #[allow(clippy::too_many_arguments)]
    fn check_palette(
        coat: CatCoat,
        fur: u32,
        rim: u32,
        eye: u32,
        lid: u32,
        pupil: Option<u32>,
        stripe: Option<u32>,
        mouth: u32,
        sticker: u32,
        spin_light: (f64, f64, f64),
        spin_dark: (f64, f64, f64),
    ) {
        let palette = CatPalette::palette(coat);
        assert_eq!(palette.fur, Color::hex(fur, 1.0));
        assert_eq!(palette.rim, Color::hex(rim, 1.0));
        assert_eq!(palette.eye, Color::hex(eye, 1.0));
        assert_eq!(palette.lid, Color::hex(lid, 1.0));
        assert_eq!(palette.pupil, optional_hex(pupil));
        assert_eq!(palette.stripe, optional_hex(stripe));
        assert_eq!(palette.mouth, Color::hex(mouth, 1.0));
        assert_eq!(palette.sticker, Color::hex(sticker, 1.0));
        assert_eq!(palette.spin_light, spin_light);
        assert_eq!(palette.spin_dark, spin_dark);
    }

    #[test]
    fn palette_matches_every_swift_coat() {
        assert_eq!(CatPalette::COL_INK, Color::hex(0x050505, 1.0));
        assert_eq!(CatPalette::COL_STICKER, Color::hex(0xF6F6F3, 1.0));
        assert_eq!(CatPalette::COL_AMBER, Color::hex(0xEAB73C, 1.0));
        assert_eq!(CatPalette::COL_GREY, Color::hex(0x8D8D8D, 1.0));

        check_palette(
            CatCoat::Black,
            0x050505,
            0x414141,
            0xEAB73C,
            0xEAB73C,
            None,
            None,
            0xA32A38,
            0xF6F6F3,
            (255.0, 255.0, 255.0),
            (62.0, 62.0, 62.0),
        );
        check_palette(
            CatCoat::Orange,
            0xEE8E35,
            0xB4520F,
            0xFFF3D6,
            0x4A1F06,
            Some(0x1D0D04),
            Some(0xC55F14),
            0x6B1420,
            0xF6F6F3,
            (255.0, 255.0, 255.0),
            (190.0, 92.0, 20.0),
        );
        check_palette(
            CatCoat::Tuxedo,
            0x101116,
            0x4D505C,
            0xEAB73C,
            0xEAB73C,
            None,
            None,
            0xA32A38,
            0xF6F6F3,
            (255.0, 255.0, 255.0),
            (72.0, 74.0, 84.0),
        );
        check_palette(
            CatCoat::White,
            0xF7F5F0,
            0xCBC7BE,
            0x285B8E,
            0x3D3A35,
            Some(0x162E47),
            None,
            0xB84A5A,
            0xDCDAD4,
            (70.0, 70.0, 74.0),
            (205.0, 202.0, 196.0),
        );
        check_palette(
            CatCoat::Gray,
            0x888D96,
            0x5E636C,
            0xFAF6E6,
            0x2A2D33,
            Some(0x1B1E22),
            Some(0x4E535E),
            0x8F2D3A,
            0xF6F6F3,
            (255.0, 255.0, 255.0),
            (92.0, 96.0, 106.0),
        );
    }

    #[test]
    fn render_options_match_swift_defaults() {
        let options = RenderOptions::default();
        assert_eq!(options.coat, CatCoat::Black);
        assert!(!options.show_bones);
        assert!(options.show_shadow);
        assert!(!options.show_platform);
        assert_eq!(options.platform_active_direction, None);
        assert_eq!(options.sticker_outline_scale, 1.0);
    }

    #[test]
    fn marching_squares_produces_closed_smoothable_loops() {
        let mut workspace = RigWorkspace::new();
        workspace.grid_w = 17;
        workspace.grid_h = 17;
        workspace.grid_x0 = -8.0;
        workspace.grid_y0 = -8.0;
        workspace.grid_step = 1.0;
        workspace.grid_cap = 17 * 17;
        workspace.merged_sdf = Vec::with_capacity(17 * 17);
        for row in 0..17 {
            for col in 0..17 {
                let x = col as f64 - 8.0;
                let y = row as f64 - 8.0;
                workspace.merged_sdf.push((x * x + y * y).sqrt() as f32 - 5.0);
            }
        }
        workspace.ms_next = vec![-1; 17 * 17 * 2];

        let loops = workspace.marching_squares(GridSource::Merged, 0.0, 0, None);
        assert_eq!(loops.len(), 1);
        let contour = &loops[0];
        assert!(contour.len() >= 12);
        assert_eq!(contour.len() % 2, 0);
        // The tracer returns to the starting edge; the final and first vertices are
        // neighboring edge intersections, and make_smooth_contour_path closes the loop.
        let n = contour.len();
        let closure_distance = (contour[0] - contour[n - 2])
            .hypot(contour[1] - contour[n - 1]);
        assert!(closure_distance <= 2.0);
        assert!(make_smooth_contour_path(&loops).build().is_some());

        let smoothed = workspace.marching_squares(GridSource::Merged, 0.0, 2, None);
        assert_eq!(smoothed.len(), 1);
        assert!(smoothed[0].iter().all(|v| v.is_finite()));
    }

    #[test]
    fn full_draw_with_caller_y_up_flip_rasterizes_without_panicking() {
        let width = 192;
        let height = 192;
        let mut canvas = CatCanvas::new(width, height);
        let mut pose = CatPose::neutral_standing();
        pose.mouth.open = 0.75;
        pose.spinner.alpha = 0.65;
        pose.spinner.phase = 0.37;
        pose.eyes.happy = 0.15;
        pose.fx = CatFXState {
            zzz: 1.0,
            hearts: 1.0,
            stars: 1.0,
            impact_l: 1.0,
            impact_r: 1.0,
            purr: 1.0,
            meow: 1.0,
            loud: 1.0,
            boil: 0.2,
            phase: 0.3,
        };
        let options = RenderOptions::new(
            CatCoat::Orange,
            true,
            true,
            true,
            Some(4),
            1.0,
        );

        // Exact caller contract documented on draw(): establish Y-up, then restore.
        canvas.save();
        canvas.translate(0.0, height as f64);
        canvas.scale(1.0, -1.0);
        draw(
            &mut canvas,
            Rect::new(0.0, 0.0, width as f64, height as f64),
            &pose,
            0.0,
            90.0,
            &options,
        );
        canvas.restore();

        let non_transparent = canvas
            .pixmap()
            .data()
            .chunks_exact(4)
            .filter(|pixel| pixel[3] != 0)
            .count();
        assert!(non_transparent > 32);
        assert!((canvas.transform_scale() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn high_density_draw_exercises_hi_resolution_branches() {
        let width = 256;
        let height = 256;
        let mut canvas = CatCanvas::new(width, height);
        let mut pose = CatPose::neutral_standing();
        pose.eyes.dizzy = 1.0;
        pose.mouth.open = 1.0;
        pose.spinner.alpha = 1.0;
        pose.spinner.phase = 0.61;
        let options = RenderOptions::new(
            CatCoat::Gray,
            true,
            true,
            false,
            None,
            1.0,
        );

        canvas.save();
        canvas.translate(0.0, height as f64);
        canvas.scale(1.0, -1.0);
        CatRenderer::draw(
            &mut canvas,
            Rect::new(0.0, 0.0, width as f64, height as f64),
            &pose,
            0.0,
            200.0, // rigScale > 3, selecting hi ellipsoids and dirStep = 1
            &options,
        );
        canvas.restore();

        assert!(canvas
            .pixmap()
            .data()
            .chunks_exact(4)
            .any(|pixel| pixel[3] != 0));
    }
}

