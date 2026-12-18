//! An in-memory store for the use-case tests.

use crate::application::Kb;
use crate::domain::fact::{Fact, Moment, Row};
use crate::domain::graph::{self, Things};
use crate::domain::text;
use crate::domain::topic::Topic;
use crate::ports::{Edit, Facts, Lookup, Saved};
use anyhow::Result;
use std::cell::{Cell, RefCell};

#[derive(Default)]
pub struct Memory {
    facts: RefCell<Vec<Fact>>,
    clock: Cell<i64>,
    pub writes: Cell<usize>,
    pub reads: Cell<usize>,
    pub warning: RefCell<Option<String>>,
}

pub fn fact(topic: &str, text: &str, words: &str) -> Fact {
    Fact::new(Topic::parse(topic).unwrap(), text, words).unwrap()
}

/// `fact` about `about`, with `links`.
pub fn tagged(mut fact: Fact, about: &str, links: &str) -> Fact {
    let read = Things::default().read(&[about.into()], &[links.into()]);
    let (about, links) = read.unwrap();
    fact.tag(about, links);
    fact
}

impl Memory {
    pub fn kb(&self) -> Kb<'_> {
        Kb { facts: self }
    }

    /// Three facts under three topics, one of them about nothing.
    pub fn sample() -> Memory {
        let memory = Memory::default();
        let put = vec![
            tagged(
                fact("Car > Oil", "I change the oil every 10 000 km.", "engine"),
                "Object: Car",
                "",
            ),
            fact("Car", "Winter tyres go on in November.", ""),
            tagged(
                fact("Health", "Allergic to penicillin.", "antibiotic doctor"),
                "Person: I; Concept: Penicillin allergy",
                "I HAS Penicillin allergy",
            ),
        ];
        memory
            .change(&|_| {
                Ok(Edit {
                    remove: vec![],
                    put: put.clone(),
                })
            })
            .unwrap();
        memory.writes.set(0);
        memory.reads.set(0);
        memory
    }

    pub fn texts(&self) -> Vec<String> {
        let facts = self.all().unwrap();
        facts.into_iter().map(|f| f.text).collect()
    }

    fn now(&self) -> Option<Moment> {
        self.clock.set(self.clock.get() + 1);
        Some(Moment(self.clock.get()))
    }
}

impl Facts for Memory {
    fn all(&self) -> Result<Vec<Fact>> {
        self.reads.set(self.reads.get() + 1);
        let mut facts = self.facts.borrow().clone();
        facts.sort_by(|a, b| (&a.topic, a.added).cmp(&(&b.topic, b.added)));
        Ok(facts)
    }

    fn lookup(&self, print: &str, terms: &[String], limit: usize) -> Result<Lookup> {
        let facts = self.all()?;
        if let Some(fact) = facts.iter().find(|f| f.fingerprint() == print) {
            return Ok(Lookup::Known(fact.clone()));
        }
        Ok(Lookup::Similar(search(facts, terms, limit)))
    }

    fn search(&self, terms: &[String], limit: usize) -> Result<Vec<Row>> {
        Ok(search(self.all()?, terms, limit))
    }

    fn change(&self, decide: &dyn Fn(&[Fact]) -> Result<Edit>) -> Result<Saved> {
        let edit = decide(&self.all()?)?;
        if edit.is_empty() {
            return Ok(Saved::default());
        }
        let mut facts = self.facts.borrow().clone();
        facts.retain(|f| !edit.remove.contains(&f.fingerprint()));
        for mut fact in edit.put {
            fact.added = fact.added.or_else(|| self.now());
            for past in &mut fact.replaced {
                past.until = past.until.or_else(|| self.now());
            }
            facts.push(fact);
        }
        graph::verify(&facts)?;
        self.facts.replace(facts);
        self.writes.set(self.writes.get() + 1);
        Ok(Saved {
            warning: self.warning.borrow().clone(),
        })
    }
}

fn search(mut facts: Vec<Fact>, terms: &[String], limit: usize) -> Vec<Row> {
    let hits = |f: &Fact| {
        let past: Vec<&str> = f.replaced.iter().map(|p| p.text.as_str()).collect();
        let all = format!("{} {} {} {}", f.text, f.topic, f.words, past.join(" "));
        let own = text::terms(&all);
        terms.iter().filter(|t| own.contains(t)).count()
    };
    facts.retain(|f| hits(f) > 0);
    facts.sort_by_key(|f| std::cmp::Reverse(hits(f)));
    facts.truncate(limit);
    facts.into_iter().map(Row::from).collect()
}
