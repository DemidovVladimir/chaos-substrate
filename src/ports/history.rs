//! Source collection and independent provenance store ports.

use crate::domain::history::{
    HistoryBatch, HistoryCheckpoint, HistoryHit, HistoryImportReport, HistoryQuery,
    HistoryRepository,
};
use anyhow::Result;
use std::path::Path;

pub trait HistorySource: Send + Sync {
    fn identify(&self, root: &Path, alias: &str) -> Result<HistoryRepository>;
    /// Collect from the identified checkout. Fail if its HEAD changes before
    /// collection finishes. A full provider scan reconciles absent records.
    fn collect(
        &self,
        root: &Path,
        repository: HistoryRepository,
        checkpoint: Option<&HistoryCheckpoint>,
        full: bool,
    ) -> Result<HistoryBatch>;
}

pub trait HistoryStore: Send + Sync {
    fn checkpoint(&self, repository: &str) -> Result<Option<HistoryCheckpoint>>;
    /// Publish a batch atomically if its expected generation still matches the
    /// stored checkpoint. A retry after competing work must collect anew.
    fn apply(&self, batch: &HistoryBatch) -> Result<HistoryImportReport>;
    fn search(&self, query: &HistoryQuery, limit: usize) -> Result<Vec<HistoryHit>>;
}
