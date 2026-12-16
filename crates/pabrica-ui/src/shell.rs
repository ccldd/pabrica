//! The app shell: sidebar, top bar, current page, overlays and the chat slot. Owned by S10.
//!
//! The shell is the one place that routes: every page change, entity open, palette choice and
//! shortcut ends in `Workspace::go` or `Workspace::run_action`.

use std::rc::Rc;

use gpui::{
    Action, AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, Styled, Subscription, Task, Window, div, px,
};
use gpui_component::{
    ActiveTheme, IconName, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    h_flex,
    kbd::Kbd,
    v_flex,
};
use pabrica_core::{
    Appearance, Command, EngineHandle, EntityRef, Event, Page, Route, ScreenContext, Topic, Topics,
};

use crate::board::BoardView;
use crate::keymap::{
    self, AskClaude, Dismiss, FocusSidebar, GoBack, GoForward, OpenFeed, OpenPalette, Quit,
    SHORTCUTS, ShowBoard, ShowHistory, ShowSettings, ShowTodo, ToggleKeyHints, ToggleQueue,
    ToggleSidebar, display_keys,
};
use crate::palette::{Palette, PaletteEvent, Run, kind_label};
use crate::sidebar::{Sidebar, SidebarEvent};
use crate::theme::{apply_theme, builtin};
use crate::toast::{self, Feed, FeedEvent};

/// In-memory back/forward stack for this run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NavStack {
    entries: Vec<Route>,
    cursor: usize,
}

impl NavStack {
    /// Adds `route` after the current one, dropping anything forward of it.
    pub fn push(&mut self, route: Route) {
        if self.entries.get(self.cursor) == Some(&route) {
            return;
        }
        if !self.entries.is_empty() {
            self.entries.truncate(self.cursor + 1);
        }
        self.entries.push(route);
        self.cursor = self.entries.len() - 1;
    }

    pub fn back(&mut self) -> Option<&Route> {
        self.cursor = self.cursor.checked_sub(1)?;
        self.entries.get(self.cursor)
    }

    pub fn forward(&mut self) -> Option<&Route> {
        if self.cursor + 1 >= self.entries.len() {
            return None;
        }
        self.cursor += 1;
        self.entries.get(self.cursor)
    }
}

/// The page a route shows.
pub fn page_of(route: &Route) -> Page {
    match route {
        Route::Board => Page::Board,
        Route::Todo | Route::Entity(EntityRef::Todo(_)) => Page::Todo,
        Route::History => Page::History,
        Route::Settings(_) => Page::Settings,
        Route::Entity(_) => Page::Board,
    }
}

/// What Ask Claude sees: the page and the open item.
pub fn screen_context(page: Page, open: Option<&EntityRef>) -> ScreenContext {
    let mut ctx = ScreenContext::page_only(page);
    if let Some(e) = open {
        ctx.focus = Some(e.clone());
        ctx.summary = format!("{}, {} {}", page.label(), kind_label(e), e.key());
    }
    ctx
}

