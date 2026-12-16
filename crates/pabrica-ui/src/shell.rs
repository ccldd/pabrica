//! The app shell: sidebar on the left, the current page on the right. Owned by stream S10.

use gpui::{
    AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, Window, div,
};
use gpui_component::{ActiveTheme, h_flex, v_flex};
use pabrica_core::{EngineHandle, Page};

use crate::board::BoardView;
use crate::keymap::{ShowBoard, ShowHistory, ShowSettings, ShowTodo};
use crate::sidebar;

pub struct Workspace {
    pub page: Page,
    board: Entity<BoardView>,
    focus: FocusHandle,
}

impl Workspace {
    pub fn new(engine: EngineHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let board = cx.new(|cx| BoardView::new(engine, cx));
        Self {
            page: Page::Board,
            board,
            focus,
        }
    }

    pub fn go(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        cx.notify();
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = match self.page {
            Page::Board => self.board.clone().into_any_element(),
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
            .child(sidebar::render(self.page, cx))
            .child(div().flex_1().h_full().child(page))
    }
}

fn placeholder(page: Page, cx: &Context<Workspace>) -> impl IntoElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .text_color(cx.theme().muted_foreground)
        .child(format!("{} is not built yet", page.label()))
}
