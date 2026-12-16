//! Actions and the one table of default shortcuts. Owned by stream S10.
//!
//! Every binding lives in [`SHORTCUTS`], so the key-hint overlay, the sidebar hints and the
//! palette's command list all read the same table. A `keymap` section in config can override
//! it later by action name.

use std::rc::Rc;

use gpui::{Action, App, KeyBinding, KeyBindingContextPredicate};

gpui::actions!(
    pabrica,
    [
        ShowBoard,
        ShowTodo,
        ShowHistory,
        ShowSettings,
        OpenPalette,
        ToggleKeyHints,
        ToggleSidebar,
        FocusSidebar,
        AskClaude,
        GoBack,
        GoForward,
        OpenFeed,
        ToggleQueue,
        Dismiss,
        Quit,
    ]
);

gpui::actions!(
    list,
    [
        SelectPrev,
        SelectNext,
        OpenSelected,
        TogglePin,
        DismissSelected
    ]
);

/// Key context of the app shell.
pub const WORKSPACE: &str = "Workspace";
/// Key context of the sidebar when it has focus.
pub const SIDEBAR: &str = "Sidebar";
/// Key context of the notification feed.
pub const FEED: &str = "Feed";

/// One default shortcut.
pub struct Shortcut {
    /// GPUI keystroke syntax, e.g. `ctrl-shift-n`.
    pub keys: &'static str,
    /// GPUI key context predicate; `None` means anywhere.
    pub context: Option<&'static str>,
    pub action: fn() -> Box<dyn Action>,
    pub group: &'static str,
    pub help: &'static str,
    /// Listed in the palette as a command.
    pub command: bool,
}

const fn s(
    keys: &'static str,
    context: Option<&'static str>,
    action: fn() -> Box<dyn Action>,
    group: &'static str,
    help: &'static str,
    command: bool,
) -> Shortcut {
    Shortcut {
        keys,
        context,
        action,
        group,
        help,
        command,
    }
}

pub const PAGES: &str = "Pages";
pub const NAV: &str = "Navigation";
pub const TOOLS: &str = "Tools";
pub const SIDEBAR_GROUP: &str = "Sidebar";
pub const FEED_GROUP: &str = "Notifications";

/// The default shortcuts, in the order the key-hint overlay lists them.
pub static SHORTCUTS: &[Shortcut] = &[
    s(
        "ctrl-1",
        None,
        || Box::new(ShowBoard),
        PAGES,
        "Go to Board",
        true,
    ),
    s(
        "ctrl-2",
        None,
        || Box::new(ShowTodo),
        PAGES,
        "Go to Todo",
        true,
    ),
    s(
        "ctrl-3",
        None,
        || Box::new(ShowHistory),
        PAGES,
        "Go to History",
        true,
    ),
    s(
        "ctrl-4",
        None,
        || Box::new(ShowSettings),
        PAGES,
        "Go to Settings",
        true,
    ),
    s("alt-left", None, || Box::new(GoBack), NAV, "Back", true),
    s(
        "alt-right",
        None,
        || Box::new(GoForward),
        NAV,
        "Forward",
        true,
    ),
    s(
        "ctrl-0",
        None,
        || Box::new(FocusSidebar),
        NAV,
        "Focus the sidebar",
        true,
    ),
    s(
        "ctrl-b",
        None,
        || Box::new(ToggleSidebar),
        NAV,
        "Collapse or expand the sidebar",
        true,
    ),
    s(
        "ctrl-k",
        None,
        || Box::new(OpenPalette),
        TOOLS,
        "Search and commands",
        false,
    ),
    s(
        "ctrl-j",
        None,
        || Box::new(AskClaude),
        TOOLS,
        "Ask Claude",
        true,
    ),
    s(
        "ctrl-shift-n",
        None,
        || Box::new(OpenFeed),
        TOOLS,
        "Notifications",
        true,
    ),
    s(
        "ctrl-shift-p",
        None,
        || Box::new(ToggleQueue),
        TOOLS,
        "Pause or resume the agent queue",
        true,
    ),
    s(
        "?",
        Some("!Input"),
        || Box::new(ToggleKeyHints),
        TOOLS,
        "Keyboard shortcuts",
        true,
    ),
    s(
        "escape",
        Some(WORKSPACE),
        || Box::new(Dismiss),
        TOOLS,
        "Close the open panel",
        false,
    ),
    s(
        "ctrl-q",
        None,
        || Box::new(Quit),
        TOOLS,
        "Quit pabrica",
        true,
    ),
    s(
        "up",
        Some(SIDEBAR),
        || Box::new(SelectPrev),
        SIDEBAR_GROUP,
        "Previous item",
        false,
    ),
    s(
        "down",
        Some(SIDEBAR),
        || Box::new(SelectNext),
        SIDEBAR_GROUP,
        "Next item",
        false,
    ),
    s(
        "enter",
        Some(SIDEBAR),
        || Box::new(OpenSelected),
        SIDEBAR_GROUP,
        "Open item",
        false,
    ),
    s(
        "p",
        Some(SIDEBAR),
        || Box::new(TogglePin),
        SIDEBAR_GROUP,
        "Pin or unpin a recent item",
        false,
    ),
    s(
        "up",
        Some(FEED),
        || Box::new(SelectPrev),
        FEED_GROUP,
        "Previous notification",
        false,
    ),
    s(
        "down",
        Some(FEED),
        || Box::new(SelectNext),
        FEED_GROUP,
        "Next notification",
        false,
    ),
    s(
        "enter",
        Some(FEED),
        || Box::new(OpenSelected),
        FEED_GROUP,
        "Open and mark read",
        false,
    ),
    s(
        "x",
        Some(FEED),
        || Box::new(DismissSelected),
        FEED_GROUP,
        "Dismiss",
        false,
    ),
];