pub struct Workspace {
    engine: EngineHandle,
    page: Page,
    open: Option<EntityRef>,
    nav: NavStack,
    sidebar: Entity<Sidebar>,
    board: Entity<BoardView>,
    palette: Entity<Palette>,
    feed: Entity<Feed>,
    feed_open: bool,
    /// The chat slot S13 fills; holds the screen captured when it opened.
    chat: Option<ScreenContext>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
    _events: Task<()>,
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Workspace {
    pub fn new(engine: EngineHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let board = cx.new(|cx| BoardView::new(engine.clone(), cx));
        let sidebar = cx.new(|cx| Sidebar::new(engine.clone(), cx));
        let palette = cx.new(|cx| Palette::new(engine.clone(), window, cx));
        let feed = cx.new(|cx| Feed::new(engine.clone(), cx));
        let subs = vec![
            cx.subscribe_in(
                &sidebar,
                window,
                |this, _, ev: &SidebarEvent, window, cx| match ev {
                    SidebarEvent::Go(r) => this.go(r.clone(), window, cx),
                    SidebarEvent::AskClaude => this.run_action(&AskClaude, window, cx),
                    SidebarEvent::Search => this.run_action(&OpenPalette, window, cx),
                    SidebarEvent::Feed => this.run_action(&OpenFeed, window, cx),
                },
            ),
            cx.subscribe_in(
                &palette,
                window,
                |this, _, ev: &PaletteEvent, window, cx| {
                    window.close_dialog(cx);
                    match ev {
                        PaletteEvent::Go(r) => this.go(r.clone(), window, cx),
                        PaletteEvent::Run(Run::Action(a)) => {
                            this.run_action(a().as_ref(), window, cx)
                        }
                        PaletteEvent::Run(Run::Theme(name)) => this.set_theme(name.clone(), cx),
                        PaletteEvent::Dismissed => {}
                    }
                },
            ),
            cx.subscribe_in(
                &feed,
                window,
                |this, _, ev: &FeedEvent, window, cx| match ev {
                    FeedEvent::Open(e) => this.go(Route::Entity(e.clone()), window, cx),
                },
            ),
        ];
        let events = engine.subscribe(Topics::of(&[
            Topic::Theme,
            Topic::Notifications,
            Topic::App,
        ]));
        let watch = cx.spawn_in(window, async move |this, cx| {
            while let Ok(ev) = events.recv_async().await {
                if this
                    .update_in(cx, |this, window, cx| this.on_event(ev, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut ws = Self {
            engine,
            page: Page::Board,
            open: None,
            nav: NavStack::default(),
            sidebar,
            board,
            palette,
            feed,
            feed_open: false,
            chat: None,
            focus,
            _subs: subs,
            _events: watch,
        };
        ws.nav.push(Route::Board);
        ws.load_theme(cx);
        ws.report_screen(cx);
        #[cfg(debug_assertions)]
        ws.run_demo(window, cx);
        ws
    }

    /// Goes to `route`, records it for back/forward and, for an entity, in history.
    pub fn go(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        self.nav.push(route.clone());
        self.show(route, window, cx);
    }

    fn show(&mut self, route: Route, _window: &mut Window, cx: &mut Context<Self>) {
        self.page = page_of(&route);
        self.open = match &route {
            Route::Entity(e) => {
                self.call(Command::HistoryRecord { target: e.clone() }, cx);
                Some(e.clone())
            }
            _ => None,
        };
        self.sidebar.update(cx, |s, cx| {
            s.page = self.page;
            cx.notify();
        });
        self.report_screen(cx);
        cx.notify();
    }

    /// The one handler behind every shell shortcut and palette command.
    pub fn run_action(&mut self, a: &dyn Action, window: &mut Window, cx: &mut Context<Self>) {
        let is = |b: &dyn Action| a.partial_eq(b);
        if is(&ShowBoard) {
            self.go(Route::Board, window, cx);
        } else if is(&ShowTodo) {
            self.go(Route::Todo, window, cx);
        } else if is(&ShowHistory) {
            self.go(Route::History, window, cx);
        } else if is(&ShowSettings) {
            self.go(Route::Settings(None), window, cx);
        } else if is(&GoBack) {
            if let Some(r) = self.nav.back().cloned() {
                self.show(r, window, cx);
            }
        } else if is(&GoForward) {
            if let Some(r) = self.nav.forward().cloned() {
                self.show(r, window, cx);
            }
        } else if is(&FocusSidebar) {
            self.sidebar.update(cx, |s, cx| s.focus_list(window, cx));
        } else if is(&ToggleSidebar) {
            self.sidebar.update(cx, |s, cx| {
                s.collapsed = !s.collapsed;
                cx.notify();
            });
        } else if is(&OpenPalette) {
            self.open_palette(window, cx);
        } else if is(&ToggleKeyHints) {
            self.toggle_key_hints(window, cx);
        } else if is(&AskClaude) {
            self.chat = match self.chat {
                Some(_) => None,
                None => Some(self.screen()),
            };
            cx.notify();
        } else if is(&OpenFeed) {
            self.feed_open = !self.feed_open;
            if self.feed_open {
                self.feed.update(cx, |f, cx| f.refresh(cx));
                window.focus(&self.feed.focus_handle(cx), cx);
            } else {
                window.focus(&self.focus, cx);
            }
            cx.notify();
        } else if is(&ToggleQueue) {
            self.sidebar.update(cx, |s, cx| s.toggle_queue(cx));
        } else if is(&Dismiss) {
            self.feed_open = false;
            self.chat = None;
            window.focus(&self.focus, cx);
            cx.notify();
        } else if is(&Quit) {
            cx.quit();
        }
    }

    /// Debug builds only: runs `PABRICA_UI_DEMO` steps at start-up, so screenshots can show
    /// overlays without injecting keys. Steps are comma separated action names, e.g.
    /// `pabrica::OpenPalette`, or `query:<text>` to type into the open palette.
    #[cfg(debug_assertions)]
    fn run_demo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(steps) = std::env::var("PABRICA_UI_DEMO") else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            for step in steps.split(',').map(str::trim) {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(600))
                    .await;
                let _ = this.update_in(cx, |ws, window, cx| match step.strip_prefix("query:") {
                    Some(q) => ws.palette.update(cx, |p, cx| p.type_query(q, window, cx)),
                    None => {
                        if let Ok(a) = cx.build_action(step, None) {
                            ws.run_action(a.as_ref(), window, cx);
                        }
                    }
                });
            }
        })
        .detach();
    }

    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            window.close_dialog(cx);
            return;
        }
        let palette = self.palette.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .w(px(680.0))
                .margin_top(px(90.0))
                .close_button(false)
                .p_0()
                .child(palette.clone())
        });
        self.palette.update(cx, |p, cx| p.open(window, cx));
    }

    fn toggle_key_hints(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            window.close_dialog(cx);
            return;
        }
        window.open_dialog(cx, |dialog, _, cx| {
            let muted = cx.theme().muted_foreground;
            let mut groups: Vec<&str> = SHORTCUTS.iter().map(|s| s.group).collect();
            groups.dedup();
            let mut cols = h_flex().gap_8().items_start();
            for g in groups {
                let mut col = v_flex()
                    .gap_1()
                    .w(px(260.0))
                    .child(div().pb_1().text_sm().text_color(muted).child(g));
                for s in SHORTCUTS.iter().filter(|s| s.group == g) {
                    col = col.child(
                        h_flex()
                            .justify_between()
                            .gap_4()
                            .text_sm()
                            .child(s.help)
                            .child(Kbd::label(display_keys(s.keys))),
                    );
                }
                cols = cols.child(col);
            }
            dialog
                .title("Keyboard shortcuts")
                .w(px(880.0))
                .child(cols.flex_wrap())
        });
    }

    fn on_event(&mut self, ev: Event, window: &mut Window, cx: &mut Context<Self>) {
        match ev {
            Event::ThemeChanged { theme } => apply_theme(&theme, cx),
            Event::Notified {
                notification,
                delivery,
            } => {
                if delivery.in_app {
                    let this = cx.entity().downgrade();
                    let open: toast::OpenFn = Rc::new(move |e, window, cx| {
                        let _ = this.update(cx, |ws, cx| ws.go(Route::Entity(e), window, cx));
                    });
                    toast::show(&notification, &self.engine, open, window, cx);
                }
                if self.feed_open {
                    self.feed.update(cx, |f, cx| f.refresh(cx));
                }
            }
            Event::NotificationsChanged if self.feed_open => {
                self.feed.update(cx, |f, cx| f.refresh(cx));
            }
            Event::Navigate { route } => self.go(route, window, cx),
            Event::Focus => window.activate_window(),
            Event::ConfirmRequest { id, title, command } => {
                self.confirm(id, title, command.method(), window, cx)
            }
            _ => {}
        }
    }

    /// Asks you to allow a command an API client or agent wants to run, e.g. a merge.
    fn confirm(
        &mut self,
        id: String,
        title: String,
        method: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let engine = self.engine.clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (allow, deny) = (engine.clone(), engine.clone());
            let (id_ok, id_no) = (id.clone(), id.clone());
            alert
                .title(title.clone())
                .description(format!("Runs `{method}`."))
                .ok_text("Allow")
                .cancel_text("Deny")
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    send(
                        &allow,
                        Command::AppConfirm {
                            id: id_ok.clone(),
                            allow: true,
                        },
                        cx,
                    );
                    true
                })
                .on_cancel(move |_, _, cx| {
                    send(
                        &deny,
                        Command::AppConfirm {
                            id: id_no.clone(),
                            allow: false,
                        },
                        cx,
                    );
                    true
                })
        });
    }

    fn screen(&self) -> ScreenContext {
        screen_context(self.page, self.open.as_ref())
    }

    fn report_screen(&self, cx: &mut Context<Self>) {
        self.call(
            Command::AppScreenSet {
                context: self.screen(),
            },
            cx,
        );
    }

    fn call(&self, cmd: Command, cx: &mut Context<Self>) {
        send(&self.engine, cmd, cx);
    }

    /// Applies the engine's active theme; the built-in dark theme stays if it has none.
    fn load_theme(&self, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        cx.spawn(async move |_, cx| {
            if let Ok(pabrica_core::Reply::Theme(t)) =
                engine.call(Command::ThemeGet { name: None }).await
            {
                cx.update(|cx| apply_theme(&t, cx));
            }
        })
        .detach();
    }

    fn set_theme(&self, name: String, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        cx.spawn(async move |_, cx| {
            // The engine answers with Event::ThemeChanged; without a theme service, switch locally.
            if engine
                .call(Command::ThemeSet { name: name.clone() })
                .await
                .is_err()
            {
                let appearance = if name.contains("light") {
                    Appearance::Light
                } else {
                    Appearance::Dark
                };
                cx.update(|cx| apply_theme(&builtin(appearance), cx));
            }
        })
        .detach();
    }

    fn top_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let title: SharedString = match &self.open {
            Some(e) => format!("{}  /  {} {}", self.page.label(), kind_label(e), e.key()).into(),
            None => self.page.label().into(),
        };
        let search_keys = keymap::shortcut_for(&OpenPalette)
            .map(|s| display_keys(s.keys))
            .unwrap_or_default();
        let ask_keys = keymap::shortcut_for(&AskClaude)
            .map(|s| display_keys(s.keys))
            .unwrap_or_default();
        h_flex()
            .h(px(44.0))
            .flex_none()
            .px_4()
            .gap_3()
            .justify_between()
            .bg(theme.title_bar)
            .border_b_1()
            .border_color(theme.title_bar_border)
            .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("top-search")
                            .icon(IconName::Search)
                            .label(format!("Search  {search_keys}"))
                            .outline()
                            .small()
                            .on_click(cx.listener(|ws, _, window, cx| {
                                ws.run_action(&OpenPalette, window, cx)
                            })),
                    )
                    .child(
                        Button::new("ask-claude")
                            .icon(IconName::Bot)
                            .label(format!("Ask Claude  {ask_keys}"))
                            .primary()
                            .small()
                            .on_click(cx.listener(|ws, _, window, cx| {
                                ws.run_action(&AskClaude, window, cx)
                            })),
                    ),
            )
    }

    fn page_view(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        match self.page {
            Page::Board => self.board.clone().into_any_element(),
            other => {
                placeholder(&format!("{} is not built yet", other.label()), cx).into_any_element()
            }
        }
    }

    /// The chat slot: S13's panel goes here, opened with the screen it captured.
    fn chat_slot(&self, ctx: &ScreenContext, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        side_panel(cx)
            .child(
                h_flex()
                    .justify_between()
                    .child(div().text_lg().child("Ask Claude"))
                    .child(
                        Button::new("chat-close")
                            .icon(IconName::Close)
                            .ghost()
                            .xsmall()
                            .on_click(
                                cx.listener(|ws, _, window, cx| {
                                    ws.run_action(&Dismiss, window, cx)
                                }),
                            ),
                    ),
            )
            .child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .bg(theme.secondary)
                    .text_sm()
                    .child(ctx.summary.clone()),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("The chat panel lands with stream S13."),
            )
    }
}

