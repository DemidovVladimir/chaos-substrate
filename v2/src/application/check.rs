//! `check`: is this fact stored? Yes only for the same words; otherwise the
//! stored facts that share words with it, for the caller to judge.

use super::{Kb, same};
use crate::domain::fact::{Fact, Row};
use crate::domain::text;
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
        let fact = same(&self.facts.all()?, text)?.cloned();
        let facts = match fact {
            Some(_) => None,
            None => Some(self.facts.search(&text::terms(text), SIMILAR)?),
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
