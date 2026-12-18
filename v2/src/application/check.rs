//! `check`: is this fact stored? Yes only for the same words; otherwise the
//! stored facts that share words with it, for the caller to judge.

use super::{Kb, fingerprint};
use crate::domain::fact::{Fact, Row};
use crate::domain::text;
use crate::ports::Lookup;
use anyhow::Result;
use serde::Serialize;

/// Facts shown next to a "no".
const SIMILAR: usize = 5;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CheckReport {
    /// A current fact has exactly these words.
    pub known: bool,
    /// That fact, whole.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fact: Option<Fact>,
    /// Otherwise the ones that share the most words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub facts: Option<Vec<Row>>,
}

impl Kb<'_> {
    pub fn check(&self, text: &str) -> Result<CheckReport> {
        let print = fingerprint(text)?;
        let (fact, facts) = match self.facts.lookup(&print, &text::terms(text), SIMILAR)? {
            Lookup::Known(fact) => (Some(fact), None),
            Lookup::Similar(rows) => (None, Some(rows)),
        };
        Ok(CheckReport {
            known: fact.is_some(),
            fact,
            facts,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::Memory;
    use serde_json::json;

    #[test]
    fn the_same_words_are_known() {
        let memory = Memory::sample();
        let report = memory.kb().check("allergic to PENICILLIN").unwrap();
        // The only answer that shows all of a fact, so that an agent can
        // correct its things and links without guessing the others.
        assert_eq!(
            serde_json::to_value(&report).unwrap(),
            json!({"known": true, "fact": {
                "topic": "Health",
                "text": "Allergic to penicillin.",
                "words": "antibiotic doctor",
                "about": ["Person: I", "Concept: Penicillin allergy"],
                "links": ["I HAS Penicillin allergy"],
                "added": "1970-01-01",
            }})
        );
    }

    #[test]
    fn a_miss_takes_its_alternatives_from_one_snapshot() {
        let memory = Memory::sample();
        let report = memory.kb().check("change the oil").unwrap();
        assert!(!report.known);
        assert_eq!(
            report.facts.unwrap()[0].text,
            "I change the oil every 10 000 km."
        );
        // A replacement may publish between any two reads. The result of an
        // exact miss and its suggested alternatives must describe one snapshot.
        assert_eq!(
            memory.reads.get(),
            1,
            "check re-read the store for alternatives"
        );
    }

    #[test]
    fn other_words_show_what_is_close() {
        let memory = Memory::sample();
        let report = memory.kb().check("My oil is changed every year").unwrap();
        assert!(!report.known);
        let similar = report.facts.unwrap();
        assert_eq!(similar[0].text, "I change the oil every 10 000 km.");
        let nothing = memory.kb().check("zebra").unwrap();
        assert!(!nothing.known && nothing.facts.unwrap().is_empty());
        assert!(memory.kb().check("?!").is_err());
    }
}