fn side_panel(cx: &Context<Workspace>) -> gpui::Div {
    let theme = cx.theme();
    v_flex()
        .w(px(380.0))
        .flex_none()
        .h_full()
        .p_3()
        .gap_3()
        .bg(theme.sidebar)
        .border_l_1()
        .border_color(theme.border)
}

fn send(engine: &EngineHandle, cmd: Command, cx: &mut gpui::App) {
    let engine = engine.clone();
    cx.background_spawn(async move {
        let _ = engine.call(cmd).await;
    })
    .detach();
}

fn placeholder(text: &str, cx: &Context<Workspace>) -> impl IntoElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .text_color(cx.theme().muted_foreground)
        .child(text.to_owned())
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut main = h_flex().flex_1().min_h(px(0.0)).child(
            div()
                .flex_1()
                .h_full()
                .min_w(px(0.0))
                .child(self.page_view(cx)),
        );
        if self.feed_open {
            main = main.child(side_panel(cx).p_0().child(self.feed.clone()));
        }
        if let Some(ctx) = &self.chat {
            main = main.child(self.chat_slot(ctx, cx));
        }
        let mut root = h_flex()
            .size_full()
            .track_focus(&self.focus)
            .key_context(keymap::WORKSPACE);
        for s in SHORTCUTS {
            let action = (s.action)();
            if s.context
                .is_none_or(|c| c != keymap::SIDEBAR && c != keymap::FEED)
            {
                root = root.on_boxed_action(
                    action.as_ref(),
                    cx.listener(|ws, a: &dyn Action, window, cx| ws.run_action(a, window, cx)),
                );
            }
        }
        let theme = cx.theme();
        root.bg(theme.background)
            .text_color(theme.foreground)
            .child(self.sidebar.clone())
            .child(
                v_flex()
                    .flex_1()
                    .h_full()
                    .min_w(px(0.0))
                    .child(self.top_bar(cx))
                    .child(main),
            )
    }
}

