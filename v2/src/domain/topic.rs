//! Topics: where a fact belongs, such as `Car`, `Health/Sleep` or
//! `Car > Oil`. The part before the first ` > ` names the topic's page in the
//! Markdown copy, so it is checked here: nothing can name a file outside the
//! copy or inside a hidden folder (`.obsidian`, `.chaos-kb`, `.git`).

use super::text;
use anyhow::{Result, ensure};
use serde::Serialize;
use std::fmt;
use unicode_normalization::UnicodeNormalization;

/// Between a page and its sections.
const STEP: &str = " > ";

/// Most sections below a page: with the page's own title, Markdown's six
/// heading levels.
const MAX_SECTIONS: usize = 5;

/// A checked topic: a page (`/`-separated, relative, every part visible) and
/// up to five sections below it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct Topic(String);

impl Topic {
    /// Read `Page > Section > …`. A page may be written with its `.md`.
    pub fn parse(raw: &str) -> Result<Topic> {
        let raw: String = raw.trim().nfc().collect();
        let mut parts = raw.split(STEP).map(str::trim);
        let page = parts.next().unwrap_or_default();
        Topic::new(page, &parts.collect::<Vec<_>>())
    }

    /// The topic of `page` and the `sections` below it.
    pub fn new(page: &str, sections: &[&str]) -> Result<Topic> {
        let page = page.strip_suffix(".md").unwrap_or(page);
        ensure!(!page.is_empty(), "the topic is empty");
        for part in page.split('/') {
            let bad = part.trim() != part
                || part.is_empty()
                || part.starts_with('.')
                || part.chars().any(|c| "\\:>".contains(c) || c.is_control());
            ensure!(
                !bad,
                "`{page}` cannot be a topic: {part:?} is empty, hidden, or has a space around it, \
                 `\\`, `:`, `>` or a control character"
            );
        }
        ensure!(
            sections.len() <= MAX_SECTIONS,
            "a topic has at most {MAX_SECTIONS} sections"
        );
        let mut topic = page.to_string();
        for section in sections {
            ensure!(
                !text::is_blank(section) && !section.chars().any(char::is_control),
                "`{page}` has a section without letters or digits"
            );
            topic.push_str(STEP);
            topic.push_str(section);
        }
        Ok(Topic(topic.nfc().collect()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The page: `Car > Oil` → `Car`.
    pub fn page(&self) -> &str {
        self.0.split(STEP).next().unwrap_or(&self.0)
    }

    /// The page's title, its last part: `Health/Sleep` → `Sleep`.
    pub fn title(&self) -> &str {
        self.page().rsplit('/').next().unwrap_or(&self.0)
    }

    /// The sections below the page, outermost first.
    pub fn sections(&self) -> impl Iterator<Item = &str> {
        self.0.split(STEP).skip(1)
    }

    /// Whether this topic is `other` or lies below it, case aside:
    /// `Car > Oil` is in `car`, `Health/Sleep` is in `Health`.
    pub fn is_in(&self, other: &Topic) -> bool {
        let (own, other) = (self.0.to_lowercase(), other.0.to_lowercase());
        own.strip_prefix(&other)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(STEP) || rest.starts_with('/'))
    }
}

impl fmt::Display for Topic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn topic(raw: &str) -> Topic {
        Topic::parse(raw).unwrap()
    }

    #[test]
    fn a_topic_is_a_page_and_its_sections() {
        let oil = topic(" Work/Car.md  >  Engine > Oil ");
        assert_eq!(oil.as_str(), "Work/Car > Engine > Oil");
        assert_eq!(oil.page(), "Work/Car");
        assert_eq!(oil.title(), "Car");
        assert_eq!(oil.sections().collect::<Vec<_>>(), ["Engine", "Oil"]);
        assert_eq!(topic("Здоровье/Сон").title(), "Сон");
        assert_eq!(topic("Car").sections().count(), 0);
        // Only ` > ` splits: an arrow stays text.
        let arrow = topic("Moves > Leeds -> Utrecht");
        assert_eq!(arrow.sections().collect::<Vec<_>>(), ["Leeds -> Utrecht"]);
    }

    #[test]
    fn both_spellings_of_an_accent_are_one_topic() {
        assert_eq!(topic("Cafe\u{301}"), topic("Café"));
    }

    #[test]
    fn a_page_never_leaves_the_folder_or_enters_a_hidden_one() {
        for bad in [
            "",
            " > Oil",
            "/etc/passwd",
            "../up",
            "a/../b",
            "a//b",
            ".git/config",
            "Car/.hidden",
            "a\\b",
            "c:d",
            "a/ b",
            "a>b",
            "line\nbreak",
            "Car > ",
            "Car > --",
            "a > 1 > 2 > 3 > 4 > 5 > 6",
        ] {
            assert!(Topic::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_topic_holds_what_is_below_it() {
        for (inner, outer, held) in [
            ("Car", "car", true),
            ("Car > Oil", "Car", true),
            ("Health/Sleep > Bed", "Health", true),
            ("Carpet", "Car", false),
            ("Car", "Car > Oil", false),
        ] {
            assert_eq!(topic(inner).is_in(&topic(outer)), held, "{inner} {outer}");
        }
    }
}
