// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! # catcore
//!
//! Platform-independent core of the Cat Cursor desktop companion.
//!
//! This crate is a faithful 1:1 Rust port of the Swift `CatCursorCore` module from
//! <https://github.com/wxwxOk/cat-cursor> (macOS original). It contains:
//!
//! - the procedural 3D cat pose model ([`pose`]) and analytic IK skeleton ([`skeleton`]),
//! - the 17 procedural animation clips ([`animations`]),
//! - the desktop behavior state machine ([`state_machine`]),
//! - the SDF metaball + marching-squares sticker renderer ([`renderer`]) drawing into
//!   the tiny-skia backed [`canvas::CatCanvas`],
//! - settings ([`settings`]) and localization ([`localization`]),
//! - typing-avoidance ([`typing_avoidance`]) and corner-play ([`corner_play`]) geometry.
//!
//! ## Coordinate policy
//!
//! All screen-space geometry in this crate uses **Cocoa-style logical coordinates**:
//! origin at the bottom-left of the primary display, **Y axis pointing up** — exactly
//! like the Swift original. Physical OS coordinates (Y-down on Windows/Wayland) are
//! converted at the platform-layer boundary in the `catcursor` binary crate, never here.
//!
//! Rendering device pixels (see [`canvas`]) are Y-down, like tiny-skia; the application
//! layer establishes a Y-up user space (translate + scale(1,-1)) before calling
//! [`renderer::draw`], exactly like the AppKit view context in the Swift original.

pub mod animations;
pub mod canvas;
pub mod corner_play;
pub mod geom;
pub mod localization;
pub mod pose;
pub mod renderer;
pub mod settings;
pub mod skeleton;
pub mod state_machine;
pub mod typing_avoidance;
pub mod types;

pub use geom::{Point, Rect, Size};
pub use pose::CatPose;
pub use types::*;
