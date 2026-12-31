//! Applies tray-menu actions to the app state. Shared by both platform run loops.

use catcore::geom::Rect;
use catcore::types::{CatSoundCategory, CursorFollowMode};

use crate::app::App;
use crate::platform::TrayAction;

/// Applies one tray action. Returns `true` when the user requested quit.
pub fn apply_tray_action(app: &mut App, action: TrayAction, _work_area: Rect) -> bool {
    match action {
        TrayAction::TogglePause => {
            app.settings.is_enabled = !app.settings.is_enabled;
            app.settings.mark_changed();
        }
        TrayAction::Quit => return true,
        TrayAction::SetCoat(coat) => {
            app.settings.coat = coat;
            app.settings.mark_changed();
        }
        TrayAction::SetFollowMode(mode) => {
            app.settings.set_follow_mode(mode);
        }
        TrayAction::SetPointerDotStyle(style) => {
            app.settings.pointer_dot_style = style;
            app.settings.mark_changed();
        }
        TrayAction::ToggleMasterSound => {
            app.settings.sound_enabled = !app.settings.sound_enabled;
            app.settings.mark_changed();
        }
        TrayAction::ToggleSoundCategory(category) => {
            match category {
                CatSoundCategory::Click => {
                    app.settings.click_sound_enabled = !app.settings.click_sound_enabled
                }
                CatSoundCategory::Scroll => {
                    app.settings.scroll_sound_enabled = !app.settings.scroll_sound_enabled
                }
                CatSoundCategory::Meow => {
                    app.settings.meow_sound_enabled = !app.settings.meow_sound_enabled
                }
                CatSoundCategory::Shake => {
                    app.settings.shake_sound_enabled = !app.settings.shake_sound_enabled
                }
                CatSoundCategory::Sleep => {
                    app.settings.sleep_sound_enabled = !app.settings.sleep_sound_enabled
                }
            }
            app.settings.mark_changed();
        }
        TrayAction::TriggerClip(clip) => {
            app.trigger_manual_clip(clip);
        }
        TrayAction::TriggerCornerActivity(kind) => {
            if !app.settings.is_enabled {
                app.settings.is_enabled = true;
                app.settings.mark_changed();
            }
            if app.settings.follow_mode != CursorFollowMode::CornerRest {
                app.settings.set_follow_mode(CursorFollowMode::CornerRest);
            }
            app.state_machine.trigger_corner_activity(kind);
        }
        TrayAction::OpenInspector => {
            // The macOS Mechanism Inspector window has no cross-platform port yet.
            // Platform run loops may log or ignore this action.
            eprintln!("catcursor: mechanism inspector is not yet available on this platform");
        }
    }
    false
}
