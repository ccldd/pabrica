//! Personal todos and reminders, with the pure rules over them.

use chrono::{
    DateTime, Datelike, Duration, FixedOffset, NaiveDate, NaiveTime, TimeZone, Utc, Weekday,
};
use serde::{Deserialize, Serialize};

use crate::ids::*;
use crate::model::double_option;
use crate::refs::EntityRef;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Todo {
    pub id: TodoId,
    pub title: String,
    #[serde(default)]
    pub body_md: String,
    #[serde(default)]
    pub due_at: Option<Timestamp>,
    #[serde(default)]
    pub done_at: Option<Timestamp>,
    #[serde(default)]
    pub links: Vec<EntityRef>,
    pub order: i64,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Todo {
    pub fn is_done(&self) -> bool {
        self.done_at.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reminder {
    pub id: ReminderId,
    pub todo_id: TodoId,
    pub when: ReminderWhen,
    #[serde(default)]
    pub fired_at: Option<Timestamp>,
    /// Snoozing clears `fired_at` and sets this.
    #[serde(default)]
    pub snoozed_until: Option<Timestamp>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ReminderWhen {
    At { at: Timestamp },
    BeforeDue { minutes: u32 },
}

/// A todo with its reminders, as the list shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TodoView {
    pub todo: Todo,
    pub reminders: Vec<Reminder>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TodoFilter {
    #[serde(default)]
    pub include_done: bool,
    #[serde(default)]
    pub text: Option<String>,
    /// Only todos linking to this.
    #[serde(default)]
    pub linked_to: Option<EntityRef>,
}

/// Params of `todo.create`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NewTodo {
    pub title: String,
    #[serde(default)]
    pub body_md: String,
    #[serde(default)]
    pub due_at: Option<Timestamp>,
    #[serde(default)]
    pub links: Vec<EntityRef>,
    #[serde(default)]
    pub reminders: Vec<ReminderWhen>,
}

/// Params of `todo.update`. `Some(None)` clears the due date.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TodoPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_md: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "double_option"
    )]
    pub due_at: Option<Option<Timestamp>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub links: Option<Vec<EntityRef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<i64>,
}

impl TodoPatch {
    pub fn apply(&self, todo: &mut Todo) {
        if let Some(v) = &self.title {
            todo.title = v.clone();
        }
        if let Some(v) = &self.body_md {
            todo.body_md = v.clone();
        }
        if let Some(v) = self.due_at {
            todo.due_at = v;
        }
        if let Some(v) = &self.links {
            todo.links = v.clone();
        }
        if let Some(v) = self.order {
            todo.order = v;
        }
    }
}

/// The list sections on the Todo page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoSection {
    Overdue,
    Today,
    Upcoming,
    NoDate,
    Done,
}

/// Which section a todo belongs in, by the local calendar day.
pub fn todo_section(todo: &Todo, now: Timestamp, tz: FixedOffset) -> TodoSection {
    if todo.is_done() {
        return TodoSection::Done;
    }
    let Some(due) = todo.due_at else {
        return TodoSection::NoDate;
    };
    if due < now {
        return TodoSection::Overdue;
    }
    if due.with_timezone(&tz).date_naive() == now.with_timezone(&tz).date_naive() {
        TodoSection::Today
    } else {
        TodoSection::Upcoming
    }
}

/// When a reminder is due, or `None` if it can never fire (offset with no due date).
pub fn reminder_due_at(todo: &Todo, r: &Reminder) -> Option<Timestamp> {
    if let Some(s) = r.snoozed_until {
        return Some(s);
    }
    match &r.when {
        ReminderWhen::At { at } => Some(*at),
        ReminderWhen::BeforeDue { minutes } => todo
            .due_at
            .map(|d| d - Duration::minutes(i64::from(*minutes))),
    }
}

/// Reminders that should fire now. Missed ones (app was closed) fire too.
pub fn due_reminders(todos: &[Todo], reminders: &[Reminder], now: Timestamp) -> Vec<ReminderId> {
    reminders
        .iter()
        .filter(|r| r.fired_at.is_none())
        .filter_map(|r| {
            let todo = todos.iter().find(|t| t.id == r.todo_id)?;
            if todo.is_done() {
                return None;
            }
            let due = reminder_due_at(todo, r)?;
            (due <= now).then(|| r.id.clone())
        })
        .collect()
}

