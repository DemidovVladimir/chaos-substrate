//! `remember`: store one fact, or its new version. A fact with the same words
//! is stored once; asked again, it only gains the search words, things and
//! links it lacked.

use super::{Kb, same};
use crate::domain::fact::{Fact, INBOX, Past};
use crate::domain::graph::{Link, Thing, Things};
use crate::domain::topic::Topic;
use crate::ports::Edit;
use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::cell::RefCell;

/// What to store.
#[derive(Debug, Default, Clone)]
pub struct New<'a> {
    pub text: &'a str,
    /// Other words to find it by.
    pub words: &'a str,
    /// The things it is about, each `Kind: Name` or a stored name.
    pub about: &'a [String],
    /// How it says they relate, each `Name RELATION Name`.
    pub links: &'a [String],
    pub topic: Option<&'a Topic>,
    /// The stored text it becomes the new version of. Without a topic it stays
    /// under that fact's.
    pub replaces: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RememberReport {
    /// False when a fact with the same words was there already.
    pub stored: bool,
    /// Where the fact is.
    pub topic: Topic,
    /// The text it replaced, kept as an earlier version.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaced: Option<String>,
    /// The stored fact gained search words, things or links.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub gained: bool,
    /// Things no fact named before.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub new_things: Vec<NewThing>,
    /// Links of the version before that this one does not state.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dropped_links: Vec<Link>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// A thing stored for the first time.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NewThing {
    pub thing: Thing,
    /// Stored things of the same kind that may be the same one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub similar: Vec<Thing>,
}

impl Kb<'_> {
    /// Store a fact or, with `replaces`, the new version of one.
    pub fn remember(&self, new: &New) -> Result<RememberReport> {
        let inbox = Topic::parse(INBOX)?;
        let fact = Fact::new(new.topic.unwrap_or(&inbox).clone(), new.text, new.words)?;
        let outcome = RefCell::new(None);
        let saved = self.facts.change(&|facts| {
            let old = match new.replaces {
                None => None,
                Some(text) => Some(same(facts, text)?.with_context(|| {
                    format!("no stored fact has the words to replace: {text}; search for it first")
                })?),
            };
            let things = Things::of(facts);
            let (about, links) = things.read(new.about, new.links)?;
            let mut fact = fact.clone();
            fact.tag(about, links);
            let twin = same(facts, &fact.text)?.filter(|t| Some(*t) != old);
            let (mut report, edit) = match (twin, old) {
                (Some(twin), None) => again(twin, &fact),
                (Some(twin), Some(_)) => bail!(
                    "the new text is already stored under `{}`; forget the old fact instead",
                    twin.topic
                ),
                (None, Some(old)) => revise(old, &fact, new.topic),
                (None, None) => add(&fact),
            };
            report.new_things = first_named(&fact, &things);
            outcome.replace(Some(report));
            Ok(edit)
        })?;
        let mut report = outcome.into_inner().context("the store made no decision")?;
        report.warning = saved.warning;
        Ok(report)
    }
}

/// The things of `fact` that are not in `things`.
fn first_named(fact: &Fact, things: &Things) -> Vec<NewThing> {
    let first = fact.about.iter().filter(|t| things.get(&t.name).is_none());
    first
        .map(|thing| NewThing {
            thing: thing.clone(),
            similar: things
                .near(&thing.name)
                .filter(|near| near.kind == thing.kind)
                .cloned()
                .collect(),
        })
        .collect()
}

fn report(stored: bool, topic: &Topic) -> RememberReport {
    RememberReport {
        stored,
        topic: topic.clone(),
        replaced: None,
        gained: false,
        new_things: Vec::new(),
        dropped_links: Vec::new(),
        warning: None,
    }
}

fn add(fact: &Fact) -> (RememberReport, Edit) {
    let put = vec![fact.clone()];
    let remove = Vec::new();
    (report(true, &fact.topic), Edit { remove, put })
}

/// The same words again: keep the stored fact, with what it lacked.
fn again(stored: &Fact, fact: &Fact) -> (RememberReport, Edit) {
    let mut richer = stored.clone();
    richer.add_words(&fact.words);
    richer.tag(
        [&stored.about[..], &fact.about].concat(),
        [&stored.links[..], &fact.links].concat(),
    );
    let mut report = report(false, &stored.topic);
    report.gained = richer != *stored;
    let edit = if report.gained {
        Edit {
            remove: vec![stored.fingerprint()],
            put: vec![richer],
        }
    } else {
        Edit::default()
    };
    (report, edit)
}

