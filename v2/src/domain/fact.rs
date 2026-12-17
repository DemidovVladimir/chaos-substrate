//! A fact: one piece of knowledge, the words it can be found by, the things it
//! is about with the links it states between them, and its earlier versions.

use super::graph::{Link, Thing};
use super::text;
use super::topic::Topic;
use anyhow::{Result, ensure};
use serde::{Serialize, Serializer};

/// The topic of a fact stored without one.
pub const INBOX: &str = "Inbox";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Fact {
    pub topic: Topic,
    /// The fact as written, plain words or Markdown.
    pub text: String,
    /// Other words it can be found by, lowercase, separated by spaces.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub words: String,
    /// The things it is about, sorted.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub about: Vec<Thing>,
    /// How it says those things relate, sorted.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
    /// When this text was stored; `None` until the store has written it.
    pub added: Option<Moment>,
    /// Earlier versions, oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub replaced: Vec<Past>,
}

/// An earlier version of a fact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Past {
    pub text: String,
    /// When it was replaced; `None` until the store has written it.
    pub until: Option<Moment>,
}

/// A fact as an answer shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub topic: Topic,
    pub text: String,
    /// What it said before, oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub replaced: Vec<String>,
}

impl From<Fact> for Row {
    fn from(fact: Fact) -> Row {
        Row {
            topic: fact.topic,
            text: fact.text,
            replaced: fact.replaced.into_iter().map(|p| p.text).collect(),
        }
    }
}

/// A moment: microseconds since 1970, shown as its UTC date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Moment(pub i64);

impl Serialize for Moment {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.date())
    }
}

impl Moment {
    /// The UTC date, `2026-12-16` (the days-to-date rule of the Gregorian
    /// calendar, counted in 400-year cycles from 1 March of year 0).
    pub fn date(self) -> String {
        let days = self.0.div_euclid(86_400_000_000) + 719_468;
        let (cycle, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
        let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
        let day = day - (365 * year + year / 4 - year / 100);
        let month = (5 * day + 2) / 153;
        let date = day - (153 * month + 2) / 5 + 1;
        let month = if month < 10 { month + 3 } else { month - 9 };
        let year = year + cycle * 400 + i64::from(month <= 2);
        format!("{year:04}-{month:02}-{date:02}")
    }
}

impl Fact {
    /// A new fact, not stored yet. Its text is trimmed, a single list item
    /// loses its bullet, and `words` keeps letters and digits only.
    pub fn new(topic: Topic, text: &str, words: &str) -> Result<Fact> {
        ensure!(
            !text::is_blank(text),
            "the fact is empty (no letters or digits)"
        );
        let lines: Vec<&str> = text
            .trim()
            .lines()
            .map(|l| if l.trim().is_empty() { "" } else { l })
            .collect();
        let mut text = lines.join("\n");
        if let [line] = lines[..] {
            let item = line.strip_prefix("- ").or(line.strip_prefix("* "));
            text = item.unwrap_or(line).trim_start().to_string();
        }
        Ok(Fact {
            topic,
            text,
            words: words_of(words),
            about: Vec::new(),
            links: Vec::new(),
            added: None,
            replaced: Vec::new(),
        })
    }

    /// What makes two texts the same fact (see [`text::fingerprint`]).
    pub fn fingerprint(&self) -> String {
        text::fingerprint(&self.text).unwrap_or_default()
    }

    /// Set what it is about and the links it states, each once and in a fixed
    /// order.
    pub fn tag(&mut self, about: Vec<Thing>, links: Vec<Link>) {
        self.about = about;
        self.about.sort();
        self.about.dedup();
        self.links = links;
        self.links.sort_by_key(Link::to_string);
        self.links.dedup();
    }

    /// Add the words of `more` this fact does not have yet. Whether any were
    /// new.
    pub fn add_words(&mut self, more: &str) -> bool {
        let words = words_of(&format!("{} {more}", self.words));
        let grew = words != self.words;
        self.words = words;
        grew
    }
}

fn words_of(text: &str) -> String {
    let words = text::terms(text);
    let bare: Vec<&str> = words.iter().map(|w| w.trim_end_matches('*')).collect();
    bare.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact(text: &str, words: &str) -> Fact {
        Fact::new(Topic::parse("Car").unwrap(), text, words).unwrap()
    }

    #[test]
    fn a_fact_keeps_its_text_and_cleans_its_words() {
        let f = fact(
            "  Oil every **10 000 km**.  ",
            "engine, Service; GARAGE engine -->",
        );
        assert_eq!(f.text, "Oil every **10 000 km**.");
        assert_eq!(f.words, "engine service garage");
        assert_eq!(f.added, None);
        assert_eq!(fact("- Tea at five", "").text, "Tea at five");
        assert_eq!(fact("- Tea\r\n   \r\n- Milk", "").text, "- Tea\n\n- Milk");
        assert!(Fact::new(Topic::parse("Car").unwrap(), " -- ", "x").is_err());
    }

    #[test]
    fn the_same_words_are_the_same_fact() {
        let print = fact("Tea at five.", "").fingerprint();
        assert_eq!(fact("tea at FIVE", "drink").fingerprint(), print);
        assert_ne!(fact("Tea at six.", "").fingerprint(), print);
    }

    #[test]
    fn words_are_added_once() {
        let mut f = fact("Tea at five.", "drink");
        assert!(f.add_words("Drink habit"));
        assert_eq!(f.words, "drink habit");
        assert!(!f.add_words("habit"));
    }

    #[test]
    fn a_moment_shows_its_utc_date() {
        for (seconds, date) in [
            (0, "1970-01-01"),
            (951_782_399, "2000-02-28"),
            (951_782_400, "2000-02-29"),
            (951_868_800, "2000-03-01"),
            (1_797_292_799, "2026-12-14"),
            (1_797_379_200, "2026-12-16"),
            (4_107_542_400, "2100-03-01"),
            (-1, "1969-12-31"),
        ] {
            assert_eq!(Moment(seconds * 1_000_000).date(), date, "{seconds}");
        }
    }
}