/// Pulls a date out of quick-add text, e.g. "Send KPIs fri 3pm".
///
/// Understands today, tomorrow, weekday names, "in N days/weeks/hours", ISO dates and
/// times like `3pm`, `3:30pm`, `15:00`. A date with no time means 09:00 local; a time
/// with no date means the next time it comes round.
pub fn parse_quick_add(text: &str, now: Timestamp, tz: FixedOffset) -> (String, Option<Timestamp>) {
    let words: Vec<&str> = text.split_whitespace().collect();
    let local_now = now.with_timezone(&tz);
    let today = local_now.date_naive();
    let mut used = vec![false; words.len()];
    let mut date: Option<NaiveDate> = None;
    let mut time: Option<NaiveTime> = None;
    let mut offset: Option<Duration> = None;

    let mut i = 0;
    while i < words.len() {
        let w = words[i].to_ascii_lowercase();
        let w = w.trim_end_matches([',', '.']);
        if date.is_none() && offset.is_none() {
            if let Some(d) = parse_day_word(w, today) {
                date = Some(d);
                used[i] = true;
                i += 1;
                continue;
            }
            if w == "in"
                && let (Some(n), Some(unit)) = (
                    words.get(i + 1).and_then(|n| n.parse::<i64>().ok()),
                    words.get(i + 2).map(|u| u.to_ascii_lowercase()),
                )
            {
                let d = match unit.trim_end_matches('s') {
                    "day" => Some(Duration::days(n)),
                    "week" => Some(Duration::weeks(n)),
                    "hour" => Some(Duration::hours(n)),
                    "minute" | "min" => Some(Duration::minutes(n)),
                    _ => None,
                };
                if let Some(d) = d {
                    offset = Some(d);
                    used[i..i + 3].iter_mut().for_each(|u| *u = true);
                    i += 3;
                    continue;
                }
            }
        }
        if time.is_none()
            && let Some(t) = parse_time_word(w)
        {
            time = Some(t);
            used[i] = true;
            if i > 0 && words[i - 1].eq_ignore_ascii_case("at") {
                used[i - 1] = true;
            }
            i += 1;
            continue;
        }
        i += 1;
    }

    let title = words
        .iter()
        .zip(&used)
        .filter(|(_, u)| !**u)
        .map(|(w, _)| *w)
        .collect::<Vec<_>>()
        .join(" ");

    let due = if let Some(off) = offset {
        let base = now + off;
        match (time, off.num_hours() < 24 && off.num_days() == 0) {
            // "in 2 hours" keeps its exact time.
            (None, true) => Some(base),
            (t, _) => local_at(
                base.with_timezone(&tz).date_naive(),
                t.unwrap_or(nine()),
                tz,
            ),
        }
    } else {
        match (date, time) {
            (Some(d), t) => local_at(d, t.unwrap_or(nine()), tz),
            (None, Some(t)) => {
                let candidate = local_at(today, t, tz);
                match candidate {
                    Some(c) if c > now => Some(c),
                    _ => local_at(today + Duration::days(1), t, tz),
                }
            }
            (None, None) => None,
        }
    };
    (title, due)
}

fn nine() -> NaiveTime {
    NaiveTime::from_hms_opt(9, 0, 0).unwrap_or(NaiveTime::MIN)
}

fn local_at(d: NaiveDate, t: NaiveTime, tz: FixedOffset) -> Option<Timestamp> {
    tz.from_local_datetime(&d.and_time(t))
        .single()
        .map(|dt: DateTime<FixedOffset>| dt.with_timezone(&Utc))
}

fn parse_day_word(w: &str, today: NaiveDate) -> Option<NaiveDate> {
    match w {
        "today" | "tonight" => return Some(today),
        "tomorrow" | "tmrw" | "tmr" => return Some(today + Duration::days(1)),
        _ => {}
    }
    if let Ok(d) = NaiveDate::parse_from_str(w, "%Y-%m-%d") {
        return Some(d);
    }
    let wd = match w {
        "mon" | "monday" => Weekday::Mon,
        "tue" | "tues" | "tuesday" => Weekday::Tue,
        "wed" | "wednesday" => Weekday::Wed,
        "thu" | "thur" | "thurs" | "thursday" => Weekday::Thu,
        "fri" | "friday" => Weekday::Fri,
        "sat" | "saturday" => Weekday::Sat,
        "sun" | "sunday" => Weekday::Sun,
        _ => return None,
    };
    let ahead = (i64::from(wd.num_days_from_monday())
        - i64::from(today.weekday().num_days_from_monday()))
    .rem_euclid(7);
    Some(today + Duration::days(ahead))
}

