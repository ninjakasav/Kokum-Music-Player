//! The rules of a smart playlist as the editor shows them: one row each, whose texts the user types.

use kokum_core::smart::{Condition, NumberField, Rules, SmartSort, TextField, TextTest, TimeField};

/// What a rule is about, in the order of the editor's list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Subject {
    Text(TextField),
    Language,
    Number(NumberField),
    Time(TimeField),
    Favorite,
    Source,
}

pub const SUBJECTS: [(Subject, &str); 12] = [
    (Subject::Text(TextField::Title), "Title"),
    (Subject::Text(TextField::Artist), "Artist"),
    (Subject::Text(TextField::Album), "Album"),
    (Subject::Text(TextField::Genre), "Genre"),
    (Subject::Language, "Language"),
    (Subject::Number(NumberField::Year), "Year"),
    (Subject::Number(NumberField::Length), "Length"),
    (Subject::Number(NumberField::Plays), "Play count"),
    (Subject::Time(TimeField::Added), "Added"),
    (Subject::Time(TimeField::Played), "Last played"),
    (Subject::Favorite, "Favorite"),
    (Subject::Source, "Source"),
];

/// With the direction that they begin with.
pub const SORTS: [(SmartSort, &str, bool); 8] = [
    (SmartSort::Title, "Title", false),
    (SmartSort::Artist, "Artist", false),
    (SmartSort::Album, "Album", false),
    (SmartSort::Year, "Year", true),
    (SmartSort::Plays, "Play count", true),
    (SmartSort::Added, "Date added", true),
    (SmartSort::Played, "Last played", true),
    (SmartSort::Random, "Random, new every day", false),
];

const NEVER: usize = 2;

/// The languages and sources that a rule can name, with what they are called.
#[derive(Debug, Clone, Default)]
pub struct Choices {
    pub languages: Vec<(String, String)>,
    pub sources: Vec<(i64, String)>,
}

impl Choices {
    /// Also those that the rules name, but the library no longer has.
    pub fn with(mut self, rules: &Rules) -> Self {
        for condition in &rules.conditions {
            match condition {
                Condition::Language { code, .. } if self.languages.iter().all(|(c, _)| c != code) => {
                    self.languages.push((code.clone(), kokum_core::facts::language_name(code)));
                }
                Condition::Source { id, .. } if self.sources.iter().all(|(s, _)| s != id) => {
                    self.sources.push((*id, "A removed source".into()));
                }
                _ => {}
            }
        }
        self
    }
}

/// How a rule's value is entered.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Input {
    Text,
    Range,
    Days,
    Choice,
    Nothing,
}

/// One row of the editor.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    /// The places in the lists that are offered.
    pub subject: usize,
    pub test: usize,
    pub choice: usize,
    /// A text, a number of days, or where a range begins.
    pub text: String,
    pub to: String,
}

impl Draft {
    pub fn new(subject: usize) -> Self {
        Self { subject, test: 0, choice: 0, text: String::new(), to: String::new() }
    }

    fn about(&self) -> Subject {
        SUBJECTS[self.subject.min(SUBJECTS.len() - 1)].0
    }

    /// Whether what was entered also makes sense for the other subject.
    pub fn change_subject(&mut self, subject: usize) {
        let before = self.input();
        let new = Self::new(subject);
        if before == new.input() && before == Input::Text {
            self.subject = subject;
        } else {
            *self = new;
        }
    }

