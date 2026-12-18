use anyhow::Result;
use async_trait::async_trait;
use chaos_substrate::adapters::{fs_pages::FsPages, postgres::Postgres, relate_store::RelateStore};
use chaos_substrate::application::feature::{feature, Deps, FeatureRequest};
use chaos_substrate::domain::{
    hash,
    model::{Chunk, ChunkKind, Community, IndexBundle, Language, Node, NodeKind, Repo, SourceFile},
};
use chaos_substrate::ports::{
    community_store::CommunityStore, embedder::Embedder, index_store::IndexStore,
    search_store::SearchStore,
};
use serde_json::json;
use std::path::Path;
use uuid::Uuid;

// Four projected coordinates from the existing EmbeddingGemma search fixture.
// Here they test routing, not the model's retrieval quality.
const QUESTION: [f32; 4] = [-0.15065223, 0.014665227, 0.018337203, -0.024480274];

struct FixtureEmbedder;
#[async_trait]
impl Embedder for FixtureEmbedder {
    fn provider(&self) -> &'static str {
        "ollama"
    }
    fn model_id(&self) -> &str {
        "embeddinggemma-fixture-projection"
    }
    fn dimensions(&self) -> usize {
        4
    }
    async fn embed(&self, _: &str) -> Result<Vec<f32>> {
        Ok(QUESTION.to_vec())
    }
}

fn unit(bundle: &mut IndexBundle, repo: &Repo, path: &str, name: &str, body: &str) -> Uuid {
    let file = SourceFile {
        id: hash::scoped_id(repo.id, path),
        repo_id: repo.id,
        path: path.into(),
        language: Language::TypeScript,
        content_hash: hash::sha256_hex(body),
        line_count: 20,
    };
    let stable = format!("typescript:{path}:function:{name}");
    let node = Node {
        id: hash::scoped_id(repo.id, &stable),
        repo_id: repo.id,
        file_id: Some(file.id),
        kind: NodeKind::Function,
        stable_id: stable,
        name: name.into(),
        signature: None,
        doc: None,
        line_start: Some(1),
        line_end: Some(20),
        metadata: json!({}),
    };
    let header = format!("// file: {path} (typescript) L1-20\n// kind: function name: {name}");
    let chunk = Chunk {
        id: hash::scoped_id(repo.id, &format!("{path}:1")),
        repo_id: repo.id,
        file_id: Some(file.id),
        node_id: Some(node.id),
        kind: ChunkKind::Unit,
        header,
        body: body.into(),
        content_hash: hash::sha256_hex(body),
        line_start: Some(1),
        line_end: Some(20),
        metadata: json!({}),
    };
    let id = node.id;
    bundle.files.push(file);
    bundle.nodes.push(node);
    bundle.chunks.push(chunk);
    id
}

async fn check<S: IndexStore + SearchStore + CommunityStore>(store: &S) -> Result<()> {
    let root_path = format!("/tmp/exact-declarations-{}", Uuid::new_v4());
    let repo = Repo {
        id: hash::repo_id(&root_path),
        name: "declaration fixture".into(),
        root_path,
        commit_sha: None,
        worktree_paths: None,
        listing_rules: None,
    };
    store.upsert_repo(&repo).await?;
    let mut bundle = IndexBundle::default();
    let members: Vec<_> = (0..24)
        .map(|i| {
            unit(
                &mut bundle,
                &repo,
                &format!("__tests__/{i:02}.ts"),
                &format!("testInitialize{i}"),
                &format!("function testInitialize{i}() {{ initializeAccount(); }}"),
            )
        })
        .collect();
    let declaration = "function initializeAccount() { return makeAccount(); }";
    unit(
        &mut bundle,
        &repo,
        "src/account.ts",
        "initializeAccount",
        declaration,
    );
    unit(
        &mut bundle,
        &repo,
        "src/other.ts",
        "initializeAccount",
        "function initializeAccount() { return alternativeAccount(); }",
    );
    unit(
        &mut bundle,
        &repo,
        "src/casing.ts",
        "InitializeAccount",
        "function InitializeAccount() {}",
    );
    store.replace_repo(repo.id, &bundle).await?;
    let embedder = FixtureEmbedder;
    let model = embedder.model_ref().await?;
    let embeddings: Vec<_> = bundle
        .chunks
        .iter()
        .filter(|c| members.contains(&c.node_id.unwrap()))
        .map(|c| (c.id, hash::sha256_hex(&c.text()), QUESTION.to_vec()))
        .collect();
    store.save_embeddings(&model, &embeddings).await?;
    let community = Community {
        id: hash::scoped_id(repo.id, "tests"),
        repo_id: repo.id,
        label: "tests".into(),
        member_count: members.len() as i32,
        summary: Some("initializing account tests".into()),
        summary_hash: Some(hash::sha256_hex("initializing account tests")),
        top_members: vec![],
        files: bundle
            .files
            .iter()
            .take(members.len())
            .map(|f| f.path.clone())
            .collect(),
    };
    let memberships: Vec<_> = members.iter().map(|n| (community.id, *n)).collect();
    store
        .replace_communities(repo.id, std::slice::from_ref(&community), &memberships)
        .await?;
    store
        .save_summary_embedding(community.id, &model, &QUESTION)
        .await?;

    let answer = feature(
        Deps {
            search: store,
            communities: store,
            embedder: &embedder,
            pages: &FsPages,
        },
        &repo,
        Path::new(&repo.root_path),
        FeatureRequest {
            budget_tokens: 1000,
            persist: false,
            ..FeatureRequest::new("Where is initializeAccount defined?")
        },
    )
    .await?;
    assert_eq!(answer.features[0].label, "tests");
    assert_eq!(answer.excerpts[0].path, "src/account.ts");
    assert!(answer.excerpts[0].code.contains(declaration));
    assert_eq!(answer.excerpts[1].path, "src/other.ts");
    assert!(answer.tokens_used <= 1000);
    Ok(())
}

#[tokio::test]
async fn relate_exact_declarations_survive_routed_test_and_call_noise() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = RelateStore::open(&dir.path().join("code.rl"), true)?;
    check(&store).await
}

#[tokio::test]
async fn postgres_exact_declarations_survive_routed_test_and_call_noise() -> Result<()> {
    let Ok(url) = std::env::var("CHAOS_DECLARATION_TEST_DATABASE_URL") else {
        eprintln!("CHAOS_DECLARATION_TEST_DATABASE_URL not set; skipping Postgres fixture");
        return Ok(());
    };
    let store = Postgres::connect(&url).await?;
    store.migrate(false).await?;
    check(&store).await
}
