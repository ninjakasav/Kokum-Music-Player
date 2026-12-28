//! What the statistics page says.

use kokum_core::stats::{Month, Period, Span, Stats};

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

fn month_name(month: Month) -> &'static str {
    MONTHS.get(month.month as usize - 1).copied().unwrap_or_default()
}

fn month_title(month: Month) -> String {
    format!("{} {}", month_name(month), month.year)
}

pub fn title(period: Period) -> String {
    match period {
        Period::Month(month) => month_title(month),
        Period::Year(year) => year.to_string(),
        Period::Always => String::new(),
    }
}

/// With separators, such as "14,632".
pub fn number(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

pub fn plays(n: u32) -> String {
    if n == 1 { "1 play".into() } else { format!("{} plays", number(n.into())) }
}

/// Whole hours are enough once there are many.
pub fn hours(ms: u64) -> String {
    let minutes = (ms + 30_000) / 60_000;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} min"),
        (hours @ 1..=9, minutes) if minutes > 0 => format!("{hours} h {minutes} min"),
        (hours, _) => format!("{} h", number(hours)),
    }
}

/// Below a bar.
pub fn label(span: Span) -> String {
    match span {
        Span::Day(_, day) => day.to_string(),
        Span::Month(month) => month_name(month).chars().take(3).collect(),
        Span::Year(year) => year.to_string(),
    }
}

fn span_title(span: Span) -> String {
    match span {
        Span::Day(month, day) => format!("{day} {}", month_name(month)),
        Span::Month(month) => month_title(month),
        Span::Year(year) => year.to_string(),
    }
}

/// Such as "5 December: 3 plays".
pub fn bar_note(span: Span, n: u32) -> String {
    format!("{}: {}", span_title(span), plays(n))
}

/// Such as "Most: 3 plays on 5 December".
pub fn peak_note(span: Span, n: u32) -> String {
    let when = if matches!(span, Span::Day(..)) { "on" } else { "in" };
    format!("Most: {} {when} {}", plays(n), span_title(span))
}

pub fn chart_title(chart: &[(Span, u32)]) -> &'static str {
    match chart.first() {
        Some((Span::Day(..), _)) => "Plays by day",
        Some((Span::Month(_), _)) => "Plays by month",
        Some((Span::Year(_), _)) => "Plays by year",
        None => "",
    }
}

/// The highest bar, which the others are measured by. Of equals, the first one.
pub fn peak(chart: &[(Span, u32)]) -> Option<(Span, u32)> {
    chart.iter().rev().max_by_key(|(_, n)| *n).copied().filter(|(_, n)| *n > 0)
}

/// What the numbers don't say themselves.
pub fn note(stats: &Stats) -> String {
    let mut parts = vec!["Every play counts for the whole length of its track.".to_owned()];
    if let Some((month, day)) = stats.since {
        let since = format!("{day} {}", month_title(month));
        match stats.period {
            Period::Always => parts.push(format!(
                "The chart begins on {since}, with Kokum\u{2019}s play history. Everything else also counts \
                 earlier plays, as far as your servers report them."
            )),
            Period::Month(m) if m == month => {
                parts.push(format!("Kokum\u{2019}s play history begins on {since}."));
            }
            Period::Year(y) if y == month.year => {
                parts.push(format!("Kokum\u{2019}s play history begins on {since}."));
            }
            Period::Month(_) | Period::Year(_) => {}
        }
    }
    match stats.gone {
        0 => {}
        1 => parts.push("1 play is of a track that isn\u{2019}t in the library any more.".into()),
        n => parts.push(format!("{} are of tracks that aren\u{2019}t in the library any more.", plays(n))),
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const DECEMBER: Month = Month { year: 2026, month: 12 };

    #[test]
    fn numbers_are_easy_to_read() {
        assert_eq!(
            [0, 999, 1000, 14_632, 1_234_567].map(number),
            ["0", "999", "1,000", "14,632", "1,234,567"]
        );
        assert_eq!([0, 1, 1200].map(plays), ["0 plays", "1 play", "1,200 plays"]);
        let minutes = |m: u64| hours(m * 60_000);
        assert_eq!(
            [0, 59, 60, 200, 599, 605, 1204 * 60].map(minutes),
            ["0 min", "59 min", "1 h", "3 h 20 min", "9 h 59 min", "10 h", "1,204 h"]
        );
        // Rounded as a whole, not the minutes alone.
        assert_eq!(hours(3_599_000), "1 h");
    }

    #[test]
    fn bars_say_what_they_are() {
        let day = Span::Day(DECEMBER, 5);
        let month = Span::Month(DECEMBER);
        assert_eq!([label(day), label(month), label(Span::Year(2026))], ["5", "Dec", "2026"]);
        assert_eq!(bar_note(day, 1), "5 December: 1 play");
        assert_eq!(bar_note(month, 30), "December 2026: 30 plays");
        assert_eq!(peak_note(day, 3), "Most: 3 plays on 5 December");
        assert_eq!(peak_note(month, 3), "Most: 3 plays in December 2026");
        assert_eq!(chart_title(&[(day, 0)]), "Plays by day");
    }

    #[test]
    fn the_peak_is_the_first_of_the_highest() {
        let chart = [1, 4, 0, 4].iter().zip(1..).map(|(n, day)| (Span::Day(DECEMBER, day), *n));
        let chart: Vec<_> = chart.collect();
        assert_eq!(peak(&chart), Some(chart[1]));
        assert_eq!((peak(&chart[2..3]), peak(&[])), (None, None));
    }

    #[test]
    fn the_note_says_what_is_missing() {
        let mut stats = Stats {
            period: Period::Month(DECEMBER),
            now: DECEMBER,
            since: Some((DECEMBER, 27)),
            plays: 5,
            gone: 1,
            heard_ms: 0,
            tracks: 4,
            artists: 4,
            chart: Vec::new(),
            top_artists: Vec::new(),
            top_albums: Vec::new(),
            top_tracks: Vec::new(),
            top_genres: Vec::new(),
        };
        let first = note(&stats);
        assert!(first.contains("begins on 27 December 2026.") && first.contains("1 play is of a track"));
        stats.gone = 0;
        stats.period = Period::Year(2027);
        assert_eq!(note(&stats), "Every play counts for the whole length of its track.");
        stats.period = Period::Always;
        assert!(note(&stats).contains("as far as your servers report them"));
    }
}
