use gpui::{
    Context, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::{ActiveTheme, h_flex, v_flex};
use pabrica_core::Board;

use crate::{ShowBoard, ShowHistory, ShowSettings, ShowTodo, board};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Board,
    Todo,
    History,
    Settings,
}

impl Page {
    const ALL: [(Page, &'static str, &'static str); 4] = [
        (Page::Board, "Board", "Ctrl+1"),
        (Page::Todo, "Todo", "Ctrl+2"),
        (Page::History, "History", "Ctrl+3"),
        (Page::Settings, "Settings", "Ctrl+4"),
    ];
}

/// The app shell: sidebar on the left, the current page on the right.
pub struct Workspace {
    pub page: Page,
    pub board: Board,
    focus: FocusHandle,
}

impl Workspace {
    pub fn new(board: Board, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            page: Page::Board,
            board,
            focus,
        }
    }

    fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        cx.notify();
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let mut nav = v_flex().gap_1();
        for (page, label, key) in Page::ALL {
            let active = page == self.page;
            nav = nav.child(
                h_flex()
                    .id(SharedString::from(label))
                    .justify_between()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .when_active(active, theme.sidebar_accent)
                    .text_color(theme.sidebar_foreground)
                    .hover(|s| s.bg(theme.sidebar_accent))
                    .on_click(cx.listener(move |this, _, _, cx| this.go(page, cx)))
                    .child(label)
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(key),
                    ),
            );
        }
        v_flex()
            .w(px(220.0))
            .h_full()
            .p_2()
            .gap_4()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .child(div().px_3().pt_2().text_lg().child("pabrica"))
            .child(nav)
    }
}

trait WhenActive: Styled + Sized {
    fn when_active(self, active: bool, color: gpui::Hsla) -> Self {
        if active { self.bg(color) } else { self }
    }
}
impl<T: Styled> WhenActive for T {}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match self.page {
            Page::Board => board::render(&self.board, cx).into_any_element(),
            other => placeholder(other, cx).into_any_element(),
        };
        h_flex()
            .size_full()
            .track_focus(&self.focus)
            .key_context("Workspace")
            .on_action(cx.listener(|this, _: &ShowBoard, _, cx| this.go(Page::Board, cx)))
            .on_action(cx.listener(|this, _: &ShowTodo, _, cx| this.go(Page::Todo, cx)))
            .on_action(cx.listener(|this, _: &ShowHistory, _, cx| this.go(Page::History, cx)))
            .on_action(cx.listener(|this, _: &ShowSettings, _, cx| this.go(Page::Settings, cx)))
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.sidebar(cx))
            .child(div().flex_1().h_full().child(page))
    }
}

fn placeholder(page: Page, cx: &Context<Workspace>) -> impl IntoElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .text_color(cx.theme().muted_foreground)
        .child(format!("{page:?} is not built yet"))
}
