//! `forget`: take a fact out for good, with its earlier versions. Only a text
//! with the same words goes, never one that only means the same.

use super::{Kb, fingerprint};
use crate::domain::fact::{Fact, Row};
use crate::ports::Edit;
use anyhow::Result;
use serde::Serialize;
use std::cell::RefCell;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ForgetReport {
    /// What was removed; empty when no fact has these words.
    pub removed: Vec<Row>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl Kb<'_> {
    /// Remove the fact with the words of `text` and its earlier versions, and
    /// every earlier version of another fact with these words.
    pub fn forget(&self, text: &str) -> Result<ForgetReport> {
        let print = fingerprint(text)?;
        let outcome = RefCell::new(Vec::new());
        let saved = self.facts.change(&|facts| {
            let mut removed = Vec::new();
            let mut edit = Edit::default();
            for fact in facts {
                let mut left = fact.clone();
                left.replaced
                    .retain(|p| fingerprint(&p.text).ok().as_ref() != Some(&print));
                if fact.fingerprint() == print {
                    removed.push(Row::from(fact.clone()));
                } else if left.replaced.len() < fact.replaced.len() {
                    removed.extend(versions(fact, &left));
                    edit.put.push(left);
                } else {
                    continue;
                }
                edit.remove.push(fact.fingerprint());
            }
            outcome.replace(removed);
            Ok(edit)
        })?;
        Ok(ForgetReport {
            removed: outcome.into_inner(),
            warning: saved.warning,
        })
    }
}

/// The earlier versions `fact` has and `left` has not.
fn versions(fact: &Fact, left: &Fact) -> Vec<Row> {
    let gone = fact.replaced.iter().filter(|p| !left.replaced.contains(p));
    gone.map(|p| Row {
        topic: fact.topic.clone(),
        text: p.text.clone(),
        replaced: Vec::new(),
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::super::remember::New;
    use super::super::testing::Memory;
    use crate::ports::Facts;

    const OIL: &str = "I change the oil every 10 000 km.";
    const NEW: &str = "I change the oil every 15 000 km.";

    fn revised() -> Memory {
        let memory = Memory::sample();
        memory
            .kb()
            .remember(&New {
                text: NEW,
                replaces: Some(OIL),
                ..New::default()
            })
            .unwrap();
        memory.writes.set(0);
        memory
    }

    #[test]
    fn a_fact_goes_with_its_earlier_versions() {
        let memory = revised();
        let report = memory
            .kb()
            .forget("i change the OIL every 15 000 km")
            .unwrap();
        assert_eq!(report.removed.len(), 1);
        assert_eq!(report.removed[0].text, NEW);
        assert_eq!(report.removed[0].replaced, [OIL]);
        assert_eq!(memory.texts().len(), 2);
        assert!(memory.kb().forget(OIL).unwrap().removed.is_empty());
    }

    #[test]
    fn an_earlier_version_goes_alone() {
        let memory = revised();
        let report = memory.kb().forget(OIL).unwrap();
        assert_eq!(report.removed[0].text, OIL);
        let all = memory.all().unwrap();
        let fact = all.iter().find(|f| f.text == NEW).expect("still there");
        assert!(fact.replaced.is_empty());
        assert_eq!(memory.writes.get(), 1);
    }

    #[test]
    fn other_words_remove_nothing() {
        let memory = Memory::sample();
        let report = memory.kb().forget("penicillin").unwrap();
        assert!(report.removed.is_empty());
        assert_eq!(memory.writes.get(), 0);
        assert!(memory.kb().forget(" -- ").is_err());
    }
}
