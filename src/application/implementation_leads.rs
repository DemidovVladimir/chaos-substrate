//! Bounded declaration leads from documentation-led feature evidence.
use super::feature::{Excerpt, GraphEdge};
use crate::domain::model::{Node, Repo};
use crate::ports::search_store::SearchStore;
use anyhow::Result;
use std::collections::HashMap;
use uuid::Uuid;

pub(crate) async fn discover(
    _search: &dyn SearchStore,
    _repo: &Repo,
    _excerpts: &[Excerpt],
    _graph: &[GraphEdge],
    _nodes: &HashMap<Uuid, Node>,
) -> Result<Option<String>> {
    Ok(None)
}
