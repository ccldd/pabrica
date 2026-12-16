//! Fake data for the M0 slice and for UI work before the store exists.

use crate::*;

fn task(id: &str, title: &str, phase: Phase, status: TaskStatus, who: Option<&str>) -> Task {
    Task {
        id: id.into(),
        title: title.into(),
        phase,
        status,
        assignee: who.map(Into::into),
    }
}

fn agent(id: &str, name: &str, role: &str, model: Option<&str>, human: bool) -> Agent {
    Agent {
        id: id.into(),
        name: name.into(),
        role: role.into(),
        model: model.map(Into::into),
        human,
    }
}

pub fn board() -> Board {
    use Phase::*;
    use TaskStatus::*;
    Board {
        agents: vec![
            agent("agent-1", "Agent 1", "architect", Some("fable"), false),
            agent("me", "Me", "human", None, true),
            agent("agent-3", "Agent 3", "developer", Some("opus"), false),
            agent("agent-4", "Agent 4", "reviewer", Some("fable"), false),
        ],
        rows: vec![
            Row {
                id: "row-1".into(),
                title: "Door schedule editor".into(),
                kind: RowKind::Feature,
                priority: 1,
                pr_url: Some("https://github.com/example/app/pull/42".into()),
                work_item_url: Some("https://tfs.example/_workitems/edit/1234".into()),
                tasks: vec![
                    task(
                        "t1",
                        "Research existing schedule API",
                        Research,
                        Done,
                        Some("agent-1"),
                    ),
                    task("t2", "Contracts", Development, InProgress, Some("agent-3")),
                    task(
                        "t3",
                        "Backend changes",
                        Development,
                        Blocked,
                        Some("agent-3"),
                    ),
                    task("t4", "Frontend changes", Plan, Queued, None),
                ],
            },
            Row {
                id: "row-2".into(),
                title: "Login fails after token refresh".into(),
                kind: RowKind::Bug,
                priority: 2,
                pr_url: None,
                work_item_url: Some("https://tfs.example/_workitems/edit/5678".into()),
                tasks: vec![
                    task("t5", "Investigate", Research, InProgress, Some("agent-1")),
                    task("t6", "Fix", Development, Queued, None),
                ],
            },
            Row {
                id: "row-3".into(),
                title: "Review: PR #57 add retry policy".into(),
                kind: RowKind::PrReview,
                priority: 3,
                pr_url: Some("https://github.com/example/app/pull/57".into()),
                work_item_url: None,
                tasks: vec![
                    task("t7", "Summarise PR", Review, Done, Some("agent-4")),
                    task("t8", "Code review", Review, InProgress, Some("agent-4")),
                    task(
                        "t9",
                        "Approve or request changes",
                        HumanReview,
                        Blocked,
                        Some("me"),
                    ),
                ],
            },
            Row {
                id: "row-4".into(),
                title: "Write the KPI doc".into(),
                kind: RowKind::Personal,
                priority: 4,
                pr_url: None,
                work_item_url: None,
                tasks: vec![task("t10", "Draft", Development, Queued, Some("me"))],
            },
        ],
    }
}
