//! Notifications and the pure rule that decides where they show.

use std::collections::BTreeMap;

use chrono::{FixedOffset, NaiveTime};
use serde::{Deserialize, Serialize};

use crate::ids::*;
use crate::protocol::Command;
use crate::refs::EntityRef;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Notification {
    pub id: NotificationId,
    pub kind: NotificationKind,
    pub level: Level,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub target: Option<EntityRef>,
    #[serde(default)]
    pub actions: Vec<NotificationAction>,
    /// One cause, one notification, e.g. `merge-ready:github:github.com/o/r#482@<sha>`.
    pub dedupe_key: String,
    pub created_at: Timestamp,
    #[serde(default)]
    pub read_at: Option<Timestamp>,
    #[serde(default)]
    pub resolved_at: Option<Timestamp>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationKind {
    MergeReady,
    AgentQuestion,
    AgentPermission,
    HumanReviewReady,
    Mention,
    Reminder,
    AgentFailed,
    IntegrationProblem,
    WorkItemChanged,
    RowClosed,
    /// Claude replied to an `@claude` comment on one of my rows.
    ClaudeAnswered,
    Custom,
}

impl NotificationKind {
    pub fn default_level(self) -> Level {
        match self {
            NotificationKind::AgentFailed | NotificationKind::IntegrationProblem => Level::Warning,
            NotificationKind::WorkItemChanged | NotificationKind::RowClosed => Level::Info,
            _ => Level::Action,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Action,
    Warning,
    Info,
}

/// A button on a toast. It runs the same command as the matching board action.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NotificationAction {
    pub label: String,
    pub command: Command,
}

/// Per-kind delivery choice from Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    InApp,
    /// In-app, plus an OS toast when the window is not focused.
    OsToast,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuietHours {
    pub start: NaiveTime,
    pub end: NaiveTime,
}

impl QuietHours {
    /// Handles ranges that cross midnight, like 22:00 to 07:00.
    pub fn contains(&self, t: NaiveTime) -> bool {
        if self.start <= self.end {
            t >= self.start && t < self.end
        } else {
            t >= self.start || t < self.end
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NotifyPrefs {
    /// Kinds not listed use [`default_channel`].
    #[serde(default)]
    pub per_kind: BTreeMap<NotificationKind, Channel>,
    #[serde(default)]
    pub quiet_hours: Option<QuietHours>,
}

pub fn default_channel(level: Level) -> Channel {
    match level {
        Level::Action | Level::Warning => Channel::OsToast,
        Level::Info => Channel::InApp,
    }
}

/// Runtime state the router needs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NotifyState {
    #[serde(default)]
    pub dnd_until: Option<Timestamp>,
    pub window_focused: bool,
    /// Local offset, for quiet hours.
    pub tz_offset_secs: i32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    pub in_app: bool,
    pub os_toast: bool,
}

/// Decides whether to toast, and where. The feed always gets the notification.
pub fn route(
    n: &Notification,
    prefs: &NotifyPrefs,
    state: &NotifyState,
    now: Timestamp,
) -> Delivery {
    let channel = prefs
        .per_kind
        .get(&n.kind)
        .copied()
        .unwrap_or_else(|| default_channel(n.level));
    if channel == Channel::Off || state.dnd_until.is_some_and(|u| u > now) {
        return Delivery::default();
    }
    if let Some(q) = prefs.quiet_hours {
        let tz = FixedOffset::east_opt(state.tz_offset_secs)
            .unwrap_or_else(|| FixedOffset::east_opt(0).expect("zero offset is valid"));
        if q.contains(now.with_timezone(&tz).time()) {
            return Delivery::default();
        }
    }
    Delivery {
        in_app: true,
        os_toast: channel == Channel::OsToast && n.level != Level::Info && !state.window_focused,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn n(kind: NotificationKind) -> Notification {
        Notification {
            id: NotificationId::from("ntf_1"),
            kind,
            level: kind.default_level(),
            title: "t".into(),
            body: String::new(),
            target: None,
            actions: vec![],
            dedupe_key: "k".into(),
            created_at: now(),
            read_at: None,
            resolved_at: None,
        }
    }

    fn now() -> Timestamp {
        Utc.with_ymd_and_hms(2026, 12, 16, 23, 30, 0).unwrap()
    }

    fn state(focused: bool) -> NotifyState {
        NotifyState {
            dnd_until: None,
            window_focused: focused,
            tz_offset_secs: 0,
        }
    }

    #[test]
    fn action_toasts_the_os_only_when_unfocused() {
        let p = NotifyPrefs::default();
        let d = route(&n(NotificationKind::MergeReady), &p, &state(false), now());
        assert_eq!(
            d,
            Delivery {
                in_app: true,
                os_toast: true
            }
        );
        let d = route(&n(NotificationKind::MergeReady), &p, &state(true), now());
        assert_eq!(
            d,
            Delivery {
                in_app: true,
                os_toast: false
            }
        );
    }

    #[test]
    fn info_never_toasts_the_os() {
        let d = route(
            &n(NotificationKind::RowClosed),
            &NotifyPrefs::default(),
            &state(false),
            now(),
        );
        assert_eq!(
            d,
            Delivery {
                in_app: true,
                os_toast: false
            }
        );
    }

    #[test]
    fn per_kind_off() {
        let mut p = NotifyPrefs::default();
        p.per_kind.insert(NotificationKind::Mention, Channel::Off);
        let d = route(&n(NotificationKind::Mention), &p, &state(false), now());
        assert_eq!(d, Delivery::default());
    }

    #[test]
    fn do_not_disturb_until_a_time() {
        let mut s = state(false);
        s.dnd_until = Some(now() + chrono::Duration::hours(1));
        let p = NotifyPrefs::default();
        assert_eq!(
            route(&n(NotificationKind::Reminder), &p, &s, now()),
            Delivery::default()
        );
        s.dnd_until = Some(now() - chrono::Duration::hours(1));
        assert!(route(&n(NotificationKind::Reminder), &p, &s, now()).in_app);
    }

    #[test]
    fn quiet_hours_cross_midnight() {
        let p = NotifyPrefs {
            per_kind: BTreeMap::new(),
            quiet_hours: Some(QuietHours {
                start: NaiveTime::from_hms_opt(22, 0, 0).unwrap(),
                end: NaiveTime::from_hms_opt(7, 0, 0).unwrap(),
            }),
        };
        assert_eq!(
            route(&n(NotificationKind::Reminder), &p, &state(false), now()),
            Delivery::default()
        );
        let noon = Utc.with_ymd_and_hms(2026, 12, 16, 12, 0, 0).unwrap();
        assert!(route(&n(NotificationKind::Reminder), &p, &state(false), noon).os_toast);
    }
}
