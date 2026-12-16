//! "Not yet" on a Merge task: the times it can snooze to.

use chrono::{DateTime, Datelike, Duration, NaiveTime, TimeZone, Utc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Snooze {
    OneHour,
    ThisAfternoon,
    Tomorrow,
    NextWeek,
}

impl Snooze {
    pub const ALL: [Snooze; 4] = [
        Snooze::OneHour,
        Snooze::ThisAfternoon,
        Snooze::Tomorrow,
        Snooze::NextWeek,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Snooze::OneHour => "In 1 hour",
            Snooze::ThisAfternoon => "At 14:00",
            Snooze::Tomorrow => "Tomorrow 09:00",
            Snooze::NextWeek => "Monday 09:00",
        }
    }

    /// When the task comes back, from local time `now`. "At 14:00" after 14:00 means tomorrow.
    pub fn until<Tz: TimeZone>(self, now: DateTime<Tz>) -> DateTime<Utc> {
        let at = |days: i64, h: u32| {
            let date = now.date_naive() + Duration::days(days);
            let t = date.and_time(NaiveTime::from_hms_opt(h, 0, 0).unwrap_or_default());
            now.timezone()
                .from_local_datetime(&t)
                .earliest()
                .map_or_else(|| now.to_utc() + Duration::hours(1), |d| d.to_utc())
        };
        match self {
            Snooze::OneHour => now.to_utc() + Duration::hours(1),
            Snooze::ThisAfternoon => {
                let today = at(0, 14);
                if today > now.to_utc() {
                    today
                } else {
                    at(1, 14)
                }
            }
            Snooze::Tomorrow => at(1, 9),
            Snooze::NextWeek => {
                let ahead = 7 - now.weekday().num_days_from_monday() as i64;
                at(ahead, 9)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    #[test]
    fn snooze_times_from_a_thursday_afternoon() {
        let nz = FixedOffset::east_opt(13 * 3600).unwrap();
        // Thursday 17 Dec 2026, 15:30 local.
        let now = nz.with_ymd_and_hms(2026, 12, 17, 15, 30, 0).unwrap();
        let local = |s: Snooze| {
            s.until(now)
                .with_timezone(&nz)
                .format("%a %d %H:%M")
                .to_string()
        };
        assert_eq!(local(Snooze::OneHour), "Thu 17 16:30");
        assert_eq!(local(Snooze::ThisAfternoon), "Fri 18 14:00");
        assert_eq!(local(Snooze::Tomorrow), "Fri 18 09:00");
        assert_eq!(local(Snooze::NextWeek), "Mon 21 09:00");
        let morning = nz.with_ymd_and_hms(2026, 12, 21, 8, 0, 0).unwrap();
        let t = Snooze::ThisAfternoon.until(morning).with_timezone(&nz);
        assert_eq!(t.format("%a %d %H:%M").to_string(), "Mon 21 14:00");
        let t = Snooze::NextWeek.until(morning).with_timezone(&nz);
        assert_eq!(t.format("%a %d %H:%M").to_string(), "Mon 28 09:00");
    }
}
