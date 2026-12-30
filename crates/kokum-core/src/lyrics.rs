//! Lyrics, with or without times, and the LRC format that they often come in.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::{Result, now};

/// One line. Lines that are sung at the same time, such as a translation, are one with a line break.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LyricsLine {
    /// When it begins. Either every line has a time or none.
    pub ms: Option<u64>,
    pub text: String,
}

/// When the first and the last line begin, which tells whether lyrics have changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub first: u64,
    pub last: u64,
}

/// A correction by the user, with what it takes to find the track's files. The names are those in the file
/// that [`export`] writes, which other programs read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Offset {
    /// To be added to every time.
    pub offset_ms: i64,
    /// Those of the lyrics that it is for; `None` if they weren't shown since this is kept.
    pub first_line_ms: Option<i64>,
    pub last_line_ms: Option<i64>,
    pub source: String,
    pub source_kind: String,
    /// What the source calls the track: a server's id, or the path in the folder.
    pub id: String,
    /// The music file, if the source is a folder.
    pub path: Option<PathBuf>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub disc: Option<i64>,
    pub track: Option<i64>,
    pub year: Option<i64>,
    pub duration_ms: i64,
}

/// Writes the offsets as JSON.
pub fn export(offsets: &[Offset], path: &Path) -> Result<()> {
    #[derive(Serialize)]
    struct File<'a> {
        format: &'a str,
        version: u32,
        exported_at: i64,
        offsets: &'a [Offset],
    }
    let file = File { format: "kokum-lyrics-offsets", version: 1, exported_at: now(), offsets };
    Ok(std::fs::write(path, serde_json::to_string_pretty(&file)? + "\n")?)
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lyrics {
    pub lines: Vec<LyricsLine>,
}

impl Lyrics {
    /// `None` if there is nothing to read in them. The lines can come in any order.
    pub fn new(mut lines: Vec<LyricsLine>) -> Option<Self> {
        for line in &mut lines {
            line.text = line.text.trim().to_owned();
        }
        if lines.iter().all(|l| l.text.is_empty()) {
            return None;
        }
        let first = lines.iter().find_map(|l| l.ms);
        // Some have a time at every line, but always the same one.
        let timed = lines.iter().any(|l| l.ms.is_some() && l.ms != first)
            || lines.len() == 1 && first.is_some_and(|ms| ms > 0);
        Some(Self { lines: if timed { with_times(lines) } else { without_times(lines) } })
    }

