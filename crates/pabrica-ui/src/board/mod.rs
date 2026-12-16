//! The board: rows as lanes, tasks as cards in four status columns. Owned by stream S11.

use gpui::{
    Context, Hsla, IntoElement, ParentElement, Render, Styled, Task, Window, div, prelude::*, px,
};
use gpui_component::{ActiveTheme, h_flex, v_flex};
use pabrica_core::{
    BoardFilter, BoardSnapshot, Command, EngineHandle, Phase, Reply, RowView, TaskStatus, TaskView,
    Topics,
};

use crate::theme::status_color;

const COL_W: f32 = 230.0;
const ROW_HEADER_W: f32 = 300.0;

/// Pipeline phases shown on the stepper; Proposed and Complete are its ends.
const STEPS: [Phase; 6] = [
    Phase::Research,
    Phase::Plan,
    Phase::Development,
    Phase::Review,
    Phase::Test,
    Phase::HumanReview,
];

pub struct BoardView {
    engine: EngineHandle,
    filter: BoardFilter,
    snapshot: Option<BoardSnapshot>,
    error: Option<String>,
    _watch: Task<()>,
}

impl BoardView {
    pub fn new(engine: EngineHandle, cx: &mut Context<Self>) -> Self {
        let events = engine.subscribe(Topics::board());
        let watch = cx.spawn(async move |this, cx| {
            while events.recv_async().await.is_ok() {
                // Coalesce a burst of events into one refetch.
                while events.try_recv().is_ok() {}
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        });
        let mut view = Self {
            engine,
            filter: BoardFilter::default(),
            snapshot: None,
            error: None,
            _watch: watch,
        };
        view.refresh(cx);
        view
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let filter = self.filter.clone();
        cx.spawn(async move |this, cx| {
            let result = engine.call(Command::BoardGet { filter }).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Reply::Board(b)) => {
                        this.snapshot = Some(b);
                        this.error = None;
                    }
                    Ok(other) => this.error = Some(format!("Unexpected reply: {other:?}")),
                    Err(e) => this.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for BoardView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let mut header = h_flex()
            .border_b_1()
            .border_color(theme.border)
            .child(div().w(px(ROW_HEADER_W)).p_2().child("Work"));
        for status in TaskStatus::ALL {
            let color = if status == TaskStatus::Blocked {
                theme.danger
            } else {
                theme.muted_foreground
            };
            header = header.child(
                div()
                    .w(px(COL_W))
                    .p_2()
                    .text_sm()
                    .text_color(color)
                    .child(status.label()),
            );
        }

        let body = match (&self.snapshot, &self.error) {
            (_, Some(err)) => div()
                .p_4()
                .text_color(theme.danger)
                .child(err.clone())
                .into_any_element(),
            (None, None) => div()
                .p_4()
                .text_color(theme.muted_foreground)
                .child("Loading...")
                .into_any_element(),
            (Some(snap), None) => {
                let mut rows = v_flex();
                for row in &snap.rows {
                    rows = rows.child(lane(row, cx));
                }
                rows.into_any_element()
            }
        };

        v_flex()
            .id("board")
            .size_full()
            .overflow_y_scroll()
            .child(header)
            .child(body)
    }
}

fn lane(view: &RowView, cx: &Context<BoardView>) -> impl IntoElement {
    let theme = cx.theme();
    let mut line = h_flex()
        .items_start()
        .border_b_1()
        .border_color(theme.border)
        .child(row_header(view, cx));
    for status in TaskStatus::ALL {
        let mut cell = v_flex().w(px(COL_W)).p_1().gap_1();
        if status == TaskStatus::Closed {
            let n = view.tasks_in(status).count();
            if n > 0 {
                cell = cell.child(
                    div()
                        .p_2()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("{n} closed")),
                );
            }
        } else {
            for task in view.tasks_in(status) {
                cell = cell.child(card(task, cx));
            }
        }
        line = line.child(cell);
    }
    if view.row.hold {
        line.opacity(0.5)
    } else {
        line
    }
}

fn row_header(view: &RowView, cx: &Context<BoardView>) -> impl IntoElement {
    let theme = cx.theme();
    let mut chips = vec![view.row.kind.label().to_owned()];
    if let Some(pr) = &view.pr {
        chips.push(format!("#{} {:?}", pr.pr.number, pr.remote_state()));
    } else if let Some(pr) = &view.row.pr {
        chips.push(format!("#{}", pr.number));
    }
    if let Some(wi) = &view.row.work_item {
        chips.push(format!("AB#{}", wi.id));
    }
    if view.row.hold {
        chips.push("On hold".into());
    }
    v_flex()
        .w(px(ROW_HEADER_W))
        .p_2()
        .gap_1()
        .child(view.row.title.clone())
        .child(stepper(view.phase, cx))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(chips.join(" · ")),
        )
}

fn stepper(phase: Phase, cx: &Context<BoardView>) -> impl IntoElement {
    let theme = cx.theme();
    let mut steps = h_flex().gap_1();
    for step in STEPS {
        let color: Hsla = if phase == Phase::Complete || step < phase {
            theme.success
        } else if step == phase {
            theme.primary
        } else {
            theme.muted
        };
        steps = steps.child(div().w(px(18.0)).h(px(4.0)).rounded_sm().bg(color));
    }
    h_flex().gap_2().items_center().child(steps).child(
        div()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(phase.label()),
    )
}

fn card(t: &TaskView, cx: &Context<BoardView>) -> impl IntoElement {
    let theme = cx.theme();
    let color = status_color(t.task.status, cx);
    let who = t
        .assignee_name
        .clone()
        .unwrap_or_else(|| "Unassigned".into());
    let mut card = v_flex()
        .p_2()
        .gap_1()
        .rounded_md()
        .border_1()
        .border_l_4()
        .border_color(color)
        .bg(theme.secondary)
        .child(div().text_sm().child(t.task.title.clone()))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(format!("{} · {who}", t.task.kind.label())),
        );
    if let Some(s) = &t.session {
        let ratio = if s.context_limit == 0 {
            0.0
        } else {
            (s.context_tokens as f32 / s.context_limit as f32).min(1.0)
        };
        card = card.child(
            div()
                .h(px(2.0))
                .w(px((COL_W - 30.0) * ratio))
                .bg(theme.info),
        );
    }
    if let Some(block) = &t.task.block {
        card = card.child(
            div()
                .text_xs()
                .text_color(theme.danger)
                .child(block.summary()),
        );
    }
    card
}
