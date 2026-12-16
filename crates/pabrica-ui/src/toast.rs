//! In-app toasts and the notification feed. Owned by stream S10.
//!
//! The engine raises notifications; this file only shows them. A toast button runs the
//! notification's own `Command`, so it does exactly what the matching board action does.

use std::rc::Rc;

use gpui::{
    App, AppContext, Context, ElementId, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    div, px,
};
use gpui_component::{
    ActiveTheme, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    notification::{Notification as Toast, NotificationType},
    v_flex,
};
use pabrica_core::{
    Command, EngineHandle, EntityRef, Level, Notification, NotificationId, NotificationKind, Reply,
};

use crate::keymap::{DismissSelected, OpenSelected, SelectNext, SelectPrev};

/// Opens an entity in the app; the shell supplies it.
pub type OpenFn = Rc<dyn Fn(EntityRef, &mut Window, &mut App)>;

struct NotificationToast;

/// The toast style for a notification.
pub fn toast_type(n: &Notification) -> NotificationType {
    match (n.level, n.kind) {
        (
            _,
            NotificationKind::MergeReady
            | NotificationKind::RowClosed
            | NotificationKind::ClaudeAnswered,
        ) => NotificationType::Success,
        (Level::Warning, _) => NotificationType::Warning,
        (Level::Action, NotificationKind::AgentFailed) => NotificationType::Error,
        (Level::Action, _) => NotificationType::Warning,
        (Level::Info, _) => NotificationType::Info,
    }
}

/// Action and Warning toasts stay until dismissed; Info fades.
pub fn autohides(n: &Notification) -> bool {
    n.level == Level::Info
}

