//! `import`: take in many facts at once, each text once.

use super::Kb;
use crate::domain::fact::{Fact, Row};
use crate::domain::text;
use crate::ports::Edit;
use anyhow::Result;
use serde::Serialize;
use std::cell::RefCell;
use std::collections::HashSet;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ImportReport {
    /// Facts stored.
    pub added: usize,
    /// Facts left out, because one with the same words was there already, as a
    /// fact or as an earlier version of one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub already_stored: Vec<Row>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl Kb<'_> {
    pub fn import(&self, facts: &[Fact]) -> Result<ImportReport> {
        let outcome = RefCell::new(ImportReport::default());
        let saved = self.facts.change(&|stored| {
            let mut report = ImportReport::default();
            let mut put: Vec<Fact> = Vec::new();
            // A replaced text stays out too, or a second import of the same
            // notes would undo every correction made since the first.
            let past = stored.iter().flat_map(|f| &f.replaced);
            let mut known: HashSet<String> = past
                .filter_map(|p| text::fingerprint(&p.text))
                .chain(stored.iter().map(Fact::fingerprint))
                .collect();
            for fact in facts {
                if known.insert(fact.fingerprint()) {
                    put.push(fact.clone());
                } else {
                    report.already_stored.push(fact.clone().into());
                }
            }
            report.added = put.len();
            outcome.replace(report);
            let remove = Vec::new();
            Ok(Edit { remove, put })
        })?;
        let mut report = outcome.into_inner();
        report.warning = saved.warning;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::super::remember::New;
    use super::super::testing::{Memory, fact};

    #[test]
    fn each_text_is_taken_once_in_one_write() {
        let memory = Memory::sample();
        let report = memory
            .kb()
            .import(&[
                fact("Pets", "Rex is a beagle.", ""),
                fact("Dogs", "rex is a BEAGLE", ""),
                fact("Doctor", "Allergic to penicillin", ""),
                fact("Pets", "Rex eats at six.", "food"),
            ])
            .unwrap();
        assert_eq!(report.added, 2);
        let left: Vec<&str> = report
            .already_stored
            .iter()
            .map(|r| r.topic.as_str())
            .collect();
        assert_eq!(left, ["Dogs", "Doctor"]);
        assert_eq!(memory.texts().len(), 5);
        assert_eq!(memory.writes.get(), 1);
    }

    #[test]
    fn a_text_that_was_replaced_does_not_come_back() {
        let memory = Memory::sample();
        let new = New {
            text: "No allergy to penicillin.",
            words: "doctor",
            about: &[],
            links: &[],
            topic: None,
            replaces: Some("Allergic to penicillin."),
        };
        memory.kb().remember(&new).unwrap();
        let old = fact("Doctor", "allergic to penicillin", "");
        let report = memory.kb().import(&[old]).unwrap();
        assert_eq!((report.added, report.already_stored.len()), (0, 1));
        assert_eq!(memory.texts().len(), 3);
    }
}