    /// Reads LRC, or plain text.
    pub fn parse(text: &str) -> Option<Self> {
        let mut lines = Vec::new();
        let mut offset = 0;
        for line in text.trim_start_matches('\u{feff}').lines() {
            let mut rest = line.trim();
            let mut times = Vec::new();
            let mut about = false;
            while let Some((tag, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
                if let Some(ms) = time(tag) {
                    times.push(ms);
                } else if let Some((key, value)) = metadata(tag) {
                    about = true;
                    if key.eq_ignore_ascii_case("offset") {
                        offset = value.trim().parse().unwrap_or(0);
                    }
                } else {
                    // Such as "[Chorus]".
                    break;
                }
                rest = after.trim_start();
            }
            let text = without_word_times(rest);
            if times.is_empty() && !(about && text.trim().is_empty()) {
                lines.push(LyricsLine { ms: None, text });
            } else {
                // A refrain has one time for each repetition.
                lines.extend(times.into_iter().map(|ms| LyricsLine { ms: Some(ms), text: text.clone() }));
            }
        }
        Self::new(lines).map(|lyrics| lyrics.earlier(offset))
    }

    /// Lets every line begin this much earlier, or later if it is negative.
    #[must_use]
    pub fn earlier(mut self, offset: i64) -> Self {
        for ms in self.lines.iter_mut().filter_map(|l| l.ms.as_mut()) {
            *ms = ms.saturating_add_signed(offset.saturating_neg());
        }
        self
    }

    pub fn has_times(&self) -> bool {
        self.lines.first().is_some_and(|l| l.ms.is_some())
    }

    /// `None` for lyrics without times.
    pub fn span(&self) -> Option<Span> {
        Some(Span { first: self.lines.first()?.ms?, last: self.lines.last()?.ms? })
    }

    /// The line that is sung at this time; none before the first.
    pub fn line_at(&self, ms: u64) -> Option<usize> {
        if !self.has_times() {
            return None;
        }
        self.lines.partition_point(|l| l.ms.is_some_and(|begin| begin <= ms)).checked_sub(1)
    }
}

/// In order, with one line for each time. One without a time goes on from the line before it.
fn with_times(lines: Vec<LyricsLine>) -> Vec<LyricsLine> {
    let mut last = 0;
    let mut lines: Vec<_> = lines
        .into_iter()
        // An empty line with a time is a pause; without one it is only a gap in the text.
        .filter(|l| l.ms.is_some() || !l.text.is_empty())
        .map(|l| {
            last = l.ms.unwrap_or(last);
            (last, l.text)
        })
        .collect();
    lines.sort_by_key(|l| l.0);
    let mut merged: Vec<LyricsLine> = Vec::new();
    for (ms, text) in lines {
        match merged.last_mut().filter(|l| l.ms == Some(ms)) {
            Some(line) if line.text.is_empty() => line.text = text,
            Some(line) if !text.is_empty() => line.text = format!("{}\n{text}", line.text),
            Some(_) => {}
            None => merged.push(LyricsLine { ms: Some(ms), text }),
        }
    }
    merged
}

/// Without empty lines at both ends.
fn without_times(lines: Vec<LyricsLine>) -> Vec<LyricsLine> {
    let end = lines.iter().rposition(|l| !l.text.is_empty()).map_or(0, |last| last + 1);
    let text = lines.into_iter().take(end).map(|l| l.text).skip_while(String::is_empty);
    text.map(|text| LyricsLine { ms: None, text }).collect()
}

/// `01:02.34`, also with a colon or with one to three decimals, or without any.
fn time(tag: &str) -> Option<u64> {
    let (minutes, rest) = tag.trim().split_once(':')?;
    let (seconds, part) = rest.split_once(['.', ':']).unwrap_or((rest, ""));
    let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    if minutes.is_empty() || seconds.is_empty() || ![minutes, seconds, part].into_iter().all(digits) {
        return None;
    }
    let part: u64 = format!("{part:0<3}").get(..3)?.parse().ok()?;
    let (minutes, seconds): (u32, u32) = (minutes.parse().ok()?, seconds.parse().ok()?);
    Some((u64::from(minutes) * 60 + u64::from(seconds)) * 1000 + part)
}

/// `ar:Somebody`: a word and a value. What singers do is no such word: `Verse 1: Ann`.
fn metadata(tag: &str) -> Option<(&str, &str)> {
    const KNOWN: &[&str] =
        &["ar", "al", "ti", "au", "by", "re", "ve", "la", "lr", "tool", "length", "offset", "id", "encoding"];
    let (key, value) = tag.split_once(':')?;
    KNOWN.iter().any(|k| k.eq_ignore_ascii_case(key.trim())).then_some((key.trim(), value))
}

/// Some files have a time for every word: `<00:12.34>`.
fn without_word_times(line: &str) -> String {
    let mut text = String::new();
    let mut rest = line;
    while let Some((before, after)) = rest.split_once('<') {
        text.push_str(before);
        match after.split_once('>').filter(|(tag, _)| time(tag).is_some()) {
            Some((_, after)) => rest = after,
            None => {
                text.push('<');
                rest = after;
            }
        }
    }
    text.push_str(rest);
    // Where a time stood between two spaces.
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Vec<(Option<u64>, String)> {
        let lyrics = Lyrics::parse(text).unwrap_or_default();
        lyrics.lines.into_iter().map(|l| (l.ms, l.text)).collect()
    }

    fn timed(lines: &[(u64, &str)]) -> Vec<(Option<u64>, String)> {
        lines.iter().map(|(ms, text)| (Some(*ms), (*text).to_owned())).collect()
    }

    #[test]
    fn times_come_in_many_forms() {
        let text = "\u{feff}[ar:Ann]\r\n[ti: One]\r\n[00:01.5]a\r\n[00:02.25] b \r\n[0:03.125]c\r\n[00:04]d\n[01:05:50]e\n[100:00.00]f";
        let expected =
            timed(&[(1500, "a"), (2250, "b"), (3125, "c"), (4000, "d"), (65_500, "e"), (6_000_000, "f")]);
        assert_eq!(read(text), expected);
        // Not a time.
        for tag in ["", ":", "1:", ":1", "a:01", "00:1a", "-1:00", "99999999999:00", "00:01.\u{e9}"] {
            assert_eq!(time(tag), None, "{tag}");
        }
    }

    #[test]
    fn refrains_translations_and_pauses() {
        let text = "[00:10.00][00:30.00]Refrain\n[00:20.00]Verse\n[00:20.00]Strophe\n[00:25.00]\nstray";
        let expected =
            [(10_000, "Refrain"), (20_000, "Verse\nStrophe"), (25_000, "stray"), (30_000, "Refrain")];
        assert_eq!(read(text), timed(&expected));
        let pause = "[00:01.00]a\n\n[00:02.00]\n[00:03.00]b";
        assert_eq!(read(pause), timed(&[(1000, "a"), (2000, ""), (3000, "b")]));
        let words = "[00:01.00]<00:01.00> One <00:01.50> two\n[00:02.00]I <3 you";
        assert_eq!(read(words), timed(&[(1000, "One two"), (2000, "I <3 you")]));
    }

    #[test]
    fn offsets_move_every_line() {
        assert_eq!(read("[offset:+500]\n[00:00.20]a\n[00:02.00]b"), timed(&[(0, "a"), (1500, "b")]));
        assert_eq!(read("[00:01.00]a\n[00:02.00]b\n[offset:-500]"), timed(&[(1500, "a"), (2500, "b")]));
        assert_eq!(read("[offset:soon]\n[00:01.00]a\n[00:02.00]b"), timed(&[(1000, "a"), (2000, "b")]));
    }

    #[test]
    fn plain_text_stays_as_it_is() {
        let plain = |lines: &[&str]| lines.iter().map(|l| (None, (*l).to_owned())).collect::<Vec<_>>();
        let text = "\n\n[Verse 1: Ann]\nOne\n\n[Chorus] Two\n\n";
        assert_eq!(read(text), plain(&["[Verse 1: Ann]", "One", "", "[Chorus] Two"]));
        // Times that say nothing.
        assert_eq!(read("[00:00.00]One\n[00:00.00]Two"), plain(&["One", "Two"]));
        for nothing in ["", " \n ", "[ar:Ann]\n[00:01.00]\n[00:02.00]"] {
            assert_eq!(Lyrics::parse(nothing), None);
        }
    }

    #[test]
    fn the_line_at_a_time() {
        let lyrics = Lyrics::parse("[00:01.00]a\n[00:02.00]b\n[00:03.00]c").unwrap();
        let at = [0, 999, 1000, 1999, 2000, 3000, 900_000].map(|ms| lyrics.line_at(ms));
        assert_eq!(at, [None, None, Some(0), Some(0), Some(1), Some(2), Some(2)]);
        assert_eq!(Lyrics::parse("a\nb").unwrap().line_at(5000), None);
    }
}
