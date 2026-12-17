//! `things`: what the facts are about. Without a name every thing, by kind;
//! with names, how each is linked and all facts about it.

use super::Kb;
use crate::domain::fact::{Fact, Row};
use crate::domain::graph::{self, Thing, Things};
use anyhow::Result;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// Most facts an answer holds.
const FACTS: usize = 50;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NamesReport {
    /// The names of every kind, sorted.
    pub things: BTreeMap<String, Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThingsReport {
    pub things: Vec<ThingRow>,
    /// Names asked for that no thing has.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unknown: Vec<Unknown>,
    /// The facts about any of them, then the ones whose text only names one.
    pub facts: Vec<Row>,
    /// More facts than an answer holds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left_out: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThingRow {
    pub thing: Thing,
    /// Every link from it or to it, each stated by one of the facts.
    pub links: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Unknown {
    pub name: String,
    /// Things with a similar name.
    pub similar: Vec<Thing>,
}

impl Kb<'_> {
    /// Every thing, by kind.
    pub fn names(&self) -> Result<NamesReport> {
        let mut things: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for thing in Things::of(&self.facts.all()?).iter() {
            let names = things.entry(thing.kind.to_string()).or_default();
            names.push(thing.name.clone());
        }
        Ok(NamesReport { things })
    }

    /// The things called `names`, with their links and facts.
    pub fn things(&self, names: &[String]) -> Result<ThingsReport> {
        let all = self.facts.all()?;
        let known = Things::of(&all);
        let spelled = |raw| {
            let (_, name) = graph::split(raw);
            known.get(name).map_or(name, |thing| &thing.name)
        };
        let names: Vec<&str> = names.iter().map(|raw| spelled(raw)).collect();
        let keys: Vec<String> = names.iter().map(|name| graph::key(name)).collect();
        let (mut things, mut unknown) = (Vec::new(), Vec::new());
        for (name, key) in names.iter().zip(&keys) {
            let Some(thing) = known.get(name) else {
                unknown.push(Unknown {
                    name: name.to_string(),
                    similar: known.near(name).cloned().collect(),
                });
                continue;
            };
            let links = all.iter().flat_map(|f| &f.links);
            let links = links.filter(|l| l.touches(key)).map(ToString::to_string);
            things.push(ThingRow {
                thing: thing.clone(),
                links: links.collect(),
            });
        }
        let about = |f: &Fact| f.about.iter().any(|t| keys.contains(&t.key()));
        let names_one = |f: &Fact| names.iter().any(|name| graph::is_named_in(name, &f.text));
        let (mut facts, rest): (Vec<Fact>, Vec<Fact>) = all.into_iter().partition(about);
        facts.extend(rest.into_iter().filter(names_one));
        let left_out = facts.len().checked_sub(FACTS).filter(|n| *n > 0);
        Ok(ThingsReport {
            things,
            unknown,
            facts: facts.into_iter().take(FACTS).map(Row::from).collect(),
            left_out,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{Memory, fact, tagged};
    use super::*;
    use serde_json::json;

    fn bank() -> Memory {
        let memory = Memory::sample();
        let facts = [
            tagged(
                fact("Contracts", "The gym is paid from Nordbank.", ""),
                "Agreement: Gym; Account: Nordbank",
                "Gym PAID_FROM Nordbank",
            ),
            tagged(
                fact("Contracts", "The gym is paid in January.", ""),
                "Agreement: Gym; Account: Nordbank",
                "Gym PAID_FROM Nordbank",
            ),
            tagged(
                fact("Money", "Its card ends in July.", ""),
                "Account: Nordbank",
                "",
            ),
            fact("Archive", "Nordbank’s old card was blue.", ""),
        ];
        memory.kb().import(&facts).unwrap();
        memory
    }

    fn ask(memory: &Memory, names: &[&str]) -> serde_json::Value {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        serde_json::to_value(memory.kb().things(&names).unwrap()).unwrap()
    }

    fn texts(report: &serde_json::Value) -> Vec<&str> {
        let facts = report["facts"].as_array().unwrap();
        facts.iter().map(|f| f["text"].as_str().unwrap()).collect()
    }

    #[test]
    fn all_names_are_listed_by_kind() {
        let report = serde_json::to_value(bank().kb().names().unwrap()).unwrap();
        assert_eq!(
            report,
            json!({"things": {
                "Account": ["Nordbank"],
                "Agreement": ["Gym"],
                "Concept": ["Penicillin allergy"],
                "Object": ["Car"],
                "Person": ["I"],
            }})
        );
    }

    #[test]
    fn a_thing_comes_with_its_links_and_every_fact_about_it() {
        let memory = bank();
        let report = ask(&memory, &["nordbank"]);
        assert_eq!(
            report["things"],
            json!([{"thing": "Account: Nordbank", "links": ["Gym PAID_FROM Nordbank"]}]),
            "two facts state the link, it is shown once"
        );
        let facts = [
            "The gym is paid from Nordbank.",
            "The gym is paid in January.",
            "Its card ends in July.",
            "Nordbank’s old card was blue.",
        ];
        assert_eq!(texts(&report), facts, "what only names it comes last");
        // Several things at once: each fact is listed once.
        let both = ask(&memory, &["Agreement: Gym", "Nordbank"]);
        assert_eq!(both["things"].as_array().unwrap().len(), 2);
        assert_eq!(texts(&both).len(), 4);
    }

    #[test]
    fn an_unknown_name_shows_similar_ones_and_the_facts_that_name_it() {
        let report = ask(&bank(), &["oil", "Nordbnk"]);
        assert_eq!(
            report["unknown"],
            json!([
                {"name": "oil", "similar": []},
                {"name": "Nordbnk", "similar": ["Account: Nordbank"]},
            ])
        );
        assert_eq!(texts(&report), ["I change the oil every 10 000 km."]);
    }

    #[test]
    fn the_stored_spelling_decides_where_a_short_name_is_found() {
        let memory = Memory::sample();
        let go = tagged(fact("Skills", "I write it daily.", ""), "Service: Go", "");
        let facts = [
            go,
            fact("A", "Go is fast.", ""),
            fact("B", "I go home.", ""),
        ];
        memory.kb().import(&facts).unwrap();
        let report = ask(&memory, &["go"]);
        assert_eq!(texts(&report), ["I write it daily.", "Go is fast."]);
    }

    #[test]
    fn a_long_answer_is_cut_and_says_so() {
        let memory = Memory::sample();
        let note = |n| tagged(fact("Car", &format!("Trip {n}."), ""), "Object: Car", "");
        let notes: Vec<Fact> = (0..FACTS + 4).map(note).collect();
        memory.kb().import(&notes).unwrap();
        let report = ask(&memory, &["Car"]);
        assert_eq!(texts(&report).len(), FACTS);
        assert_eq!(report["left_out"], 5);
        assert!(ask(&memory, &["I"]).get("left_out").is_none());
    }
}