/// `fact` as the new version of `old`. The same words in another spelling,
/// under another topic or about other things are no new version.
fn revise(old: &Fact, fact: &Fact, topic: Option<&Topic>) -> (RememberReport, Edit) {
    let mut new = fact.clone();
    new.topic = topic.unwrap_or(&old.topic).clone();
    new.replaced = old.replaced.clone();
    if new.words.is_empty() {
        new.words = old.words.clone();
    }
    let mut report = report(true, &new.topic);
    let dropped = old.links.iter().filter(|l| !new.links.contains(l));
    report.dropped_links = dropped.cloned().collect();
    if new.fingerprint() == old.fingerprint() {
        new.added = old.added;
    } else {
        report.replaced = Some(old.text.clone());
        new.replaced.push(Past {
            text: old.text.clone(),
            until: None,
        });
    }
    let edit = Edit {
        remove: vec![old.fingerprint()],
        put: vec![new],
    };
    (report, edit)
}

#[cfg(test)]
mod tests {
    use super::super::testing::Memory;
    use super::*;
    use crate::ports::Facts;

    const OIL: &str = "I change the oil every 10 000 km.";

    fn topic(raw: &str) -> Topic {
        Topic::parse(raw).unwrap()
    }

    fn list(items: &[impl ToString]) -> Vec<String> {
        items.iter().map(ToString::to_string).collect()
    }

    fn stored(memory: &Memory, text: &str) -> Fact {
        let all = memory.all().unwrap();
        same(&all, text).unwrap().expect(text).clone()
    }

    /// A fact without things.
    fn plain<'a>(text: &'a str, words: &'a str) -> New<'a> {
        New {
            text,
            words,
            ..New::default()
        }
    }

    #[test]
    fn a_new_fact_is_stored_with_its_words() {
        let memory = Memory::sample();
        let health = topic("Health");
        let new = New {
            topic: Some(&health),
            ..plain("Blood type: A+", "transfusion, doctor")
        };
        let report = memory.kb().remember(&new).unwrap();
        assert!(report.stored);
        assert_eq!(report.topic, health);
        let fact = stored(&memory, "Blood type: A+");
        assert_eq!(fact.words, "transfusion doctor");
        assert!(fact.added.is_some());
        let inbox = memory.kb().remember(&plain("Tea at five.", "drink"));
        assert_eq!(inbox.unwrap().topic, topic(INBOX));
    }

    #[test]
    fn a_fact_is_stored_with_its_things_and_links() {
        let memory = Memory::sample();
        let report = memory
            .kb()
            .remember(&New {
                about: &list(&["Organization: Fit GmbH", "Object: Cars"]),
                links: &list(&["car RELATED_TO Fit GmbH"]),
                ..plain("The gym has a place for my car.", "parking")
            })
            .unwrap();
        let new = serde_json::to_value(&report.new_things).unwrap();
        assert_eq!(
            new,
            serde_json::json!([
                {"thing": "Organization: Fit GmbH"},
                {"thing": "Object: Cars", "similar": ["Object: Car"]},
            ])
        );
        let fact = stored(&memory, "The gym has a place for my car.");
        assert_eq!(
            list(&fact.about),
            ["Organization: Fit GmbH", "Object: Car", "Object: Cars"]
        );
        assert_eq!(list(&fact.links), ["Car RELATED_TO Fit GmbH"]);
    }

    #[test]
    fn the_same_words_are_stored_once_and_gain_what_they_lacked() {
        let memory = Memory::sample();
        let again = |words, about: &[String]| {
            let new = New {
                about,
                ..plain("i change the OIL, every 10 000 km", words)
            };
            memory.kb().remember(&new).unwrap()
        };
        let report = again("engine garage", &[]);
        assert!(!report.stored && report.gained);
        assert_eq!(report.topic, topic("Car > Oil"), "where it really is");
        let fact = stored(&memory, OIL);
        assert_eq!(
            (fact.text.as_str(), fact.words.as_str()),
            (OIL, "engine garage")
        );
        assert_eq!(memory.writes.get(), 1);

        assert!(again("", &list(&["Person: I"])).gained);
        let fact = stored(&memory, OIL);
        assert_eq!(list(&fact.about), ["Person: I", "Object: Car"]);

        let report = again("garage", &list(&["CAR"]));
        assert!(!report.stored && !report.gained);
        assert_eq!(memory.writes.get(), 2, "nothing new, nothing written");
        assert_eq!(memory.all().unwrap().len(), 3);
    }

