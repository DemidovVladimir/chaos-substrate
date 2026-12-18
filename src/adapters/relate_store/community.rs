//! Community persistence and summary embedding contract.
use super::RelateStore;
use crate::domain::model::{Community, ModelRef};
use crate::ports::community_store::CommunityStore;
use anyhow::{bail, Result};
use async_trait::async_trait;
use uuid::Uuid;

#[async_trait]
impl CommunityStore for RelateStore {
    async fn replace_communities(
        &self,
        _: Uuid,
        _: &[Community],
        _: &[(Uuid, Uuid)],
    ) -> Result<()> {
        bail!("Relate community replacement is not implemented")
    }
    async fn load_communities(&self, _: Uuid) -> Result<Vec<Community>> {
        Ok(Vec::new())
    }
    async fn load_members(&self, _: Uuid) -> Result<Vec<(Uuid, Uuid)>> {
        Ok(Vec::new())
    }
    async fn communities_needing_summary(&self, _: Uuid, _: &ModelRef) -> Result<Vec<Community>> {
        Ok(Vec::new())
    }
    async fn save_summary_embedding(&self, _: Uuid, _: &ModelRef, _: &[f32]) -> Result<()> {
        bail!("Relate summary persistence is not implemented")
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
        assert_eq!(store.load_communities(repo).await.unwrap(), [moved.clone()]);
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
        assert_eq!(store.load_communities(repo).await.unwrap(), [moved.clone()]);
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
