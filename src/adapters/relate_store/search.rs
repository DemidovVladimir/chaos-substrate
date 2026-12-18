//! Retrieval channels over the Relate code graph.
use super::RelateStore;
use crate::domain::model::{Chunk, Community, Edge, ModelRef, Node, NodeKind};
use crate::ports::search_store::{Hit, SearchStore};
use anyhow::{bail, Result};
use async_trait::async_trait;
use uuid::Uuid;

#[async_trait]
impl SearchStore for RelateStore {
    async fn semantic(
        &self,
        _repo_id: Uuid,
        _model: &ModelRef,
        _query: &[f32],
        _file_ids: Option<&[Uuid]>,
        _limit: i64,
    ) -> Result<Vec<Hit>> {
        bail!("Relate semantic retrieval is not implemented")
    }
    async fn keyword(
        &self,
        _repo_id: Uuid,
        _query: &str,
        _file_ids: Option<&[Uuid]>,
        _limit: i64,
    ) -> Result<Vec<Hit>> {
        bail!("Relate keyword retrieval is not implemented")
    }
    async fn literal(
        &self,
        _repo_id: Uuid,
        _term: &str,
        _file_ids: Option<&[Uuid]>,
        _limit: i64,
    ) -> Result<Vec<Hit>> {
        bail!("Relate literal retrieval is not implemented")
    }
    async fn communities_by_embedding(
        &self,
        _repo_id: Uuid,
        _model: &ModelRef,
        _query: &[f32],
        _limit: i64,
    ) -> Result<Vec<(Community, f32)>> {
        bail!("Relate community retrieval is not implemented")
    }
    async fn community_file_ids(&self, _community_ids: &[Uuid]) -> Result<Vec<Uuid>> {
        bail!("Relate membership retrieval is not implemented")
    }
    async fn edges_for_nodes(&self, _repo_id: Uuid, _node_ids: &[Uuid]) -> Result<Vec<Edge>> {
        bail!("Relate edge retrieval is not implemented")
    }
    async fn nodes_by_ids(&self, _node_ids: &[Uuid]) -> Result<Vec<Node>> {
        bail!("Relate node retrieval is not implemented")
    }
    async fn chunks_for_nodes(&self, _node_ids: &[Uuid]) -> Result<Vec<Chunk>> {
        bail!("Relate chunk retrieval is not implemented")
    }
    async fn surfaces(
        &self,
        _repo_id: Uuid,
        _kinds: &[NodeKind],
        _file_ids: Option<&[Uuid]>,
    ) -> Result<Vec<Node>> {
        bail!("Relate surface retrieval is not implemented")
    }
    async fn file_paths(&self, _file_ids: &[Uuid]) -> Result<Vec<(Uuid, String)>> {
        bail!("Relate file retrieval is not implemented")
    }
    async fn graphql_fields(&self, _repo_id: Uuid, _coordinates: &[String]) -> Result<Vec<Node>> {
        bail!("Relate GraphQL field retrieval is not implemented")
    }
    async fn operations_selecting(
        &self,
        _repo_id: Uuid,
        _coordinates: &[String],
    ) -> Result<Vec<Node>> {
        bail!("Relate operation retrieval is not implemented")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::relate_store::{
        chunk_row, embedding_key, file_row, model_key, params, str_value, uuid_value, value_map,
        vector_value, VectorKind,
    };
    use crate::domain::{
        hash,
        model::{ChunkKind, Language, SourceFile},
    };
    use relate::{Connection, Value};
    use serde_json::json;

    // Leading four coordinates from four real EmbeddingGemma texts in the
    // local model fixture. The projection tests cosine/filters, not retrieval quality.
    const VECTORS: [[f32; 4]; 4] = [
        [-0.15065223, 0.014665227, 0.018337203, -0.024480274],
        [-0.09927742, 0.030038243, 0.033986676, -0.007469806],
        [-0.20457081, 0.002129755, -0.003378389, 0.003948291],
        [-0.099370286, -0.005144998, 0.022450408, 0.014775726],
    ];

    fn id(number: u128) -> Uuid {
        Uuid::from_u128(number)
    }
    fn model() -> ModelRef {
        ModelRef {
            provider: "ollama".into(),
            model_id: "embeddinggemma-fixture-projection".into(),
            dimensions: 4,
        }
    }
    fn file(number: u128, repo: u128, path: &str) -> SourceFile {
        SourceFile {
            id: id(number),
            repo_id: id(repo),
            path: path.into(),
            language: Language::Rust,
            content_hash: hash::sha256_hex(path),
            line_count: 20,
        }
    }
    fn chunk(number: u128, repo: u128, file: u128, line: i32, body: &str) -> Chunk {
        let header = format!("// fixture unit {number}");
        Chunk {
            id: id(number),
            repo_id: id(repo),
            file_id: Some(id(file)),
            node_id: None,
            kind: ChunkKind::Unit,
            content_hash: hash::sha256_hex(&format!("{header}\n{body}")),
            header,
            body: body.into(),
            line_start: Some(line),
            line_end: Some(line + 1),
            metadata: json!({"fixture":number}),
        }
    }
    fn put_chunk(
        c: &mut Connection,
        chunk: &Chunk,
        model: &ModelRef,
        vector: &[f32],
        stale: bool,
    ) -> Result<()> {
        c.query_with_params(
            "CREATE (k:CodeChunk) SET k += $row",
            params([("row", chunk_row(chunk)?)]),
        )?;
        let input = if stale {
            "stale".into()
        } else {
            hash::sha256_hex(&chunk.text())
        };
        let row = value_map(params([
            ("key", str_value(embedding_key(chunk.id, model))),
            ("repo_id", uuid_value(chunk.repo_id)),
            ("file_id", uuid_value(chunk.file_id.unwrap())),
            ("chunk_id", uuid_value(chunk.id)),
            ("provider", str_value(&model.provider)),
            ("model_id", str_value(&model.model_id)),
            ("dimensions", Value::Int(model.dimensions as i64)),
            ("model_key", str_value(model_key(model))),
            ("content_hash", str_value(input)),
        ]));
        c.query_with_params(&format!("MATCH (k:CodeChunk {{id:$id}}) CREATE (e:CodeEmbedding:{}) SET e += $row, e.embedding=vector($vector,{},FLOAT32) CREATE (k)-[:HAS_EMBEDDING]->(e)",VectorKind::Chunk.label(model.dimensions),model.dimensions),params([("id",uuid_value(chunk.id)),("row",row),("vector",vector_value(vector)?)]))?;
        Ok(())
    }
    fn fixture() -> (tempfile::TempDir, RelateStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = RelateStore::open(&dir.path().join("code.rl"), true).unwrap();
        let model = model();
        store
            .ensure_vector_index(VectorKind::Chunk, model.dimensions)
            .unwrap();
        store
            .write(|c| {
                for f in [
                    file(101, 100, "src/a.rs"),
                    file(102, 100, "src/b.rs"),
                    file(201, 200, "src/a.rs"),
                ] {
                    c.query_with_params(
                        "CREATE (f:CodeFile) SET f += $row",
                        params([("row", file_row(&f)?)]),
                    )?;
                }
                for (n, r, f, l, source, v, stale, other_model) in [
                    (
                        1,
                        100,
                        101,
                        1,
                        "fn zebra_mango() { /* needle_%\\ */ }",
                        0,
                        true,
                        false,
                    ),
                    (
                        4,
                        100,
                        101,
                        4,
                        "fn zebra_mango() { /* needle_%\\ */ }",
                        2,
                        false,
                        false,
                    ),
                    (
                        3,
                        100,
                        101,
                        3,
                        "fn zebra_mango() { /* needle_%\\ */ }",
                        2,
                        false,
                        false,
                    ),
                    (
                        2,
                        100,
                        101,
                        2,
                        "fn zebra_mango() { /* guard */ }",
                        1,
                        false,
                        false,
                    ),
                    (5, 100, 101, 5, "fn routeAudit() {}", 0, false, true),
                    (
                        6,
                        100,
                        102,
                        1,
                        "fn zebra_mango() { /* needle_%\\ */ }",
                        0,
                        false,
                        false,
                    ),
                    (
                        7,
                        200,
                        201,
                        1,
                        "fn zebra_mango() { /* needle_%\\ */ }",
                        0,
                        false,
                        false,
                    ),
                ] {
                    let chunk = chunk(n, r, f, l, source);
                    let effective = if other_model {
                        ModelRef {
                            model_id: "other-fixture-model".into(),
                            ..model.clone()
                        }
                    } else {
                        model.clone()
                    };
                    put_chunk(c, &chunk, &effective, &VECTORS[v], stale)?;
                }
                Ok(())
            })
            .unwrap();
        (dir, store)
    }

    #[tokio::test]
    async fn vector_scope_and_stale_hash_are_applied_before_limit() {
        let (_dir, store) = fixture();
        let hit = store
            .semantic(id(100), &model(), &VECTORS[0], Some(&[id(101)]), 1)
            .await
            .unwrap();
        assert_eq!(hit.len(), 1);
        assert_eq!(hit[0].chunk.id,id(3),"equal vectors tie by stable UUID, and stale/model/repo/file candidates cannot crowd out the live hit");
        assert!(
            (hit[0].score - 0.9711789).abs() < 1e-6,
            "return raw cosine, not Relate's normalized score"
        );
        let whole = store
            .semantic(id(100), &model(), &VECTORS[0], None, 1)
            .await
            .unwrap();
        assert_eq!(whole[0].chunk.id, id(6));
    }

    #[tokio::test]
    async fn keyword_splits_identifiers_and_literal_limits_each_file() {
        let (_dir, store) = fixture();
        let hits = store
            .keyword(id(100), "zebraMango", Some(&[id(102)]), 10)
            .await
            .unwrap();
        assert_eq!(hits.iter().map(|h| h.chunk.id).collect::<Vec<_>>(), [id(6)]);
        let hits = store
            .literal(id(100), "NEEDLE_%\\", None, 10)
            .await
            .unwrap();
        assert_eq!(
            hits.iter().map(|h| h.chunk.id).collect::<Vec<_>>(),
            [id(1), id(3), id(6)]
        );
    }
}