    pub fn tests(&self) -> &'static [&'static str] {
        match self.about() {
            Subject::Text(_) => &["contains", "is", "is not"],
            Subject::Language | Subject::Source => &["is", "is not"],
            Subject::Number(_) => &[],
            Subject::Time(TimeField::Added) => &["in the last", "not in the last"],
            Subject::Time(TimeField::Played) => &["in the last", "not in the last", "never"],
            Subject::Favorite => &["yes", "no"],
        }
    }

    pub fn input(&self) -> Input {
        match self.about() {
            Subject::Text(_) => Input::Text,
            Subject::Language | Subject::Source => Input::Choice,
            Subject::Number(_) => Input::Range,
            Subject::Time(_) if self.test == NEVER => Input::Nothing,
            Subject::Time(_) => Input::Days,
            Subject::Favorite => Input::Nothing,
        }
    }

    pub fn choices(&self, choices: &Choices) -> Vec<String> {
        match self.about() {
            Subject::Language => choices.languages.iter().map(|(_, name)| name.clone()).collect(),
            Subject::Source => choices.sources.iter().map(|(_, name)| name.clone()).collect(),
            _ => Vec::new(),
        }
    }

    pub fn unit(&self) -> &'static str {
        match self.about() {
            Subject::Number(NumberField::Length) => "minutes",
            Subject::Number(NumberField::Plays) => "plays",
            Subject::Time(_) => "days",
            _ => "",
        }
    }

    fn of(condition: &Condition, choices: &Choices) -> Self {
        let about = |subject: Subject| {
            Self::new(SUBJECTS.iter().position(|(s, _)| *s == subject).unwrap_or_default())
        };
        let not = |is: bool| usize::from(!is);
        match condition {
            Condition::Text { field, test, text } => {
                let test = match test {
                    TextTest::Contains => 0,
                    TextTest::Is => 1,
                    TextTest::IsNot => 2,
                };
                Self { test, text: text.clone(), ..about(Subject::Text(*field)) }
            }
            Condition::Language { code, is } => {
                let choice = choices.languages.iter().position(|(c, _)| c == code).unwrap_or_default();
                Self { test: not(*is), choice, ..about(Subject::Language) }
            }
            Condition::Number { field, from, to } => {
                let write = |n: &Option<i64>| match (n, field) {
                    (None, _) => String::new(),
                    (Some(n), NumberField::Length) if n % 60 != 0 => format!("{}:{:02}", n / 60, n % 60),
                    (Some(n), NumberField::Length) => (n / 60).to_string(),
                    (Some(n), _) => n.to_string(),
                };
                Self { text: write(from), to: write(to), ..about(Subject::Number(*field)) }
            }
            Condition::Time { field, days, within } => {
                Self { test: not(*within), text: days.to_string(), ..about(Subject::Time(*field)) }
            }
            Condition::NeverPlayed => Self { test: NEVER, ..about(Subject::Time(TimeField::Played)) },
            Condition::Favorite(favorite) => Self { test: not(*favorite), ..about(Subject::Favorite) },
            Condition::Source { id, is } => {
                let choice = choices.sources.iter().position(|(s, _)| s == id).unwrap_or_default();
                Self { test: not(*is), choice, ..about(Subject::Source) }
            }
        }
    }

    /// Or what is missing.
    fn condition(&self, choices: &Choices) -> Result<Condition, String> {
        let name = SUBJECTS[self.subject.min(SUBJECTS.len() - 1)].1;
        let text = self.text.trim();
        let is = self.test == 0;
        Ok(match self.about() {
            Subject::Text(_) if text.is_empty() => return Err(format!("{name} needs a text")),
            Subject::Text(field) => {
                let test = [TextTest::Contains, TextTest::Is, TextTest::IsNot][self.test.min(2)];
                Condition::Text { field, test, text: text.into() }
            }
            Subject::Language => {
                let (code, _) = choices.languages.get(self.choice).ok_or("Kokum knows no language here")?;
                Condition::Language { code: code.clone(), is }
            }
            Subject::Source => {
                let (id, _) = choices.sources.get(self.choice).ok_or("There is no source")?;
                Condition::Source { id: *id, is }
            }
            Subject::Number(field) => {
                let (from, to) = (number(field, text), number(field, self.to.trim()));
                let (Ok(from), Ok(to)) = (from, to) else {
                    let example = if field == NumberField::Length { ", such as 3 or 3:30" } else { "" };
                    return Err(format!("{name} needs numbers{example}"));
                };
                match (from, to) {
                    (None, None) => return Err(format!("{name} needs a number")),
                    (Some(from), Some(to)) if from > to => {
                        return Err(format!("{name}: the first number is the larger one"));
                    }
                    _ => Condition::Number { field, from, to },
                }
            }
            Subject::Time(_) if self.test == NEVER => Condition::NeverPlayed,
            Subject::Time(field) => {
                let days = text.parse().ok().filter(|days| *days > 0);
                let days = days.ok_or_else(|| format!("{name} needs a number of days"))?;
                Condition::Time { field, days, within: is }
            }
            Subject::Favorite => Condition::Favorite(is),
        })
    }

    fn describe(&self, choices: &Choices) -> String {
        let name = SUBJECTS[self.subject.min(SUBJECTS.len() - 1)].1;
        let test = self.tests().get(self.test).copied().unwrap_or_default();
        match self.input() {
            Input::Text => format!("{name} {test} \u{201c}{}\u{201d}", self.text),
            Input::Choice => {
                format!("{name} {test} {}", self.choices(choices).get(self.choice).map_or("", String::as_str))
            }
            Input::Range => {
                let range = match (self.text.as_str(), self.to.as_str()) {
                    (from, "") => format!("from {from}"),
                    ("", to) => format!("up to {to}"),
                    (from, to) if from == to => from.to_owned(),
                    (from, to) => format!("{from} to {to}"),
                };
                format!("{name} {range} {}", self.unit()).trim_end().to_owned()
            }
            Input::Days => format!("{name} {test} {} days", self.text),
            Input::Nothing if self.about() == Subject::Favorite && self.test == 0 => "Favorite".into(),
            Input::Nothing if self.about() == Subject::Favorite => "Not a favorite".into(),
            Input::Nothing => "Never played".into(),
        }
    }
}

/// Lengths are in minutes, such as "3" or "3:30".
fn number(field: NumberField, text: &str) -> Result<Option<i64>, ()> {
    let read = |text: &str| text.parse::<u32>().map(i64::from).map_err(|_| ());
    match (field, text.split_once(':')) {
        _ if text.is_empty() => Ok(None),
        (NumberField::Length, Some((minutes, seconds))) => {
            let seconds = read(seconds).ok().filter(|s| *s < 60).ok_or(())?;
            Ok(Some(read(minutes)? * 60 + seconds))
        }
        (NumberField::Length, None) => Ok(Some(read(text)? * 60)),
        _ => read(text).map(Some),
    }
}

