//! Persist communities and preserve compatible summary vectors during re-clustering.
use super::{
    decode, list, model_key, params, str_value, to_row, uuid_value, value_map, vector_value,
    RelateStore, VectorKind,
};
use crate::domain::model::{Community, ModelRef};
use crate::ports::community_store::CommunityStore;
use anyhow::{ensure, Context, Result};
use async_trait::async_trait;
use relate::{Connection, Value};
use std::collections::BTreeMap;
use uuid::Uuid;

const BATCH: usize = 512;

fn uuid(value: &Value) -> Result<Uuid> {
    Ok(Uuid::parse_str(
        value.as_string().context("expected stored UUID")?,
    )?)
}

fn write_summary(
    conn: &mut Connection,
    id: Uuid,
    repo: Uuid,
    hash: Value,
    model: &ModelRef,
    coordinates: Value,
) -> Result<()> {
    let label = VectorKind::Summary.label(model.dimensions);
    let props = value_map(params([
        ("key", uuid_value(id)),
        ("community_id", uuid_value(id)),
        ("repo_id", uuid_value(repo)),
        ("summary_hash", hash),
        ("provider", str_value(&model.provider)),
        ("model_id", str_value(&model.model_id)),
        ("dimensions", Value::Int(model.dimensions as i64)),
        ("model_key", str_value(model_key(model))),
    ]));
    conn.query_with_params(
        &format!("MATCH (c:CodeCommunity {{id:$id}}) CREATE (v:CodeSummaryEmbedding:{label}) SET v += $props SET v.embedding=vector($coordinates,{},FLOAT32) CREATE (c)-[:HAS_SUMMARY]->(v)", model.dimensions),
        params([("id",uuid_value(id)),("props",props),("coordinates",coordinates)]),
    )?;
    Ok(())
}

#[async_trait]
impl CommunityStore for RelateStore {
    async fn replace_communities(
        &self,
        repo: Uuid,
        communities: &[Community],
        members: &[(Uuid, Uuid)],
    ) -> Result<()> {
        self.write(|conn| {
            let repo_param = || params([("repo", uuid_value(repo))]);
            let mut saved = BTreeMap::new();
            for row in conn.query_with_params(
                "MATCH (c:CodeCommunity {repo_id:$repo})-[:HAS_SUMMARY]->(v:CodeSummaryEmbedding) WHERE c.summary_hash IS NOT NULL AND v.summary_hash=c.summary_hash RETURN c.summary_hash,v.provider,v.model_id,v.dimensions,v.embedding ORDER BY c.summary_hash,c.id",
                repo_param(),
            )?.rows {
                let hash = row[0].as_string().context("expected summary hash")?.to_owned();
                let model = ModelRef {
                    provider: row[1].as_string().context("expected summary provider")?.to_owned(),
                    model_id: row[2].as_string().context("expected summary model")?.to_owned(),
                    dimensions: usize::try_from(row[3].as_int().context("expected summary dimensions")?)?,
                };
                let coordinates = vector_value(super::vector_f32(&row[4])?)?;
                saved.entry(hash).or_insert((model, coordinates));
            }
            conn.query_with_params("MATCH (v:CodeSummaryEmbedding {repo_id:$repo}) DETACH DELETE v",repo_param())?;
            conn.query_with_params("MATCH (c:CodeCommunity {repo_id:$repo}) DETACH DELETE c",repo_param())?;
            for batch in communities.chunks(BATCH) {
                let rows = batch.iter().map(|community| {
                    let mut community = community.clone();
                    community.repo_id = repo;
                    to_row(&community)
                }).collect::<Result<Vec<_>>>()?;
                conn.query_with_params("UNWIND $rows AS r CREATE (c:CodeCommunity) SET c += r",params([("rows",list(rows))]))?;
            }
            for batch in members.chunks(BATCH) {
                let rows = batch.iter().map(|(community,node)| value_map(params([("community",uuid_value(*community)),("node",uuid_value(*node))])));
                conn.query_with_params("UNWIND $rows AS r MATCH (c:CodeCommunity {id:r.community,repo_id:$repo}),(n:CodeNode {id:r.node}) MERGE (c)-[:MEMBER]->(n)",params([("repo",uuid_value(repo)),("rows",list(rows))]))?;
            }
            for community in communities {
                if let Some(hash) = &community.summary_hash {
                    if let Some((model, coordinates)) = saved.get(hash) {
                        write_summary(conn,community.id,repo,str_value(hash),model,coordinates.clone())?;
                    }
                }
            }
            Ok(())
        })
    }

