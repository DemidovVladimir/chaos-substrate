//! `rename`: give a thing another name or kind in every fact about it. When
//! another thing has the new name, the two become one.

use super::Kb;
use crate::domain::graph::{self, Thing, Things};
use crate::ports::Edit;
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::cell::RefCell;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RenameReport {
    /// What the thing is now.
    pub thing: Thing,
    /// Facts changed.
    pub facts: usize,
    /// Another thing had this name; they are one now.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub merged: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl Kb<'_> {
    /// Rename the thing `name` to `to`: a name, or `Kind: Name`.
    pub fn rename(&self, name: &str, to: &str) -> Result<RenameReport> {
        let outcome = RefCell::new(None);
        let saved = self.facts.change(&|facts| {
            let things = Things::of(facts);
            let (_, name) = graph::split(name);
            let old = things
                .get(name)
                .with_context(|| format!("no thing is named `{name}`{}", things.hint(name)))?;
            let (kind, to) = graph::split(to);
            let other = things.get(to).filter(|other| *other != old);
            let new = match other {
                Some(other) => Thing::new(kind.unwrap_or(other.kind), &other.name)?,
                None => Thing::new(kind.unwrap_or(old.kind), to)?,
            };
            ensure!(new != *old, "`{old}` is what it is called already");
            let mut edit = Edit::default();
            let key = old.key();
            for fact in facts.iter().filter(|f| f.about.contains(old)) {
                let (mut about, mut links) = (fact.about.clone(), fact.links.clone());
                about
                    .iter_mut()
                    .filter(|t| *t == old)
                    .for_each(|t| *t = new.clone());
                for link in &mut links {
                    for end in [&mut link.from, &mut link.to] {
                        if graph::key(end) == key {
                            end.clone_from(&new.name);
                        }
                    }
                }
                // A link between two things that are one now says nothing.
                links.retain(|l| l.from != l.to);
                let mut renamed = fact.clone();
                renamed.tag(about, links);
                edit.remove.push(fact.fingerprint());
                edit.put.push(renamed);
            }
            outcome.replace(Some(RenameReport {
                thing: new,
                facts: edit.put.len(),
                merged: other.is_some(),
                warning: None,
            }));
            Ok(edit)
        })?;
        let mut report = outcome.into_inner().context("the store made no decision")?;
        report.warning = saved.warning;
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{Memory, fact, tagged};
    use super::*;
    use crate::ports::Facts;

    fn bank() -> Memory {
        let memory = Memory::sample();
        let facts = [
            tagged(
                fact("Contracts", "The gym is paid from Nordbank.", ""),
                "Agreement: Gym; Account: Nordbank",
                "Gym PAID_FROM Nordbank",
            ),
            tagged(
                fact("Money", "The Nordbank card ends in July.", ""),
                "Account: Nordbank current account; Account: Nordbank",
                "Nordbank RELATED_TO Nordbank current account",
            ),
        ];
        memory.kb().import(&facts).unwrap();
        memory.writes.set(0);
        memory
    }

    fn names(memory: &Memory) -> Vec<String> {
        let things = Things::of(&memory.all().unwrap());
        things.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn a_thing_gets_another_name_everywhere() {
        let memory = bank();
        let before = memory.all().unwrap();
        let report = memory.kb().rename("agreement: GYM", "Fit gym").unwrap();
        assert_eq!(report.thing.to_string(), "Agreement: Fit gym");
        assert_eq!((report.facts, report.merged), (1, false));
        let all = memory.all().unwrap();
        let gym = all.iter().find(|f| f.text.starts_with("The gym")).unwrap();
        assert_eq!(gym.links[0].to_string(), "Fit gym PAID_FROM Nordbank");
        assert!(!names(&memory).contains(&"Agreement: Gym".into()));
        let times = |facts: &[crate::domain::fact::Fact]| -> Vec<_> {
            facts.iter().map(|f| (f.text.clone(), f.added)).collect()
        };
        assert_eq!(times(&all), times(&before), "the facts stay as they are");
        // Another spelling of the same name.
        memory.kb().rename("fit gym", "FIT Gym").unwrap();
        assert!(names(&memory).contains(&"Agreement: FIT Gym".into()));
    }

    #[test]
    fn two_names_of_one_thing_become_one() {
        let memory = bank();
        let report = memory
            .kb()
            .rename("Nordbank", "nordbank current account")
            .unwrap();
        assert_eq!((report.facts, report.merged), (2, true));
        let all = memory.all().unwrap();
        let links: Vec<String> = all
            .iter()
            .flat_map(|f| f.links.iter().map(ToString::to_string))
            .collect();
        assert_eq!(
            links,
            [
                "Gym PAID_FROM Nordbank current account",
                "I HAS Penicillin allergy"
            ]
        );
    }

    #[test]
    fn a_kind_is_corrected_when_the_links_allow_it() {
        let memory = bank();
        memory
            .kb()
            .rename("Penicillin allergy", "Document: Penicillin allergy")
            .unwrap();
        assert!(names(&memory).contains(&"Document: Penicillin allergy".into()));
        let refused = |name: &str, to: &str| {
            let e = memory.kb().rename(name, to).unwrap_err();
            format!("{e:#}")
        };
        let e = refused("Nordbank", "Organization: Nordbank");
        assert!(e.contains("Gym PAID_FROM Nordbank"), "{e}");
        let e = refused("Nordbnk", "Wise");
        assert!(
            e.contains("no thing") && e.contains("`Account: Nordbank`"),
            "{e}"
        );
        assert!(refused("Gym", "Agreement: Gym").contains("already"));
        assert_eq!(memory.writes.get(), 1);
    }
}