#[cfg(test)]
mod tests {
    use pabrica_core::{RowId, TodoId};

    use super::*;

    fn row(id: &str) -> Route {
        Route::Entity(EntityRef::Row(RowId::from(id)))
    }

    #[test]
    fn back_and_forward_walk_the_stack() {
        let mut nav = NavStack::default();
        nav.push(Route::Board);
        nav.push(row("r1"));
        nav.push(Route::Todo);
        assert_eq!(nav.back(), Some(&row("r1")));
        assert_eq!(nav.back(), Some(&Route::Board));
        assert_eq!(nav.back(), None);
        assert_eq!(nav.forward(), Some(&row("r1")));
        // Opening something new from the middle drops the forward entries.
        nav.push(Route::History);
        assert_eq!(nav.forward(), None);
        assert_eq!(nav.back(), Some(&row("r1")));
        assert_eq!(nav.back(), Some(&Route::Board));
    }

    #[test]
    fn repeated_route_is_not_pushed_twice() {
        let mut nav = NavStack::default();
        nav.push(Route::Board);
        nav.push(Route::Board);
        assert_eq!(nav.back(), None);
    }

    #[test]
    fn routes_pick_their_page() {
        assert_eq!(
            page_of(&Route::Settings(Some("agents".into()))),
            Page::Settings
        );
        assert_eq!(
            page_of(&Route::Entity(EntityRef::Todo(TodoId::from("t1")))),
            Page::Todo
        );
        assert_eq!(page_of(&row("r1")), Page::Board);
    }

    #[test]
    fn screen_context_names_the_open_item() {
        let e = EntityRef::Row(RowId::from("r1"));
        let ctx = screen_context(Page::Board, Some(&e));
        assert_eq!(ctx.focus, Some(e));
        assert_eq!(ctx.summary, "Board, Row r1");
        assert_eq!(screen_context(Page::Todo, None).summary, "Todo");
    }
}