    async fn load_communities(&self, repo: Uuid) -> Result<Vec<Community>> {
        self.read(|conn| {
            conn.query_with_params(
                "MATCH (c:CodeCommunity {repo_id:$repo}) RETURN properties(c) ORDER BY c.member_count DESC,c.label,c.id",
                params([("repo",uuid_value(repo))]),
            )?.rows.iter().map(|row| decode(&row[0])).collect()
        })
    }

    async fn load_members(&self, repo: Uuid) -> Result<Vec<(Uuid, Uuid)>> {
        self.read(|conn| {
            conn.query_with_params(
                "MATCH (c:CodeCommunity {repo_id:$repo})-[:MEMBER]->(n:CodeNode) RETURN c.id,n.id ORDER BY c.id,n.id",
                params([("repo",uuid_value(repo))]),
            )?.rows.iter().map(|row| Ok((uuid(&row[0])?,uuid(&row[1])?))).collect()
        })
    }

    async fn communities_needing_summary(
        &self,
        repo: Uuid,
        model: &ModelRef,
    ) -> Result<Vec<Community>> {
        self.read(|conn| {
            conn.query_with_params(
                "MATCH (c:CodeCommunity {repo_id:$repo}) WHERE c.summary IS NOT NULL AND NOT EXISTS { MATCH (c)-[:HAS_SUMMARY]->(v:CodeSummaryEmbedding) WHERE v.model_key=$model AND (v.summary_hash=c.summary_hash OR (v.summary_hash IS NULL AND c.summary_hash IS NULL)) } RETURN properties(c) ORDER BY c.member_count DESC,c.label,c.id",
                params([("repo",uuid_value(repo)),("model", str_value(model_key(model)))]),
            )?.rows.iter().map(|row| decode(&row[0])).collect()
        })
    }

