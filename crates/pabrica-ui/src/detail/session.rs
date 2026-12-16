//! Pure transcript logic for the Session tab.

use pabrica_core::{AgentEventRecord, TranscriptEvent};

/// A permission request the agent is still waiting on.
#[derive(Clone, Debug, PartialEq)]
pub struct PendingPermission {
    pub request_id: String,
    pub tool: String,
    pub input: String,
}

/// The latest permission request with no reply yet.
pub fn pending_permission(events: &[AgentEventRecord]) -> Option<PendingPermission> {
    events.iter().rev().find_map(|r| match &r.event {
        TranscriptEvent::PermissionRequest {
            request_id,
            tool,
            input,
        } if !events.iter().any(|e| {
            matches!(&e.event, TranscriptEvent::PermissionReply { request_id: id, .. } if id == request_id)
        }) =>
        {
            Some(PendingPermission {
                request_id: request_id.clone(),
                tool: tool.clone(),
                input: compact_json(input),
            })
        }
        _ => None,
    })
}

fn compact_json(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Object(o) if o.get("command").is_some_and(|c| c.is_string()) => {
            o.get("command").map(compact_json).unwrap_or_default()
        }
        serde_json::Value::Object(o) if o.len() == 1 => {
            o.values().next().map(compact_json).unwrap_or_default()
        }
        other => other.to_string(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    You,
    Claude,
    Tool,
    Permission,
    Meta,
    Error,
}

/// One line of the transcript as shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub kind: LineKind,
    pub text: String,
}

/// The transcript as lines. Usage records are folded away; the header shows the latest.
pub fn lines(events: &[AgentEventRecord]) -> Vec<Line> {
    let l = |kind, text: String| Some(Line { kind, text });
    events
        .iter()
        .filter_map(|r| match &r.event {
            TranscriptEvent::Started { claude_session_id } => l(
                LineKind::Meta,
                format!("Session {claude_session_id} started"),
            ),
            TranscriptEvent::UserMessage { text } => l(LineKind::You, text.clone()),
            TranscriptEvent::AssistantText { text } => l(LineKind::Claude, text.clone()),
            TranscriptEvent::ToolUse { name, summary } => {
                l(LineKind::Tool, format!("{name}: {summary}"))
            }
            TranscriptEvent::PermissionRequest { tool, input, .. } => l(
                LineKind::Permission,
                format!("Wants to run {tool}: {}", compact_json(input)),
            ),
            TranscriptEvent::PermissionReply { allow, note, .. } => l(
                LineKind::You,
                match (allow, note) {
                    (true, None) => "Allowed".into(),
                    (false, None) => "Denied".into(),
                    (a, Some(n)) => format!("{}: {n}", if *a { "Allowed" } else { "Denied" }),
                },
            ),
            TranscriptEvent::Usage { .. } => None,
            TranscriptEvent::TurnEnded {
                is_error: true,
                last_text,
            } => l(LineKind::Error, format!("Turn failed: {last_text}")),
            TranscriptEvent::TurnEnded { .. } => l(LineKind::Meta, "Turn ended".into()),
            TranscriptEvent::Exited { code } => l(
                LineKind::Meta,
                match code {
                    Some(c) => format!("Process exited with code {c}"),
                    None => "Process exited".into(),
                },
            ),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn rec(seq: u64, event: TranscriptEvent) -> AgentEventRecord {
        AgentEventRecord {
            seq,
            at: Utc::now(),
            event,
        }
    }

    fn ask(id: &str) -> TranscriptEvent {
        TranscriptEvent::PermissionRequest {
            request_id: id.into(),
            tool: "Bash".into(),
            input: serde_json::json!({"command": "cargo test"}),
        }
    }

    fn reply(id: &str) -> TranscriptEvent {
        TranscriptEvent::PermissionReply {
            request_id: id.into(),
            allow: true,
            note: None,
        }
    }

    #[test]
    fn pending_is_the_last_unanswered_request() {
        let ev = vec![rec(1, ask("r1")), rec(2, reply("r1")), rec(3, ask("r2"))];
        let p = pending_permission(&ev).unwrap();
        assert_eq!(p.request_id, "r2");
        assert_eq!(p.input, "cargo test");
        let ev = vec![rec(1, ask("r1")), rec(2, reply("r1"))];
        assert_eq!(pending_permission(&ev), None);
    }

    #[test]
    fn the_whole_command_is_pending_not_its_json() {
        let ev = vec![rec(
            1,
            TranscriptEvent::PermissionRequest {
                request_id: "r1".into(),
                tool: "Bash".into(),
                input: serde_json::json!({"command": "cat <<EOF > x\nrm -rf ~", "description": "d"}),
            },
        )];
        assert_eq!(
            pending_permission(&ev).unwrap().input,
            "cat <<EOF > x\nrm -rf ~"
        );
    }

    #[test]
    fn lines_skip_usage_and_label_speakers() {
        let ev = vec![
            rec(
                1,
                TranscriptEvent::UserMessage {
                    text: "Do it".into(),
                },
            ),
            rec(
                2,
                TranscriptEvent::Usage {
                    context_tokens: 1,
                    context_limit: 2,
                    cost_usd: 0.0,
                },
            ),
            rec(
                3,
                TranscriptEvent::ToolUse {
                    name: "Edit".into(),
                    summary: "src/a.rs".into(),
                },
            ),
            rec(4, ask("r1")),
        ];
        let out = lines(&ev);
        assert_eq!(out.len(), 3);
        assert_eq!(out[0].kind, LineKind::You);
        assert_eq!(out[1].text, "Edit: src/a.rs");
        assert_eq!(out[2].text, "Wants to run Bash: cargo test");
    }
}
