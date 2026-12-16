//! App start-up: window, theme, keymap. Owned by stream S10.

use gpui::{App, AppContext, Bounds, TaskExt, WindowBounds, WindowOptions, px, size};
use gpui_component::Root;
use pabrica_core::EngineHandle;

use crate::{keymap, shell::Workspace};

/// Opens the main window and blocks until the app quits.
pub fn run(engine: EngineHandle) {
    gpui_platform::application().run(move |cx: &mut App| {
        gpui_component::init(cx);
        keymap::bind(cx);
        let bounds = Bounds::centered(None, size(px(1400.0), px(860.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                let workspace = cx.new(|cx| Workspace::new(engine, window, cx));
                cx.new(|cx| Root::new(workspace, window, cx))
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
