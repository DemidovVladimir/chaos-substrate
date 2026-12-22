//! What the use-cases need from the outside world, as a trait. The adapter
//! implements it; the application sees nothing else.

use crate::domain::fact::{Fact, Row};
use crate::domain::graph::{self, Link, Things};
use crate::domain::topic::Topic;
use anyhow::Result;

/// Where the facts live. This is the original; everything else is a copy.
pub trait Facts {
    /// Every current fact, by topic, then by age.
    fn all(&self) -> Result<Vec<Fact>>;

    /// Current answer rows in the requested topic hierarchies, in canonical order.
    fn topic_rows(&self, topics: &[Topic]) -> Result<Vec<Row>> {
        Ok(self
            .all()?
            .into_iter()
            .filter(|fact| topics.iter().any(|topic| fact.topic.is_in(topic)))
            .map(Row::from)
            .collect())
    }

    /// Every named thing, in normalized key order.
    fn known_things(&self) -> Result<Things> {
        Ok(Things::of(&self.all()?))
    }

    /// All names for canonical spelling and near-name suggestions, links touching
    /// the requested things, and the first `limit` matching rows. Match explicit
    /// ABOUT facts first, then text-only mentions, with one consistent snapshot.
    fn thing_scope(&self, names: &[String], limit: usize) -> Result<ThingScope> {
        let all = self.all()?;
        let known = Things::of(&all);
        let names: Vec<&str> = names
            .iter()
            .map(|raw| {
                let (_, name) = graph::split(raw);
                known.get(name).map_or(name, |thing| thing.name.as_str())
            })
            .collect();
        let keys: Vec<String> = names.iter().map(|name| graph::key(name)).collect();
        let links = all
            .iter()
            .flat_map(|f| &f.links)
            .filter(|l| keys.iter().any(|key| l.touches(key)))
            .cloned()
            .collect();
        let (mut selected, rest): (Vec<_>, Vec<_>) = all
            .into_iter()
            .partition(|f| f.about.iter().any(|t| keys.contains(&t.key())));
        selected.extend(
            rest.into_iter()
                .filter(|f| names.iter().any(|name| graph::is_named_in(name, &f.text))),
        );
        let total = selected.len();
        Ok(ThingScope {
            known,
            links,
            facts: selected.into_iter().take(limit).map(Row::from).collect(),
            total,
        })
    }

    /// The current fact keyed by `print`, or up to `limit` lexical matches
    /// for `terms`. The exact lookup and the alternatives share one snapshot.
    fn lookup(&self, print: &str, terms: &[String], limit: usize) -> Result<Lookup>;

    /// What the facts say that hold any of `terms` (a trailing `*` means any ending) in
    /// their text, topic, words or earlier versions, best match first, at
    /// most `limit`.
    fn search(&self, terms: &[String], limit: usize) -> Result<Vec<Row>>;

    /// One change: `decide` gets every current fact and answers with the edit
    /// to make. No other writer comes in between, the edit is made whole or
    /// not at all, and an error means nothing was changed. An edit that breaks
    /// the ontology ([`graph::verify`]) is refused. An empty edit writes
    /// nothing.
    fn change(&self, decide: &dyn Fn(&[Fact]) -> Result<Edit>) -> Result<Saved>;
}

/// Read-only thing projection for one consistent snapshot.
#[derive(Debug, Default)]
pub struct ThingScope {
    pub known: Things,
    pub links: Vec<Link>,
    pub facts: Vec<Row>,
    pub total: usize,
}

/// An exact hit contains all stored metadata. A miss contains lexical matches.
#[derive(Debug, PartialEq)]
pub enum Lookup {
    Known(Fact),
    Similar(Vec<Row>),
}

/// Facts to take out, by fingerprint and with their earlier versions, then
/// facts to put in. A changed fact is taken out and put in again. The store
/// fills in the times that are `None`.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Edit {
    pub remove: Vec<String>,
    pub put: Vec<Fact>,
}

impl Edit {
    pub fn is_empty(&self) -> bool {
        self.remove.is_empty() && self.put.is_empty()
    }
}

/// A change that was made.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Saved {
    /// What went wrong after the facts were safe: the Markdown copy could not
    /// be written, say.
    pub warning: Option<String>,
}
