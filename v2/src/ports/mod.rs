//! What the use-cases need from the outside world, as a trait. The adapter
//! implements it; the application sees nothing else.

use crate::domain::fact::{Fact, Row};
#[cfg(doc)]
use crate::domain::graph;
use anyhow::Result;

/// Where the facts live. This is the original; everything else is a copy.
pub trait Facts {
    /// Every current fact, by topic, then by age.
    fn all(&self) -> Result<Vec<Fact>>;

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
