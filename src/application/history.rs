//! Refresh and bounded lookup for project history, separate from code indexing.

use crate::domain::history::{HistoryHit, HistoryImportReport, HistoryQuery};
use crate::ports::history::{HistorySource, HistoryStore};
use anyhow::Result;
use std::path::Path;

pub const HISTORY_RESULTS: usize = 20;

pub fn sync(
    source: &dyn HistorySource,
    store: &dyn HistoryStore,
    root: &Path,
    alias: &str,
    full: bool,
) -> Result<HistoryImportReport> {
    let repository = source.identify(root, alias)?;
    let checkpoint = store.checkpoint(&repository.key)?;
    let batch = source.collect(root, repository, checkpoint.as_ref(), full)?;
    store.apply(&batch)
}

pub fn search(
    store: &dyn HistoryStore,
    query: &HistoryQuery,
    limit: usize,
) -> Result<Vec<HistoryHit>> {
    store.search(query, limit.min(HISTORY_RESULTS))
}
