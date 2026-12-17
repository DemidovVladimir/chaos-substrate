//! The use-cases — `remember`, `forget`, `check`, `search`, `topics`, `read`,
//! `things`, `rename`, `import`, and the `overview` behind the dashboard —
//! written against the port only.

pub mod check;
pub mod forget;
pub mod import;
pub mod read;
pub mod remember;
pub mod rename;
pub mod search;
#[cfg(test)]
mod testing;
pub mod things;
pub mod topics;

use crate::domain::fact::Fact;
use crate::domain::text;
use crate::ports::Facts;
use anyhow::{Context, Result};

/// The knowledge base.
#[derive(Clone, Copy)]
pub struct Kb<'a> {
    pub facts: &'a dyn Facts,
}

/// The fact among `facts` with exactly the words of `text`.
fn same<'f>(facts: &'f [Fact], text: &str) -> Result<Option<&'f Fact>> {
    let print = fingerprint(text)?;
    Ok(facts.iter().find(|f| f.fingerprint() == print))
}

fn fingerprint(text: &str) -> Result<String> {
    text::fingerprint(text).context("the text is empty (no letters or digits)")
}
