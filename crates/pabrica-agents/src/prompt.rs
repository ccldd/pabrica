//! Builds the task prompt and the appended system rules. Owned by stream S6.

use std::fmt::Write;

use pabrica_core::{Artifact, Decision, Row, Task};

/// The rules every agent gets, appended to Claude Code's system prompt.
pub fn system_rules(task: &Task) -> String {
    let id = &task.id;
    format!(
        "You are an agent working inside pabrica, on task {id}.\n\
         Rules:\n\
         1. When the task is done, run `pabrica api task.complete '{{\"id\":\"{id}\",\"summary\":\"...\",\"artifacts\":[{{\"kind\":\"summary\",\"title\":\"...\",\"content_md\":\"...\"}}]}}'`. \
         Artifact kinds: research, plan, summary, review_report, file, link.\n\
         2. If you need the human, run `pabrica api task.block '{{\"id\":\"{id}\",\"question\":\"...\"}}'` and stop. \
         Ending your turn without either call also asks the human, with your last message.\n\
         3. Record choices that could have gone another way with `pabrica api decision.add '{{\"row_id\":\"{row}\",\"question\":\"...\",\"choice\":\"...\",\"why\":\"...\"}}'`. \
         Run `pabrica api docs` to learn the rest of the API.\n\
         4. Stay inside your working folder and on your branch.\n\
         For long JSON, pass `-` instead of the JSON and pipe it on stdin.",
        row = task.row_id,
    )
}

/// The first user turn: the row, the task, and what earlier phases left behind.
pub fn task_prompt(
    row: &Row,
    task: &Task,
    artifacts: &[Artifact],
    decisions: &[Decision],
) -> String {
    let mut p = String::new();
    let _ = writeln!(p, "# Task: {} ({})", task.title, task.kind.label());
    if !task.body_md.trim().is_empty() {
        let _ = writeln!(p, "\n{}", task.body_md.trim());
    }
    if let Some(url) = &task.url {
        let _ = writeln!(p, "\nLink: {url}");
    }

    let _ = writeln!(p, "\n## Row: {} ({})", row.title, row.kind.label());
    if let Some(b) = &row.branch {
        let _ = writeln!(p, "- Branch: {b}");
    }
    if let Some(pr) = &row.pr {
        let _ = writeln!(p, "- Pull request: {pr}");
    }
    if let Some(wi) = &row.work_item {
        let _ = writeln!(p, "- Work item: {wi}");
    }
    if !row.body_md.trim().is_empty() {
        let _ = writeln!(p, "\n{}", row.body_md.trim());
    }

    if !artifacts.is_empty() {
        let _ = writeln!(p, "\n## Artifacts from earlier tasks");
        for a in artifacts {
            let _ = writeln!(p, "\n### {} ({:?})", a.title, a.kind);
            if let Some(path) = &a.path {
                let _ = writeln!(p, "File: {}", path.display());
            }
            if !a.content_md.trim().is_empty() {
                let _ = writeln!(p, "\n{}", a.content_md.trim());
            }
        }
    }

    if !decisions.is_empty() {
        let _ = writeln!(p, "\n## Decisions already made");
        for d in decisions {
            let why = if d.why.is_empty() {
                String::new()
            } else {
                format!(" Why: {}", d.why)
            };
            let _ = writeln!(p, "- {} {}.{why}", d.question, d.choice);
        }
    }

    let _ = writeln!(
        p,
        "\nDo the task, then report with `pabrica api task.complete` as your rules say."
    );
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use pabrica_core::*;

    fn now() -> Timestamp {
        chrono::Utc::now()
    }

    fn row() -> Row {
        Row {
            id: RowId::from("row_1"),
            kind: RowKind::Feature,
            title: "Dark mode".into(),
            body_md: "Add a dark theme.".into(),
            state: RowState::Open,
            rank: 0,
            hold: false,
            parent: None,
            depends_on: vec![],
            repo: None,
            branch: Some("pabrica/dark-mode".into()),
            pr: None,
            work_item: None,
            created_at: now(),
            closed_at: None,
        }
    }

    fn task() -> Task {
        Task {
            id: TaskId::from("task_1"),
            row_id: RowId::from("row_1"),
            kind: TaskKind::Plan,
            title: "Plan dark mode".into(),
            body_md: String::new(),
            status: TaskStatus::InProgress,
            block: None,
            resolution: None,
            assignee: None,
            depends_on: vec![],
            origin: TaskOrigin::Pipeline,
            session: None,
            order: 0,
            url: None,
            created_at: now(),
            answer: None,
        }
    }

    #[test]
    fn rules_tell_the_agent_how_to_report() {
        let r = system_rules(&task());
        assert!(r.contains(r#"task.complete '{"id":"task_1""#));
        assert!(r.contains(r#"task.block '{"id":"task_1""#));
        assert!(r.contains(r#""row_id":"row_1""#));
        assert!(r.contains("pabrica api docs"));
    }

    #[test]
    fn prompt_carries_row_task_artifacts_and_decisions() {
        let art = Artifact {
            id: ArtifactId::from("art_1"),
            row_id: RowId::from("row_1"),
            task_id: None,
            kind: ArtifactKind::Research,
            title: "Research notes".into(),
            content_md: "Themes live in YAML.".into(),
            path: None,
            created_at: now(),
        };
        let dec = Decision {
            id: DecisionId::from("dec_1"),
            row_id: RowId::from("row_1"),
            question: "Where do colours live?".into(),
            choice: "Theme files".into(),
            why: "Hot reload".into(),
            made_by: AgentId::from("architect"),
            at: now(),
        };
        let p = task_prompt(&row(), &task(), &[art], &[dec]);
        for s in [
            "# Task: Plan dark mode (Plan)",
            "## Row: Dark mode",
            "Branch: pabrica/dark-mode",
            "Add a dark theme.",
            "Research notes",
            "Themes live in YAML.",
            "Where do colours live? Theme files. Why: Hot reload",
        ] {
            assert!(p.contains(s), "missing {s:?} in\n{p}");
        }
    }
}