/// Buttons a toast shows: the notification's own actions, plus Open when it has a target and
/// no action already opens it.
pub fn buttons(n: &Notification) -> Vec<ToastButton> {
    let mut out: Vec<ToastButton> = n
        .actions
        .iter()
        .map(|a| {
            if a.label.eq_ignore_ascii_case("open") {
                ToastButton::Open
            } else {
                ToastButton::Run(a.label.clone(), Box::new(a.command.clone()))
            }
        })
        .collect();
    if n.target.is_some() && !out.iter().any(|b| matches!(b, ToastButton::Open)) {
        out.insert(0, ToastButton::Open);
    }
    if n.target.is_none() {
        out.retain(|b| !matches!(b, ToastButton::Open));
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub enum ToastButton {
    Open,
    Run(String, Box<Command>),
}

/// Shows `n` as an in-app toast, bottom right.
pub fn show(
    n: &Notification,
    engine: &EngineHandle,
    open: OpenFn,
    window: &mut Window,
    cx: &mut App,
) {
    let id = n.id.clone();
    let body: SharedString = n.body.clone().into();
    let target = n.target.clone();
    let buttons = buttons(n);
    let engine = engine.clone();
    let toast = Toast::new()
        .id1::<NotificationToast>(ElementId::Name(id.0.clone().into()))
        .title(n.title.clone())
        .with_type(toast_type(n))
        .autohide(autohides(n))
        .content(move |toast, _, cx| {
            let mut row = h_flex().gap_2().mt_2();
            for (i, b) in buttons.iter().enumerate() {
                let (label, primary) = match b {
                    ToastButton::Open => ("Open".to_owned(), i == 0),
                    ToastButton::Run(l, _) => (l.clone(), i == 0),
                };
                let b = b.clone();
                let (engine, id, target, open) =
                    (engine.clone(), id.clone(), target.clone(), open.clone());
                let toast_entity = cx.entity().downgrade();
                let button = Button::new(ElementId::Name(format!("toast-{i}").into()))
                    .label(label)
                    .small()
                    .on_click(move |_, window, cx| {
                        mark_read(&engine, id.clone(), cx);
                        match &b {
                            ToastButton::Open => {
                                if let Some(t) = target.clone() {
                                    open(t, window, cx);
                                }
                            }
                            ToastButton::Run(_, command) => run(&engine, (**command).clone(), cx),
                        }
                        let _ = toast_entity.update(cx, |t, cx| t.dismiss(window, cx));
                    });
                row = row.child(if primary {
                    button.primary()
                } else {
                    button.ghost()
                });
            }
            let _ = toast;
            v_flex()
                .gap_1()
                .when_some_text(&body, cx)
                .child(row)
                .into_any_element()
        });
    window.push_notification(toast, cx);
}

trait BodyText {
    fn when_some_text(self, body: &SharedString, cx: &App) -> Self;
}

impl BodyText for gpui::Div {
    fn when_some_text(self, body: &SharedString, cx: &App) -> Self {
        if body.is_empty() {
            self
        } else {
            self.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(body.clone()),
            )
        }
    }
}

fn mark_read(engine: &EngineHandle, id: NotificationId, cx: &mut App) {
    run(engine, Command::NotificationRead { ids: vec![id] }, cx);
}

fn run(engine: &EngineHandle, command: Command, cx: &mut App) {
    let engine = engine.clone();
    cx.background_spawn(async move {
        if let Err(e) = engine.call(command).await {
            eprintln!("pabrica: toast action failed: {e}");
        }
    })
    .detach();
}

pub enum FeedEvent {
    Open(EntityRef),
}

/// The notification feed: newest first, unread in bold. Enter opens, x dismisses.
pub struct Feed {
    engine: EngineHandle,
    items: Vec<Notification>,
    cursor: usize,
    focus: FocusHandle,
}

impl EventEmitter<FeedEvent> for Feed {}

impl Focusable for Feed {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Feed {
    pub fn new(engine: EngineHandle, cx: &mut Context<Self>) -> Self {
        Self {
            engine,
            items: Vec::new(),
            cursor: 0,
            focus: cx.focus_handle(),
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        cx.spawn(async move |this, cx| {
            let r = engine
                .call(Command::NotificationList {
                    unread_only: false,
                    limit: 200,
                })
                .await;
            let _ = this.update(cx, |f, cx| {
                if let Ok(Reply::Notifications(mut n)) = r {
                    n.retain(|n| n.resolved_at.is_none());
                    n.sort_by_key(|n| std::cmp::Reverse(n.created_at));
                    f.items = n;
                    f.cursor = f.cursor.min(f.items.len().saturating_sub(1));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn open(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(n) = self.items.get_mut(ix) else {
            return;
        };
        mark_read(&self.engine, n.id.clone(), cx);
        n.read_at = Some(chrono::Utc::now());
        if let Some(t) = n.target.clone() {
            cx.emit(FeedEvent::Open(t));
        }
        cx.notify();
    }

    fn dismiss(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix >= self.items.len() {
            return;
        }
        let n = self.items.remove(ix);
        run(&self.engine, Command::NotificationDismiss { id: n.id }, cx);
        self.cursor = self.cursor.min(self.items.len().saturating_sub(1));
        cx.notify();
    }

    fn mark_all_read(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<NotificationId> = self
            .items
            .iter()
            .filter(|n| n.read_at.is_none())
            .map(|n| n.id.clone())
            .collect();
        if ids.is_empty() {
            return;
        }
        run(&self.engine, Command::NotificationRead { ids }, cx);
        let now = chrono::Utc::now();
        for n in &mut self.items {
            n.read_at.get_or_insert(now);
        }
        cx.notify();
    }
}

impl Render for Feed {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let mut list = v_flex().gap_1();
        if self.items.is_empty() {
            list = list.child(
                div()
                    .p_3()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("No notifications"),
            );
        }
        for (i, n) in self.items.iter().enumerate() {
            let selected = i == self.cursor;
            let title = div().child(n.title.clone());
            let title = if n.read_at.is_none() {
                title.font_weight(gpui::FontWeight::BOLD)
            } else {
                title
            };
            list = list.child(
                v_flex()
                    .id(("feed", i))
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .when_selected(selected, theme.list_active)
                    .hover(|s| s.bg(theme.list_hover))
                    .on_click(cx.listener(move |f, _, _, cx| {
                        f.cursor = i;
                        f.open(i, cx);
                    }))
                    .child(title)
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "{}  {}",
                                n.created_at
                                    .with_timezone(&chrono::Local)
                                    .format("%a %H:%M"),
                                n.body
                            )),
                    ),
            );
        }
        v_flex()
            .track_focus(&self.focus)
            .key_context("Feed")
            .on_action(cx.listener(|f, _: &SelectPrev, _, cx| {
                f.cursor = f.cursor.saturating_sub(1);
                cx.notify();
            }))
            .on_action(cx.listener(|f, _: &SelectNext, _, cx| {
                f.cursor = (f.cursor + 1).min(f.items.len().saturating_sub(1));
                cx.notify();
            }))
            .on_action(cx.listener(|f, _: &OpenSelected, _, cx| f.open(f.cursor, cx)))
            .on_action(cx.listener(|f, _: &DismissSelected, _, cx| f.dismiss(f.cursor, cx)))
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .px_3()
                    .pt_3()
                    .child(div().text_lg().child("Notifications"))
                    .child(
                        Button::new("feed-read-all")
                            .label("Mark all read")
                            .small()
                            .ghost()
                            .on_click(cx.listener(|f, _, _, cx| f.mark_all_read(cx))),
                    ),
            )
            .child(
                div()
                    .id("feed-list")
                    .flex_1()
                    .overflow_y_scroll()
                    .px_2()
                    .min_h(px(0.0))
                    .child(list),
            )
    }
}

trait Selected {
    fn when_selected(self, selected: bool, bg: gpui::Hsla) -> Self;
}

impl<T: Styled> Selected for T {
    fn when_selected(self, selected: bool, bg: gpui::Hsla) -> Self {
        if selected { self.bg(bg) } else { self }
    }
}

#[cfg(test)]
mod tests {
    use pabrica_core::{NotificationAction, RowId};

    use super::*;

    fn note(kind: NotificationKind, actions: Vec<NotificationAction>) -> Notification {
        Notification {
            id: NotificationId::from("n1"),
            kind,
            level: kind.default_level(),
            title: "Ready to merge: fix-login #482".into(),
            body: String::new(),
            target: Some(EntityRef::Row(RowId::from("r1"))),
            actions,
            dedupe_key: "k".into(),
            created_at: chrono::Utc::now(),
            read_at: None,
            resolved_at: None,
        }
    }

    #[test]
    fn levels_decide_style_and_fading() {
        let merge = note(NotificationKind::MergeReady, vec![]);
        assert!(matches!(toast_type(&merge), NotificationType::Success));
        assert!(!autohides(&merge));
        let info = note(NotificationKind::WorkItemChanged, vec![]);
        assert!(autohides(&info));
        let failed = note(NotificationKind::AgentFailed, vec![]);
        assert!(matches!(toast_type(&failed), NotificationType::Warning));
        assert!(!autohides(&failed));
    }

    #[test]
    fn open_is_added_once_and_only_with_a_target() {
        let merge = Command::OrchestratorPause;
        let n = note(
            NotificationKind::MergeReady,
            vec![
                NotificationAction {
                    label: "Merge".into(),
                    command: merge.clone(),
                },
                NotificationAction {
                    label: "Open".into(),
                    command: Command::AppFocus,
                },
            ],
        );
        let b = buttons(&n);
        assert_eq!(
            b,
            vec![
                ToastButton::Run("Merge".into(), Box::new(merge)),
                ToastButton::Open
            ]
        );
        let mut plain = note(NotificationKind::Custom, vec![]);
        assert_eq!(buttons(&plain), vec![ToastButton::Open]);
        plain.target = None;
        assert!(buttons(&plain).is_empty());
    }
}