    #[test]
    fn a_new_version_keeps_the_old_text_as_history() {
        let memory = Memory::sample();
        let new = "I change the oil every 15 000 km.";
        let report = memory
            .kb()
            .remember(&New {
                replaces: Some("i change the oil every 10 000 KM"),
                ..plain(new, "engine service")
            })
            .unwrap();
        assert!(report.stored);
        assert_eq!(report.replaced.as_deref(), Some(OIL));
        assert_eq!(report.topic, topic("Car > Oil"), "the topic stays");
        let fact = stored(&memory, new);
        assert_eq!(fact.words, "engine service");
        assert!(fact.about.is_empty(), "as given");
        assert_eq!(fact.replaced[0].text, OIL);
        assert!(fact.replaced[0].until.is_some());
        assert_eq!(memory.all().unwrap().len(), 3);

        let newest = "I change the oil every year.";
        let moved = topic("Car > Service");
        memory
            .kb()
            .remember(&New {
                topic: Some(&moved),
                replaces: Some(new),
                ..plain(newest, "engine")
            })
            .unwrap();
        let fact = stored(&memory, newest);
        assert_eq!(fact.topic, moved);
        let past: Vec<&str> = fact.replaced.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(past, [OIL, new], "oldest first");
    }

    #[test]
    fn links_a_new_version_does_not_state_are_reported() {
        let memory = Memory::sample();
        let report = memory
            .kb()
            .remember(&New {
                about: &list(&["I"]),
                replaces: Some("Allergic to penicillin."),
                ..plain("No allergy to penicillin.", "doctor")
            })
            .unwrap();
        assert_eq!(list(&report.dropped_links), ["I HAS Penicillin allergy"]);
        assert!(report.new_things.is_empty());
    }

    #[test]
    fn moving_respelling_or_retagging_a_fact_is_no_new_version() {
        let memory = Memory::sample();
        let before = stored(&memory, OIL);
        let spelled = "I change the OIL every 10 000 km!";
        let garage = topic("Garage");
        let report = memory
            .kb()
            .remember(&New {
                about: &list(&["Concept: Oil change"]),
                topic: Some(&garage),
                replaces: Some(OIL),
                ..plain(spelled, "")
            })
            .unwrap();
        assert!(report.stored && report.replaced.is_none());
        let fact = stored(&memory, OIL);
        assert_eq!((fact.text.as_str(), &fact.topic), (spelled, &garage));
        assert_eq!(list(&fact.about), ["Concept: Oil change"]);
        // Agents are never shown the words, so leaving them out keeps them.
        assert_eq!(fact.words, "engine");
        assert!(fact.replaced.is_empty());
        assert_eq!(fact.added, before.added);
    }

    #[test]
    fn what_cannot_be_stored_changes_nothing() {
        let memory = Memory::sample();
        let before = memory.all().unwrap();
        let refused = |new: New| format!("{:#}", memory.kb().remember(&new).unwrap_err());
        let replace = |text, old| {
            refused(New {
                replaces: Some(old),
                ..plain(text, "x")
            })
        };
        let e = replace("New.", "Never stored.");
        assert!(
            e.contains("no stored fact") && e.contains("Never stored."),
            "{e}"
        );
        let e = replace("Allergic to penicillin.", OIL);
        assert!(e.contains("already stored under `Health`"), "{e}");
        assert!(replace("New.", "--").contains("empty"));
        assert!(replace(" — ", OIL).contains("empty"));
        let e = refused(New {
            about: &list(&["Place: Car"]),
            ..plain("New.", "x")
        });
        assert!(e.contains("`Object: Car`"), "{e}");
        let e = refused(New {
            links: &list(&["I WORKS_AT Car"]),
            ..plain("New.", "x")
        });
        assert!(e.contains("Person → Organization/Project"), "{e}");
        assert_eq!(memory.all().unwrap(), before);
        assert_eq!(memory.writes.get(), 0);
    }

    #[test]
    fn a_warning_of_the_store_is_passed_on() {
        let memory = Memory::sample();
        memory.warning.replace(Some("the disk is full".into()));
        let report = memory.kb().remember(&plain("Tea.", "x")).unwrap();
        assert!(report.stored);
        assert_eq!(report.warning.as_deref(), Some("the disk is full"));
    }
}
