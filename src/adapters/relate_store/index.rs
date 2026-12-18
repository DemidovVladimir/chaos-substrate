//! Relate implementation of the source graph and embedding cache port.
use super::RelateStore;
use crate::domain::model::{Chunk, IndexBundle, ModelRef, Repo};
use crate::ports::index_store::{Graph, IndexStore};
use anyhow::{bail, Result};
use async_trait::async_trait;
use uuid::Uuid;

#[async_trait]
impl IndexStore for RelateStore {
    async fn upsert_repo(&self, _: &Repo) -> Result<()> {
        bail!("Relate repository persistence is missing")
    }
    async fn find_repo(&self, _: &str) -> Result<Option<Repo>> {
        bail!("Relate repository lookup is missing")
    }
    async fn list_repos(&self) -> Result<Vec<Repo>> {
        bail!("Relate repository listing is missing")
    }
    async fn set_repo_stamp(&self, _: Uuid, _: Option<&str>, _: &[String], _: &str) -> Result<()> {
        bail!("Relate repository stamping is missing")
    }
    async fn replace_repo(&self, _: Uuid, _: &IndexBundle) -> Result<()> {
        bail!("Relate full graph replacement is missing")
    }
    async fn merge_files(&self, _: Uuid, _: &[String], _: &IndexBundle) -> Result<()> {
        bail!("Relate incremental graph replacement is missing")
    }
    async fn load_graph(&self, _: Uuid) -> Result<Graph> {
        bail!("Relate graph loading is missing")
    }
    async fn chunks_missing_embeddings(&self, _: Uuid, _: &ModelRef) -> Result<Vec<Chunk>> {
        bail!("Relate missing embedding lookup is missing")
    }
    async fn save_embeddings(&self, _: &ModelRef, _: &[(Uuid, String, Vec<f32>)]) -> Result<()> {
        bail!("Relate embedding persistence is missing")
    }
    async fn replace_rejected_chunk(
        &self,
        _: &Chunk,
        _: &ModelRef,
        _: &[(Chunk, Vec<f32>)],
    ) -> Result<()> {
        bail!("Relate strict replacement is missing")
    }
    async fn count_chunks(&self, _: Uuid) -> Result<i64> {
        bail!("Relate chunk count is missing")
    }
}

#[cfg(test)]
mod conformance;

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn relate_index_store_conformance() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("code.rl");
        let store = RelateStore::open(&path, true).unwrap();
        let states = conformance::exercise(&store, &[1., 0., 0.]).await.unwrap();
        assert_eq!(states.len(), 6);
        if let Ok(url) = std::env::var("CHAOS_INDEX_CONFORMANCE_DATABASE_URL") {
            let pg = crate::adapters::postgres::Postgres::connect(&url)
                .await
                .unwrap();
            pg.migrate(true).await.unwrap();
            let pg_states = conformance::exercise(&pg, &[1., 0., 0.]).await.unwrap();
            assert_eq!(
                states, pg_states,
                "Relate must preserve the same logical graph snapshots as Postgres"
            );
        }
        drop(store);
        let store = RelateStore::open(&path, false).unwrap();
        assert_eq!(store.list_repos().await.unwrap().len(), 2);
    }
}
