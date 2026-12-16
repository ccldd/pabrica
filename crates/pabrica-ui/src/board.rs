use gpui::{Context, Hsla, IntoElement, ParentElement, Styled, div, px};
use gpui_component::{ActiveTheme, h_flex, v_flex};
use pabrica_core::{Board, Phase, Row, Task, TaskStatus};

use crate::Workspace;

const COL_W: f32 = 170.0;
const ROW_HEADER_W: f32 = 240.0;

/// Kanban: one row per unit of work, one column per phase.
pub fn render(board: &Board, cx: &Context<Workspace>) -> impl IntoElement {
    let theme = cx.theme();
    let mut header = h_flex()
        .border_b_1()
        .border_color(theme.border)
        .child(div().w(px(ROW_HEADER_W)).p_2().child("Work"));
    for phase in Phase::ALL {
        header = header.child(
            div()
                .w(px(COL_W))
                .p_2()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(phase.label()),
        );
    }

    let mut rows = v_flex();
    let mut sorted: Vec<&Row> = board.rows.iter().collect();
    sorted.sort_by_key(|r| r.priority);
    for row in sorted {
        let mut line = h_flex()
            .items_start()
            .border_b_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .w(px(ROW_HEADER_W))
                    .p_2()
                    .gap_1()
                    .child(row.title.clone())
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("P{} · {:?}", row.priority, row.kind)),
                    ),
            );
        for phase in Phase::ALL {
            let mut cell = v_flex().w(px(COL_W)).p_1().gap_1();
            for task in board.tasks_in(row, phase) {
                cell = cell.child(card(board, task, cx));
            }
            line = line.child(cell);
        }
        rows = rows.child(line);
    }

    v_flex().size_full().child(header).child(rows)
}

fn status_color(status: TaskStatus, cx: &Context<Workspace>) -> Hsla {
    let t = cx.theme();
    match status {
        TaskStatus::Queued => t.muted_foreground,
        TaskStatus::InProgress => t.info,
        TaskStatus::Blocked => t.danger,
        TaskStatus::Done => t.success,
    }
}

fn card(board: &Board, task: &Task, cx: &Context<Workspace>) -> impl IntoElement {
    let theme = cx.theme();
    let who = task
        .assignee
        .as_deref()
        .and_then(|id| board.agent(id))
        .map(|a| a.name.clone())
        .unwrap_or_else(|| "unassigned".into());
    v_flex()
        .p_2()
        .gap_1()
        .rounded_md()
        .border_1()
        .border_l_4()
        .border_color(status_color(task.status, cx))
        .bg(theme.secondary)
        .child(div().text_sm().child(task.title.clone()))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(who),
        )
}