fn parse_time_word(w: &str) -> Option<NaiveTime> {
    let (body, pm) = if let Some(b) = w.strip_suffix("pm") {
        (b, Some(true))
    } else if let Some(b) = w.strip_suffix("am") {
        (b, Some(false))
    } else {
        (w, None)
    };
    let (h, m) = match body.split_once(':') {
        Some((h, m)) => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        // A bare number is only a time with am/pm, so "3 apples" stays text.
        None if pm.is_some() => (body.parse::<u32>().ok()?, 0),
        None => return None,
    };
    let h = match pm {
        Some(true) if h < 12 => h + 12,
        Some(false) if h == 12 => 0,
        Some(_) if h > 12 => return None,
        _ => h,
    };
    NaiveTime::from_hms_opt(h, m, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc() -> FixedOffset {
        FixedOffset::east_opt(0).unwrap()
    }

    /// Wednesday 2026-12-16 10:00 UTC.
    fn now() -> Timestamp {
        Utc.with_ymd_and_hms(2026, 12, 16, 10, 0, 0).unwrap()
    }

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> Timestamp {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    #[test]
    fn quick_add_cases() {
        let cases = [
            (
                "Send KPIs fri 3pm",
                "Send KPIs",
                Some(at(2026, 12, 18, 15, 0)),
            ),
            ("Call Sam today", "Call Sam", Some(at(2026, 12, 16, 9, 0))),
            (
                "Call Sam tomorrow",
                "Call Sam",
                Some(at(2026, 12, 17, 9, 0)),
            ),
            ("Pay rent monday", "Pay rent", Some(at(2026, 12, 21, 9, 0))),
            ("Review wednesday", "Review", Some(at(2026, 12, 16, 9, 0))),
            ("Ship it in 2 days", "Ship it", Some(at(2026, 12, 18, 9, 0))),
            (
                "Check build in 2 hours",
                "Check build",
                Some(at(2026, 12, 16, 12, 0)),
            ),
            ("Renew 2027-01-05", "Renew", Some(at(2027, 1, 5, 9, 0))),
            (
                "Standup at 9:30am",
                "Standup",
                Some(at(2026, 12, 17, 9, 30)),
            ),
            ("Lunch 12pm", "Lunch", Some(at(2026, 12, 16, 12, 0))),
            ("Buy 3 apples", "Buy 3 apples", None),
            ("No date here", "No date here", None),
        ];
        for (input, title, due) in cases {
            let (t, d) = parse_quick_add(input, now(), utc());
            assert_eq!(t, title, "title for {input:?}");
            assert_eq!(d, due, "due for {input:?}");
        }
    }

    #[test]
    fn quick_add_respects_the_time_zone() {
        let nz = FixedOffset::east_opt(13 * 3600).unwrap();
        // 10:00 UTC Wednesday is 23:00 Wednesday in NZ; "tomorrow 3pm" is Thursday 15:00 NZ.
        let (_, d) = parse_quick_add("x tomorrow 3pm", now(), nz);
        assert_eq!(d, Some(at(2026, 12, 17, 2, 0)));
    }

    fn todo(due: Option<Timestamp>) -> Todo {
        Todo {
            id: TodoId::from("todo_1"),
            title: "t".into(),
            body_md: String::new(),
            due_at: due,
            done_at: None,
            links: vec![],
            order: 0,
            created_at: now(),
            updated_at: now(),
        }
    }

    fn rem(id: &str, when: ReminderWhen) -> Reminder {
        Reminder {
            id: ReminderId::from(id),
            todo_id: TodoId::from("todo_1"),
            when,
            fired_at: None,
            snoozed_until: None,
        }
    }

    #[test]
    fn due_reminders_exact_offset_snooze_fired_and_missed() {
        let t = todo(Some(at(2026, 12, 16, 11, 0)));
        let exact = rem("exact", ReminderWhen::At { at: now() });
        let before = rem("before", ReminderWhen::BeforeDue { minutes: 60 });
        let early = rem("early", ReminderWhen::BeforeDue { minutes: 30 });
        let mut snoozed = rem("snoozed", ReminderWhen::At { at: now() });
        snoozed.snoozed_until = Some(at(2026, 12, 16, 10, 10));
        let mut fired = rem("fired", ReminderWhen::At { at: now() });
        fired.fired_at = Some(now());
        let missed = rem(
            "missed",
            ReminderWhen::At {
                at: at(2026, 12, 14, 8, 0),
            },
        );
        let all = [exact, before, early, snoozed, fired, missed];
        let due = due_reminders(std::slice::from_ref(&t), &all, now());
        let ids: Vec<&str> = due.iter().map(|r| r.as_str()).collect();
        assert_eq!(ids, ["exact", "before", "missed"]);

        // Snooze elapses.
        let due = due_reminders(&[t], &all, at(2026, 12, 16, 10, 10));
        assert!(due.iter().any(|r| r.as_str() == "snoozed"));
    }

    #[test]
    fn done_todos_and_dateless_offsets_never_fire() {
        let mut t = todo(None);
        let r = rem("before", ReminderWhen::BeforeDue { minutes: 5 });
        assert!(
            due_reminders(std::slice::from_ref(&t), std::slice::from_ref(&r), now()).is_empty()
        );
        t.due_at = Some(now());
        t.done_at = Some(now());
        let r2 = rem("at", ReminderWhen::At { at: now() });
        assert!(due_reminders(&[t], &[r, r2], now()).is_empty());
    }

    #[test]
    fn sections() {
        let tz = utc();
        assert_eq!(todo_section(&todo(None), now(), tz), TodoSection::NoDate);
        assert_eq!(
            todo_section(&todo(Some(at(2026, 12, 15, 9, 0))), now(), tz),
            TodoSection::Overdue
        );
        assert_eq!(
            todo_section(&todo(Some(at(2026, 12, 16, 18, 0))), now(), tz),
            TodoSection::Today
        );
        assert_eq!(
            todo_section(&todo(Some(at(2026, 12, 20, 9, 0))), now(), tz),
            TodoSection::Upcoming
        );
    }
}
