//! The row Timeline tab: what happened to a row, newest first, from data the pane already has.

use pabrica_core::{PrDetail, RowDetail, Session, Timestamp};

/// What an entry is about; picks its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Row,
    Task,
    Session,
    Artifact,
    Decision,
    Pr,
    Answer,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub at: Timestamp,
    pub kind: Kind,
    pub text: String,
    pub url: Option<String>,
}

fn entry(at: Timestamp, kind: Kind, text: String) -> Entry {
    Entry {
        at,
        kind,
        text,
        url: None,
    }
}

/// Every dated event for the row: row and task changes, sessions, artifacts, decisions and PR comments.
pub fn row_timeline(r: &RowDetail, sessions: &[Session], pr: Option<&PrDetail>) -> Vec<Entry> {
    let row = &r.view.row;
    let mut out = vec![entry(row.created_at, Kind::Row, "Row created".into())];
    if let Some(at) = row.closed_at {
        out.push(entry(at, Kind::Row, "Row closed".into()));
    }
    for tv in &r.view.tasks {
        let t = &tv.task;
        out.push(entry(
            t.created_at,
            Kind::Task,
            format!("Task added: {} (now {})", t.title, t.status.label()),
        ));
        if let Some(a) = &t.answer {
            out.push(Entry {
                url: Some(a.url.clone()),
                ..entry(
                    a.at,
                    Kind::Answer,
                    format!("{} answered: {}", a.author, a.excerpt),
                )
            });
        }
        for s in sessions
            .iter()
            .filter(|s| s.task_id.as_ref() == Some(&t.id))
        {
            out.push(entry(
                s.updated_at,
                Kind::Session,
                format!(
                    "{} session {:?} on {}, ${:.2}",
                    t.title, s.state, s.model, s.cost_usd
                ),
            ));
        }
    }
    for a in &r.artifacts {
        out.push(entry(
            a.created_at,
            Kind::Artifact,
            format!("Artifact: {}", a.title),
        ));
    }
    for d in &r.decisions {
        out.push(entry(
            d.at,
            Kind::Decision,
            format!("Decided: {} → {}", d.question, d.choice),
        ));
    }
    if let Some(p) = pr {
        let s = &p.snapshot;
        out.push(Entry {
            url: Some(s.url.clone()),
            ..entry(
                s.updated_at,
                Kind::Pr,
                format!("PR #{} last updated: {:?}", s.pr.number, s.state),
            )
        });
        let comments = p
            .comments
            .iter()
            .chain(p.threads.iter().flat_map(|t| &t.comments));
        for c in comments {
            let first = c.body_md.lines().next().unwrap_or_default();
            out.push(Entry {
                url: c.url.clone(),
                ..entry(
                    c.created_at,
                    Kind::Pr,
                    format!("{} commented: {first}", c.author),
                )
            });
        }
    }
    out.sort_by_key(|e| std::cmp::Reverse(e.at));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use pabrica_core::fixtures::FakeState;
    use pabrica_core::{BoardFilter, Command, Reply, RowId};

    #[test]
    fn the_sample_feature_row_has_a_newest_first_timeline() {
        let mut state = FakeState::sample();
        let rows = state.board(&BoardFilter::default()).rows;
        let id: RowId = rows[0].row.id.clone();
        let Ok((Reply::Row(detail), _)) = state.handle(Command::RowGet { id }) else {
            panic!("row.get failed");
        };
        let sessions = state.sessions.clone();
        let t = row_timeline(&detail, &sessions, None);
        assert!(
            t.iter()
                .any(|e| e.kind == Kind::Row && e.text == "Row created")
        );
        let tasks = t.iter().filter(|e| e.kind == Kind::Task).count();
        assert_eq!(tasks, detail.view.tasks.len());
        assert!(t.windows(2).all(|w| w[0].at >= w[1].at));
        if detail.view.tasks.iter().any(|tv| tv.task.session.is_some()) {
            assert!(t.iter().any(|e| e.kind == Kind::Session));
        }
    }
}
