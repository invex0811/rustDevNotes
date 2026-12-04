//! Moments in time as stored in the database and in Google Sheets.

use std::fmt;

use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
use time::{OffsetDateTime, UtcOffset};

/// A moment in UTC with millisecond precision.
///
/// Written as ISO 8601 exactly like JavaScript's `toISOString()`
/// (`2026-12-03T10:15:30.123Z`), so values from the web version compare as
/// equal and sort the same way as text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(OffsetDateTime);

impl Timestamp {
    pub fn now() -> Self {
        Self::from_datetime(OffsetDateTime::now_utc())
    }

    /// Converts to UTC and drops everything below a millisecond.
    pub fn from_datetime(datetime: OffsetDateTime) -> Self {
        let utc = datetime.to_offset(UtcOffset::UTC);
        let millis = utc.millisecond();
        Self(utc.replace_millisecond(millis).unwrap_or(utc))
    }

    pub fn from_unix_millis(millis: i64) -> Option<Self> {
        let nanos = i128::from(millis) * 1_000_000;
        OffsetDateTime::from_unix_timestamp_nanos(nanos)
            .ok()
            .map(Self::from_datetime)
    }

    /// Parses any RFC 3339 / ISO 8601 date-time with an offset.
    pub fn parse(text: &str) -> Option<Self> {
        OffsetDateTime::parse(text.trim(), &Rfc3339)
            .ok()
            .map(Self::from_datetime)
    }

    pub fn to_iso(self) -> String {
        let format = format_description!(
            "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]Z"
        );
        self.0
            .format(&format)
            .unwrap_or_else(|_| self.0.unix_timestamp().to_string())
    }

    pub fn datetime(self) -> OffsetDateTime {
        self.0
    }

    pub fn unix_millis(self) -> i64 {
        i64::try_from(self.0.unix_timestamp_nanos() / 1_000_000).unwrap_or(i64::MAX)
    }

    /// The same moment shifted by `millis` milliseconds (negative is earlier).
    pub fn add_millis(self, millis: i64) -> Self {
        Self(self.0 + time::Duration::milliseconds(millis))
    }

    /// The same moment `days` whole days earlier.
    pub fn days_before(self, days: i64) -> Self {
        Self(self.0 - time::Duration::days(days))
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_iso())
    }
}

/// How a note date reads on a card: "сегодня", "вчера", "12 ноя" or
/// "3 ноя 2025". The words themselves belong to the interface strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteDay {
    Today,
    Yesterday,
    /// A day of the current year: day of month and month number (1–12).
    ThisYear {
        day: u8,
        month: u8,
    },
    /// A day of another year.
    OtherYear {
        day: u8,
        month: u8,
        year: i32,
    },
}

/// Classifies `moment` relative to `now`, both seen in the local `offset`.
pub fn note_day(moment: Timestamp, now: Timestamp, offset: UtcOffset) -> NoteDay {
    let date = moment.0.to_offset(offset).date();
    let today = now.0.to_offset(offset).date();
    match (today - date).whole_days() {
        0 => NoteDay::Today,
        1 => NoteDay::Yesterday,
        _ if date.year() == today.year() => NoteDay::ThisYear {
            day: date.day(),
            month: u8::from(date.month()),
        },
        _ => NoteDay::OtherYear {
            day: date.day(),
            month: u8::from(date.month()),
            year: date.year(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{datetime, offset};

    #[test]
    fn writes_iso_with_milliseconds_like_javascript() {
        let ts = Timestamp::from_datetime(datetime!(2026-12-03 10:15:30.123456 +03:00));
        assert_eq!(ts.to_iso(), "2026-12-03T07:15:30.123Z");
    }

    #[test]
    fn parses_what_it_writes_and_web_values() {
        let ts = Timestamp::parse("2026-11-19T09:46:06.000Z").expect("valid");
        assert_eq!(ts.to_iso(), "2026-11-19T09:46:06.000Z");
        let no_millis = Timestamp::parse("2026-11-19T09:46:06Z").expect("valid");
        assert_eq!(no_millis, ts);
        assert_eq!(Timestamp::parse(&ts.to_iso()), Some(ts));
        assert_eq!(Timestamp::parse("вчера"), None);
    }

    #[test]
    fn iso_text_order_matches_time_order() {
        let a = Timestamp::parse("2026-01-02T00:00:00.000Z").expect("valid");
        let b = Timestamp::parse("2026-01-10T00:00:00.000Z").expect("valid");
        assert!(a < b);
        assert!(a.to_iso() < b.to_iso());
    }

    #[test]
    fn unix_millis_round_trip() {
        let ts = Timestamp::parse("2026-12-03T07:15:30.123Z").expect("valid");
        assert_eq!(Timestamp::from_unix_millis(ts.unix_millis()), Some(ts));
    }

    #[test]
    fn note_day_uses_local_calendar_days() {
        let msk = offset!(+3);
        let now = Timestamp::from_datetime(datetime!(2026-12-03 00:30 +03:00));
        let late_yesterday = Timestamp::from_datetime(datetime!(2026-12-02 23:50 +03:00));
        let same_day = Timestamp::from_datetime(datetime!(2026-12-03 00:05 +03:00));
        assert_eq!(note_day(same_day, now, msk), NoteDay::Today);
        assert_eq!(note_day(late_yesterday, now, msk), NoteDay::Yesterday);

        let november = Timestamp::from_datetime(datetime!(2026-11-12 12:00 +03:00));
        assert_eq!(
            note_day(november, now, msk),
            NoteDay::ThisYear { day: 12, month: 11 }
        );

        let last_year = Timestamp::from_datetime(datetime!(2025-11-03 12:00 +03:00));
        assert_eq!(
            note_day(last_year, now, msk),
            NoteDay::OtherYear {
                day: 3,
                month: 11,
                year: 2025
            }
        );
    }
}
