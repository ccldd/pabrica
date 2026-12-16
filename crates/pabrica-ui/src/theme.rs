//! Maps a pabrica theme onto gpui-component's and holds the extra pabrica colours.
//! Owned by stream S10.
//!
//! Until `apply_theme` exists, status colours come from gpui-component's base theme.

use gpui::{App, Hsla};
use gpui_component::ActiveTheme;
use pabrica_core::TaskStatus;

/// The colour of a task status. Blocked is the red for "needs you".
pub fn status_color(status: TaskStatus, cx: &App) -> Hsla {
    let t = cx.theme();
    match status {
        TaskStatus::Waiting => t.muted_foreground,
        TaskStatus::InProgress => t.info,
        TaskStatus::Blocked => t.danger,
        TaskStatus::Closed => t.success,
    }
}