pub fn drafts(rules: &Rules, choices: &Choices) -> Vec<Draft> {
    rules.conditions.iter().map(|c| Draft::of(c, choices)).collect()
}

/// Or what the first incomplete one is missing.
pub fn conditions(drafts: &[Draft], choices: &Choices) -> Result<Vec<Condition>, String> {
    drafts.iter().map(|d| d.condition(choices)).collect()
}

/// An empty text is no limit.
pub fn limit(text: &str) -> Result<Option<u32>, String> {
    match text.trim() {
        "" => Ok(None),
        text => match text.parse() {
            Ok(limit) if limit > 0 => Ok(Some(limit)),
            _ => Err("The limit needs a number".into()),
        },
    }
}

/// Such as "Language is Hindi · Year 1990 to 1999 · 50 tracks".
pub fn describe(rules: &Rules, choices: &Choices) -> String {
    let drafts: Vec<_> = drafts(rules, choices).iter().map(|d| d.describe(choices)).collect();
    let rows = if drafts.is_empty() {
        "Every track".to_owned()
    } else {
        drafts.join(if rules.all { "  \u{b7}  " } else { "  or  " })
    };
    match rules.limit {
        Some(limit) => format!("{rows}  \u{b7}  At most {}", crate::model::count(limit as usize)),
        None => rows,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn choices() -> Choices {
        Choices {
            languages: vec![("en".into(), "English".into()), ("hi".into(), "Hindi".into())],
            sources: vec![(3, "Home".into())],
        }
    }

    fn every_kind() -> Vec<Condition> {
        let number = |field, from, to| Condition::Number { field, from, to };
        vec![
            Condition::Text { field: TextField::Genre, test: TextTest::IsNot, text: "Pop".into() },
            Condition::Language { code: "hi".into(), is: true },
            Condition::Language { code: "ta".into(), is: false },
            number(NumberField::Year, Some(1990), Some(1999)),
            number(NumberField::Length, Some(210), None),
            number(NumberField::Length, None, Some(300)),
            number(NumberField::Plays, Some(5), Some(5)),
            Condition::Time { field: TimeField::Added, days: 30, within: true },
            Condition::Time { field: TimeField::Played, days: 7, within: false },
            Condition::NeverPlayed,
            Condition::Favorite(true),
            Condition::Favorite(false),
            Condition::Source { id: 3, is: false },
            Condition::Source { id: 9, is: true },
        ]
    }

    #[test]
    fn rules_come_back_from_the_editor_as_they_were() {
        let rules = Rules { conditions: every_kind(), limit: Some(50), ..Rules::default() };
        let choices = choices().with(&rules);
        let drafts = drafts(&rules, &choices);
        assert_eq!(conditions(&drafts, &choices).unwrap(), rules.conditions);
        assert_eq!(
            describe(&rules, &choices).split("  \u{b7}  ").collect::<Vec<_>>(),
            [
                "Genre is not \u{201c}Pop\u{201d}",
                "Language is Hindi",
                "Language is not Tamil",
                "Year 1990 to 1999",
                "Length from 3:30 minutes",
                "Length up to 5 minutes",
                "Play count 5 plays",
                "Added in the last 30 days",
                "Last played not in the last 7 days",
                "Never played",
                "Favorite",
                "Not a favorite",
                "Source is not Home",
                "Source is A removed source",
                "At most 50 tracks",
            ]
        );
        assert_eq!(describe(&Rules::default(), &choices), "Every track");
    }

    #[test]
    fn incomplete_rules_say_what_is_missing() {
        let place = |name| SUBJECTS.iter().position(|(_, n)| *n == name).unwrap();
        let problem = |name, text: &str, to: &str| {
            let draft = Draft { text: text.into(), to: to.into(), ..Draft::new(place(name)) };
            conditions(&[draft], &Choices::default()).err().unwrap_or_default()
        };
        assert_eq!(problem("Title", " ", ""), "Title needs a text");
        assert_eq!(problem("Year", "", ""), "Year needs a number");
        assert_eq!(problem("Year", "1999", "1990"), "Year: the first number is the larger one");
        assert_eq!(problem("Year", "soon", ""), "Year needs numbers");
        assert_eq!(problem("Length", "3:75", ""), "Length needs numbers, such as 3 or 3:30");
        assert_eq!(problem("Added", "0", ""), "Added needs a number of days");
        assert_eq!(problem("Language", "", ""), "Kokum knows no language here");
        assert_eq!(problem("Year", "", "1999"), "");
        assert_eq!((limit(" "), limit("20")), (Ok(None), Ok(Some(20))));
        assert!(limit("0").is_err() && limit("-1").is_err() && limit("many").is_err());
    }

    #[test]
    fn another_subject_keeps_only_a_text() {
        let mut draft = Draft { test: 1, text: "Pop".into(), ..Draft::new(0) };
        draft.change_subject(3);
        assert_eq!(draft, Draft { test: 1, text: "Pop".into(), ..Draft::new(3) });
        draft.change_subject(5);
        assert_eq!(draft, Draft::new(5));
    }
}
