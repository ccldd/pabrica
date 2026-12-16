//! GPUI views for pabrica. See `docs/specs/board.md` and friends.

mod board;
mod shell;

use gpui::{App, AppContext, Bounds, KeyBinding, TaskExt, WindowBounds, WindowOptions, px, size};
use gpui_component::Root;
use pabrica_core::Board;

pub use shell::{Page, Workspace};

gpui::actions!(
    pabrica,
    [ShowBoard, ShowTodo, ShowHistory, ShowSettings, Quit]
);

fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-1", ShowBoard, None),
        KeyBinding::new("ctrl-2", ShowTodo, None),
        KeyBinding::new("ctrl-3", ShowHistory, None),
        KeyBinding::new("ctrl-4", ShowSettings, None),
        KeyBinding::new("ctrl-q", Quit, None),
    ]);
    cx.on_action(|_: &Quit, cx| cx.quit());
}

/// Opens the main window and blocks until the app quits.
pub fn run(board: Board) {
    gpui_platform::application().run(move |cx: &mut App| {
        gpui_component::init(cx);
        bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(1400.0), px(860.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                let workspace = cx.new(|cx| Workspace::new(board, window, cx));
                cx.new(|cx| Root::new(workspace, window, cx))
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}
