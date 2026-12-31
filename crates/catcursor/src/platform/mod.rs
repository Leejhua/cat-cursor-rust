//! Platform layer interface. Each OS implements this trait (Windows: `platform::windows`,
//! Linux/KDE Wayland: `platform::linux`) and the binary's main loop drives it together
//! with [`crate::app::App`].
//!
//! All positions crossing this boundary are catcore **logical coordinates** (Cocoa style:
//! origin bottom-left of the primary display, Y axis up). Implementations convert to/from
//! their physical OS coordinate spaces internally (see each module's `coords` code).

use catcore::types::{CatClip, CatCoat, CatSoundCategory, CursorFollowMode, PointerDotStyle};

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "windows")]
pub mod windows;

/// Actions emitted by the tray menu (both platforms share this enum; the run loop
/// applies them to `App`/`AppSettings`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrayAction {
    TogglePause,
    Quit,
    SetCoat(CatCoat),
    SetFollowMode(CursorFollowMode),
    SetPointerDotStyle(PointerDotStyle),
    ToggleSoundCategory(CatSoundCategory),
    ToggleMasterSound,
    TriggerClip(CatClip),
    TriggerCornerActivity(catcore::corner_play::CornerActivityKind),
    /// Open the mechanism inspector window (may be unimplemented on some platforms).
    OpenInspector,
}

