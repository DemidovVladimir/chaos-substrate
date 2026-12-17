//! `search`: the facts that hold any of the caller's words, best match first.

use super::Kb;
use crate::domain::fact::Row;
use crate::domain::text;
use anyhow::{Result, ensure};
use serde::Serialize;

/// Most facts a search returns. In the test with 714 facts (README, "How well
/// it finds"), the first 10 held the answer to 29 of 34 questions and the
/// first 20 to 33. The caller cannot change it: agents that could asked for 5
/// to 10 facts, and the ones they needed stood at place 7 to 15.
const FACTS: usize = 20;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchReport {
    pub facts: Vec<Row>,
}

impl Kb<'_> {
    pub fn search(&self, words: &str) -> Result<SearchReport> {
        let terms = text::terms(words);
        ensure!(!terms.is_empty(), "the search has no words");
        let facts = self.facts.search(&terms, FACTS)?;
        Ok(SearchReport { facts })
    }
}

#[cfg(test)]
mod tests {
    use super::super::remember::New;
    use super::super::testing::Memory;
    use super::*;

    #[test]
    fn the_best_match_comes_first() {
        let memory = Memory::sample();
        let found = |words| memory.kb().search(words).unwrap().facts;
        let hits = found("penicillin, antibiotic OR engine");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].text, "Allergic to penicillin.");
        assert!(found("zebra").is_empty());
        assert!(memory.kb().search(" ?! ").is_err());
    }

    #[test]
    fn a_search_returns_at_most_twenty_facts() {
        let memory = Memory::sample();
        for n in 0..FACTS + 5 {
            let text = format!("Shelf {n} holds books.");
            let new = New {
                text: &text,
                words: "library",
                ..New::default()
            };
            memory.kb().remember(&new).unwrap();
        }
        assert_eq!(memory.kb().search("library").unwrap().facts.len(), FACTS);
    }

    #[test]
    fn an_old_version_leads_to_the_current_fact() {
        let memory = Memory::sample();
        memory
            .kb()
            .remember(&New {
                text: "Summer tyres stay on all year.",
                replaces: Some("Winter tyres go on in November."),
                ..New::default()
            })
            .unwrap();
        let hits = memory.kb().search("november").unwrap().facts;
        assert_eq!(hits[0].text, "Summer tyres stay on all year.");
        assert_eq!(hits[0].replaced, ["Winter tyres go on in November."]);
    }
}
