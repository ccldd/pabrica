//! The left sidebar: pages, recent items, queue state. Owned by stream S10.

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, px,
};
use gpui_component::{ActiveTheme, h_flex, v_flex};
use pabrica_core::Page;

use crate::shell::Workspace;

fn shortcut(page: Page) -> &'static str {
    match page {
        Page::Board => "Ctrl+1",
        Page::Todo => "Ctrl+2",
        Page::History => "Ctrl+3",
        Page::Settings => "Ctrl+4",
    }
}

pub fn render(current: Page, cx: &mut Context<Workspace>) -> impl IntoElement {
    let theme = cx.theme();
    let mut nav = v_flex().gap_1();
    for page in Page::ALL {
        let item = h_flex()
            .id(SharedString::from(page.label()))
            .justify_between()
            .px_3()
            .py_1()
            .rounded_md()
            .text_color(theme.sidebar_foreground)
            .hover(|s| s.bg(theme.sidebar_accent))
            .on_click(cx.listener(move |this, _, _, cx| this.go(page, cx)))
            .child(page.label())
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(shortcut(page)),
            );
        nav = nav.child(if page == current {
            item.bg(theme.sidebar_accent)
        } else {
            item
        });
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
