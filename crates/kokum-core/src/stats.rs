//! What was heard in a month, a year or always. `db/stats.rs` counts; the calendar is here.

use std::fmt;

use crate::{Group, LibraryTrack};

/// "Always" shows months until there are more than this, then years.
const MOST_MONTHS: usize = 24;

/// A month of a year; `month` is 1 to 12.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Month {
    pub year: i32,
    pub month: u32,
}

impl Month {
    fn number(self) -> i32 {
        self.year * 12 + self.month as i32 - 1
    }

    /// So many months later, or earlier.
    #[must_use]
    pub fn moved(self, by: i32) -> Self {
        let number = self.number() + by;
        Self { year: number.div_euclid(12), month: number.rem_euclid(12) as u32 + 1 }
    }

    fn days(self) -> u32 {
        let leap = self.year % 4 == 0 && (self.year % 100 != 0 || self.year % 400 == 0);
        match self.month {
            2 if leap => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Month(Month),
    Year(i32),
    Always,
}

impl Period {
    /// Its first day and the first one after it, as `2026-12-01`. In the time zone of this computer.
    pub(crate) fn limits(self) -> Option<(String, String)> {
        let (first, end) = match self {
            Self::Month(month) => (month, month.moved(1)),
            Self::Year(year) => (Month { year, month: 1 }, Month { year: year + 1, month: 1 }),
            Self::Always => return None,
        };
        Some((Span::Day(first, 1).to_string(), Span::Day(end, 1).to_string()))
    }

    /// The one before, unless nothing was heard yet.
    pub fn before(self, first: Month) -> Option<Self> {
        match self {
            Self::Month(month) => (month > first).then(|| Self::Month(month.moved(-1))),
            Self::Year(year) => (year > first.year).then_some(Self::Year(year - 1)),
            Self::Always => None,
        }
    }

    /// The one after, unless that is in the future.
    pub fn after(self, now: Month) -> Option<Self> {
        match self {
            Self::Month(month) => (month < now).then(|| Self::Month(month.moved(1))),
            Self::Year(year) => (year < now.year).then_some(Self::Year(year + 1)),
            Self::Always => None,
        }
    }

    /// The parts that a chart shows, without gaps. `first` is the month of the first play.
    pub fn spans(self, first: Month, now: Month) -> Vec<Span> {
        match self {
            Self::Month(month) => (1..=month.days()).map(|day| Span::Day(month, day)).collect(),
            Self::Year(year) => (1..=12).map(|month| Span::Month(Month { year, month })).collect(),
            Self::Always => {
                let months: Vec<_> =
                    (0..=now.number() - first.number()).map(|n| Span::Month(first.moved(n))).collect();
                if months.len() <= MOST_MONTHS {
                    months
                } else {
                    (first.year..=now.year).map(Span::Year).collect()
                }
            }
        }
    }
}

/// A bar of the chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Span {
    Day(Month, u32),
    Month(Month),
    Year(i32),
}

impl Span {
    /// How SQLite writes a time so that it equals the `Display` of its span.
    pub(crate) fn format(self) -> &'static str {
        match self {
            Self::Day(..) => "%Y-%m-%d",
            Self::Month(_) => "%Y-%m",
            Self::Year(_) => "%Y",
        }
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Day(Month { year, month }, day) => write!(f, "{year:04}-{month:02}-{day:02}"),
            Self::Month(Month { year, month }) => write!(f, "{year:04}-{month:02}"),
            Self::Year(year) => write!(f, "{year:04}"),
        }
    }
}

/// With how often each was played, most first.
pub type Top<T> = Vec<(T, u32)>;

#[derive(Debug, Clone, PartialEq)]
pub struct Stats {
    pub period: Period,
    /// This month.
    pub now: Month,
    /// The day of the first play in the history. Older ones are only in the tracks' counts, which "always"
    /// uses for everything but the chart.
    pub since: Option<(Month, u32)>,
    pub plays: u32,
    /// How many of them are of tracks that the library doesn't have any more. Nothing else counts them.
    pub gone: u32,
    /// Every play counts for the whole length of its track.
    pub heard_ms: u64,
    /// Different ones.
    pub tracks: u32,
    pub artists: u32,
    pub chart: Vec<(Span, u32)>,
    pub top_artists: Top<Group>,
    pub top_albums: Top<Group>,
    pub top_tracks: Top<LibraryTrack>,
    pub top_genres: Top<Group>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn month(year: i32, month: u32) -> Month {
        Month { year, month }
    }

    #[test]
    fn periods_have_limits_across_years() {
        let limits = |p: Period| p.limits().unwrap();
        assert_eq!(limits(Period::Month(month(2026, 12))), ("2026-12-01".into(), "2027-01-01".into()));
        assert_eq!(limits(Period::Year(2026)), ("2026-01-01".into(), "2027-01-01".into()));
        assert_eq!(Period::Always.limits(), None);
        assert_eq!([month(2027, 1).moved(-1), month(2026, 12).moved(13)], [month(2026, 12), month(2028, 1)]);
    }

    #[test]
    fn going_back_ends_with_the_first_play_and_on_with_today() {
        let (first, now) = (month(2026, 11), month(2027, 1));
        let december = Period::Month(month(2026, 12));
        assert_eq!(december.before(first), Some(Period::Month(first)));
        assert_eq!(Period::Month(first).before(first), None);
        assert_eq!(december.after(now), Some(Period::Month(now)));
        assert_eq!(Period::Month(now).after(now), None);
        assert_eq!(Period::Year(2027).before(first), Some(Period::Year(2026)));
        assert_eq!((Period::Year(2026).before(first), Period::Year(2027).after(now)), (None, None));
        assert_eq!((Period::Always.before(first), Period::Always.after(now)), (None, None));
    }

    #[test]
    fn a_chart_has_no_gaps() {
        let (first, now) = (month(2026, 11), month(2027, 1));
        let spans = |p: Period| p.spans(first, now).iter().map(ToString::to_string).collect::<Vec<_>>();
        let days = |year, m| Period::Month(month(year, m)).spans(first, now).len();
        assert_eq!(
            [days(2027, 2), days(2028, 2), days(2100, 2), days(2027, 4), days(2027, 7)],
            [28, 29, 28, 30, 31]
        );
        assert_eq!(spans(Period::Year(2026)).len(), 12);
        assert_eq!(spans(Period::Always), ["2026-11", "2026-12", "2027-01"]);
        let years = Period::Always.spans(month(2024, 12), now);
        assert_eq!(years, [Span::Year(2024), Span::Year(2025), Span::Year(2026), Span::Year(2027)]);
        // The clock was wrong once.
        assert!(Period::Always.spans(now, first).is_empty());
    }
}