    async fn save_summary_embedding(
        &self,
        id: Uuid,
        model: &ModelRef,
        embedding: &[f32],
    ) -> Result<()> {
        ensure!(
            embedding.len() == model.dimensions,
            "summary embedding has {} dimensions; model {} expects {}",
            embedding.len(),
            model.model_id,
            model.dimensions
        );
        let coordinates = vector_value(embedding)?;
        self.ensure_vector_index(VectorKind::Summary, model.dimensions)?;
        self.write(|conn| {
            let id_param = || params([("id",uuid_value(id))]);
            let rows = conn.query_with_params("MATCH (c:CodeCommunity {id:$id}) RETURN c.repo_id,c.summary_hash",id_param())?.rows;
            let Some(row) = rows.first() else { return Ok(()); };
            conn.query_with_params("MATCH (c:CodeCommunity {id:$id})-[:HAS_SUMMARY]->(v:CodeSummaryEmbedding) DETACH DELETE v",id_param())?;
            write_summary(conn,id,uuid(&row[0])?,row[1].clone(),model,coordinates)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::postgres::Postgres;
    use crate::adapters::relate_store::{params, uuid_value};
    use crate::domain::model::{IndexBundle, Node, NodeKind, Repo};
    use crate::ports::index_store::IndexStore;

    async fn exercise(store: &dyn CommunityStore, repo: Uuid, member: Uuid) {
        let id = Uuid::new_v4();
        let second = Uuid::new_v4();
        let original = Community {
            id,
            repo_id: repo,
            label: "Core".into(),
            member_count: 1,
            summary: Some("A source-backed feature".into()),
            summary_hash: Some("unchanged-summary".into()),
            top_members: vec!["resolve".into()],
            files: vec!["src/a.rs".into()],
        };
        let model = ModelRef {
            provider: "test".into(),
            model_id: "revision-1".into(),
            dimensions: 3,
        };
        let other_model = ModelRef {
            model_id: "revision-2".into(),
            ..model.clone()
        };
        let same = std::slice::from_ref(&original);
        let missing_member = Uuid::new_v4();
        store
            .replace_communities(
                repo,
                same,
                &[(id, member), (id, member), (id, missing_member)],
            )
            .await
            .unwrap();
        assert_eq!(store.load_communities(repo).await.unwrap(), same);
        assert_eq!(store.load_members(repo).await.unwrap(), [(id, member)]);
        assert_eq!(
            store
                .communities_needing_summary(repo, &model)
                .await
                .unwrap(),
            same
        );
        store
            .save_summary_embedding(id, &model, &[1., 0., 0.])
            .await
            .unwrap();
        assert!(store
            .communities_needing_summary(repo, &model)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            store
                .communities_needing_summary(repo, &other_model)
                .await
                .unwrap(),
            same
        );
        assert!(store
            .save_summary_embedding(id, &model, &[1., 0.])
            .await
            .is_err());
        assert!(store
            .communities_needing_summary(repo, &model)
            .await
            .unwrap()
            .is_empty());

        let moved = Community {
            id: second,
            ..original.clone()
        };
        store
            .replace_communities(repo, std::slice::from_ref(&moved), &[(second, member)])
            .await
            .unwrap();
        assert_eq!(
            store.load_communities(repo).await.unwrap(),
            std::slice::from_ref(&moved)
        );
        assert!(store
            .communities_needing_summary(repo, &model)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(store.load_members(repo).await.unwrap(), [(second, member)]);
        assert!(store
            .replace_communities(repo, &[moved.clone(), moved.clone()], &[])
            .await
            .is_err());
        assert_eq!(
            store.load_communities(repo).await.unwrap(),
            std::slice::from_ref(&moved)
        );
        assert!(store
            .communities_needing_summary(repo, &model)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(store.load_members(repo).await.unwrap(), [(second, member)]);

        let changed = Community {
            summary_hash: Some("changed-summary".into()),
            summary: Some("New".into()),
            ..moved
        };
        store
            .replace_communities(repo, std::slice::from_ref(&changed), &[(second, member)])
            .await
            .unwrap();
        assert_eq!(
            store
                .communities_needing_summary(repo, &model)
                .await
                .unwrap(),
            [changed]
        );
    }

    fn member_node(repo: Uuid, id: Uuid) -> Node {
        Node {
            id,
            repo_id: repo,
            file_id: None,
            kind: NodeKind::Function,
            stable_id: "resolve".into(),
            name: "resolve".into(),
            signature: None,
            doc: None,
            line_start: None,
            line_end: None,
            metadata: serde_json::json!({}),
        }
    }

    #[tokio::test]
    async fn community_contract_against_relate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("code.rl");
        let store = RelateStore::open(&path, true).unwrap();
        let repo = Uuid::new_v4();
        let member = Uuid::new_v4();
        store
            .write(|c| {
                c.query_with_params(
                    "CREATE (n:CodeNode) SET n += $row",
                    params([("row", super::super::node_row(&member_node(repo, member))?)]),
                )?;
                c.query_with_params(
                    "CREATE (:CodeRepo {id:$id,root_path:'/repo'})",
                    params([("id", uuid_value(repo))]),
                )?;
                Ok(())
            })
            .unwrap();
        exercise(&store, repo, member).await;
    }

    #[tokio::test]
    async fn community_contract_against_postgres() {
        let Ok(url) = std::env::var("CHAOS_COMMUNITY_TEST_DATABASE_URL") else {
            return;
        };
        let store = Postgres::connect(&url).await.unwrap();
        store.migrate(true).await.unwrap();
        let repo = Uuid::new_v4();
        let member = Uuid::new_v4();
        store
            .upsert_repo(&Repo {
                id: repo,
                name: "test".into(),
                root_path: "/repo".into(),
                commit_sha: None,
                worktree_paths: None,
                listing_rules: None,
            })
            .await
            .unwrap();
        store
            .replace_repo(
                repo,
                &IndexBundle {
                    nodes: vec![member_node(repo, member)],
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        exercise(&store, repo, member).await;
    }
}
