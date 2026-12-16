//! Actions and default shortcuts; `keymap` in config overrides them. Owned by stream S10.

use gpui::{App, KeyBinding};

gpui::actions!(
    pabrica,
    [ShowBoard, ShowTodo, ShowHistory, ShowSettings, Quit]
);

pub fn bind(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-1", ShowBoard, None),
        KeyBinding::new("ctrl-2", ShowTodo, None),
        KeyBinding::new("ctrl-3", ShowHistory, None),
        KeyBinding::new("ctrl-4", ShowSettings, None),
        KeyBinding::new("ctrl-q", Quit, None),
    ]);
    cx.on_action(|_: &Quit, cx| cx.quit());
}