/// Registers every shortcut in [`SHORTCUTS`] and the app-level actions.
pub fn bind(cx: &mut App) {
    let bindings: Vec<KeyBinding> = SHORTCUTS
        .iter()
        .filter_map(|s| {
            let predicate = match s.context {
                Some(c) => Some(Rc::new(KeyBindingContextPredicate::parse(c).ok()?)),
                None => None,
            };
            KeyBinding::load(s.keys, (s.action)(), predicate, false, None, cx).ok()
        })
        .collect();
    cx.bind_keys(bindings);
    cx.on_action(|_: &Quit, cx| cx.quit());
}

/// The first shortcut bound to `action`.
pub fn shortcut_for(action: &dyn Action) -> Option<&'static Shortcut> {
    SHORTCUTS.iter().find(|s| (s.action)().partial_eq(action))
}

/// Keys as people write them: `ctrl-shift-n` becomes `Ctrl+Shift+N`.
pub fn display_keys(keys: &str) -> String {
    if keys.len() == 1 {
        return keys.to_uppercase();
    }
    keys.split('-')
        .map(|part| match part {
            "ctrl" => "Ctrl".to_owned(),
            "alt" => "Alt".to_owned(),
            "shift" => "Shift".to_owned(),
            "cmd" | "platform" => "Cmd".to_owned(),
            "escape" => "Esc".to_owned(),
            p if p.len() == 1 => p.to_uppercase(),
            p => {
                let mut c = p.chars();
                c.next()
                    .map(|f| f.to_uppercase().chain(c).collect())
                    .unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use gpui::Keystroke;

    use super::*;

    #[test]
    fn every_shortcut_parses() {
        for s in SHORTCUTS {
            Keystroke::parse(s.keys).unwrap_or_else(|_| panic!("bad keys {}", s.keys));
            if let Some(c) = s.context {
                KeyBindingContextPredicate::parse(c).unwrap_or_else(|_| panic!("bad context {c}"));
            }
        }
    }

    #[test]
    fn no_key_is_bound_twice_in_one_context() {
        let mut seen = HashSet::new();
        for s in SHORTCUTS {
            assert!(seen.insert((s.keys, s.context)), "{} bound twice", s.keys);
        }
    }

    #[test]
    fn each_command_has_one_default() {
        let mut seen = HashSet::new();
        for s in SHORTCUTS.iter().filter(|s| s.command) {
            assert!(seen.insert((s.action)().name()), "{} twice", s.help);
        }
    }

    #[test]
    fn every_page_has_a_shortcut() {
        for a in [
            Box::new(ShowBoard) as Box<dyn Action>,
            Box::new(ShowTodo),
            Box::new(ShowHistory),
            Box::new(ShowSettings),
            Box::new(OpenPalette),
            Box::new(AskClaude),
        ] {
            assert!(shortcut_for(a.as_ref()).is_some(), "{}", a.name());
        }
        assert_eq!(shortcut_for(&ShowTodo).map(|s| s.keys), Some("ctrl-2"));
    }

    #[test]
    fn keys_display_like_people_write_them() {
        assert_eq!(display_keys("ctrl-shift-n"), "Ctrl+Shift+N");
        assert_eq!(display_keys("alt-left"), "Alt+Left");
        assert_eq!(display_keys("?"), "?");
        assert_eq!(display_keys("escape"), "Esc");
        assert_eq!(display_keys("ctrl-1"), "Ctrl+1");
    }
}
