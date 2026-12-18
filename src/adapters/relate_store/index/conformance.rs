//! Shared semantic fixture for the IndexStore contract. Scripted vectors are
//! test-only; separate real CLI benchmarks use actual per-input embeddings.
use crate::domain::chunking;
use crate::domain::hash;
use crate::domain::model::{
    Chunk, ChunkKind, Edge, EdgeKind, IndexBundle, Language, ModelRef, Node, NodeKind, Repo,
    SourceFile,
};
use crate::ports::index_store::IndexStore;
use anyhow::{ensure, Result};
use serde_json::json;
use uuid::Uuid;

pub(super) fn repo(label: &str) -> Repo {
    let root_path = format!("/tmp/relate-index-fixture-{label}");
    Repo {
        id: hash::repo_id(&root_path),
        name: label.into(),
        root_path,
        commit_sha: None,
        worktree_paths: None,
        listing_rules: None,
    }
}

pub(super) fn file(r: &Repo, path: &str) -> SourceFile {
    SourceFile {
        id: hash::scoped_id(r.id, &format!("file:{path}")),
        repo_id: r.id,
        path: path.into(),
        language: Language::Rust,
        content_hash: hash::sha256_hex(path),
        line_count: 40,
    }
}

pub(super) fn node(r: &Repo, file: Option<&SourceFile>, stable: &str) -> Node {
    Node {
        id: hash::scoped_id(r.id, stable),
        repo_id: r.id,
        file_id: file.map(|f| f.id),
        kind: if file.is_some() {
            NodeKind::Function
        } else {
            NodeKind::Repository
        },
        stable_id: stable.into(),
        name: stable.into(),
        signature: Some(format!("fn {stable}()")),
        doc: None,
        line_start: Some(2),
        line_end: Some(4),
        metadata: json!({"qualified_name": stable, "n":9007199254740993u64, "nested":{"unicode":"café"},"list":[1,null,"a"]}),
    }
}

fn edge(r: &Repo, from: &Node, to: &Node, kind: EdgeKind) -> Edge {
    Edge {
        id: hash::edge_id(from.id, to.id, kind.as_str()),
        repo_id: r.id,
        source_node_id: from.id,
        target_node_id: to.id,
        kind,
        confidence: 0.625,
    }
}

pub(super) fn chunk(
    r: &Repo,
    file: Option<&SourceFile>,
    node: Option<&Node>,
    body: &str,
    line: i32,
) -> Chunk {
    let path = file.map(|f| f.path.as_str()).unwrap_or("none");
    let header = format!(
        "// file: {path} (rust)  L{line}-{}\n// kind: function  name: {}",
        line + 1,
        node.map(|n| n.name.as_str()).unwrap_or("head")
    );
    let content_hash = chunking::content_hash(&header, body);
    Chunk {
        id: hash::scoped_id(r.id, &content_hash),
        repo_id: r.id,
        file_id: file.map(|f| f.id),
        node_id: node.map(|n| n.id),
        kind: ChunkKind::Unit,
        header,
        body: body.into(),
        content_hash,
        line_start: Some(line),
        line_end: Some(line + 1),
        metadata: json!({"nested": {"q":" café 😃"}}),
    }
}

pub(super) fn model(label: &str, dimensions: usize) -> ModelRef {
    ModelRef {
        provider: "ollama".into(),
        model_id: format!("embeddinggemma:latest@fixture#{label}"),
        dimensions,
    }
}

fn input_hash(c: &Chunk) -> String {
    hash::sha256_hex(&c.text())
}
pub(super) fn move_chunk(c: &Chunk, r: &Repo, file: &SourceFile, node: &Node, line: i32) -> Chunk {
    chunk(r, Some(file), Some(node), &c.body, line)
}

async fn state(s: &dyn IndexStore, r: &Repo) -> Result<serde_json::Value> {
    let graph = s.load_graph(r.id).await?;
    let all = s
        .chunks_missing_embeddings(r.id, &model("never-written", 3))
        .await?;
    Ok(
        json!({"repo":s.find_repo(&r.root_path).await?,"files":graph.files,"nodes":graph.nodes,"edges":graph.edges,"chunks":all,"count":s.count_chunks(r.id).await?}),
    )
}

async fn keys(s: &dyn IndexStore, r: &Repo, m: &ModelRef) -> Result<Vec<Uuid>> {
    let mut ids: Vec<_> = s
        .chunks_missing_embeddings(r.id, m)
        .await?
        .into_iter()
        .map(|c| c.id)
        .collect();
    ids.sort();
    Ok(ids)
}

pub async fn exercise(s: &dyn IndexStore, vector: &[f32]) -> Result<Vec<serde_json::Value>> {
    let a = repo("a");
    let b = repo("b");
    let mut results = Vec::new();
    let fa = file(&a, "src/a.rs");
    let fb = file(&a, "src/b.rs");
    let other = file(&b, "src/a.rs");
    let root = node(&a, None, "repo");
    let n1 = node(&a, Some(&fa), "caller");
    let n2 = node(&a, Some(&fb), "target");
    let gone = node(&a, Some(&fb), "vanished");
    let independent = node(&b, Some(&other), "caller");
    let c1 = chunk(&a, Some(&fa), Some(&n1), "fn caller() { target(); }", 2);
    let c2 = chunk(&a, Some(&fb), Some(&n2), "fn target() { /* café 😃 */ }", 4);
    let c3 = chunk(&a, Some(&fb), Some(&gone), "fn vanished() {}", 8);
    let mut cross = chunk(
        &a,
        Some(&fa),
        Some(&gone),
        "// retained source referring to deleted node",
        10,
    );
    cross.kind = ChunkKind::FileHead;
    cross.metadata["source_spans"] = json!([{ "start":0,"end":cross.body.len(),"line_start":10}]);
    let cb = chunk(&b, Some(&other), Some(&independent), "fn caller() {}", 2);
    let incoming = edge(&a, &n1, &n2, EdgeKind::Calls);
    let doomed = edge(&a, &n1, &gone, EdgeKind::Calls);
    let outgoing = edge(&a, &n2, &n1, EdgeKind::Calls);
    let root_incoming = edge(&a, &root, &n2, EdgeKind::Contains);
    let alternate = edge(&a, &n1, &n2, EdgeKind::Imports);
    let invalid = Edge {
        target_node_id: Uuid::new_v4(),
        ..incoming.clone()
    };
    let duplicate = Edge {
        id: Uuid::new_v4(),
        confidence: 0.125,
        ..incoming.clone()
    };
    let valid = vec![
        incoming.clone(),
        doomed.clone(),
        outgoing.clone(),
        root_incoming.clone(),
        alternate.clone(),
    ];
    let mut edges = valid.clone();
    edges.extend([invalid, duplicate, edge(&a, &n1, &n1, EdgeKind::Calls)]);
    let mut bundle = IndexBundle {
        files: vec![fa.clone(), fb.clone()],
        nodes: vec![root.clone(), n1.clone(), n2.clone(), gone.clone()],
        edges,
        chunks: vec![c1.clone(), c2.clone(), c3.clone(), cross.clone()],
    };
    let independent_bundle = IndexBundle {
        files: vec![other.clone()],
        nodes: vec![independent.clone()],
        edges: vec![],
        chunks: vec![cb.clone()],
    };
    s.upsert_repo(&a).await?;
    s.upsert_repo(&b).await?;
    s.replace_repo(a.id, &bundle).await?;
    s.replace_repo(b.id, &independent_bundle).await?;
    s.set_repo_stamp(a.id, Some("seed"), &[], "v1").await?;
    ensure!(s.find_repo(&a.root_path).await?.unwrap().worktree_paths == Some(vec![]));
    let first = s.load_graph(a.id).await?;
    ensure!(
        first.edges.len() == valid.len() && valid.iter().all(|e| first.edges.contains(e)),
        "edge roundtrip"
    );
    let m = model("a", vector.len());
    let revision = model("b", vector.len());
    let other_dim = model("a", vector.len() + 1);
    let rows: Vec<_> = bundle
        .chunks
        .iter()
        .map(|c| (c.id, input_hash(c), vector.to_vec()))
        .collect();
    s.save_embeddings(&m, &rows).await?;
    s.save_embeddings(&revision, &rows[..1]).await?;
    s.save_embeddings(&m, &[(cb.id, input_hash(&cb), vector.to_vec())])
        .await?;
    ensure!(keys(s, &a, &m).await?.is_empty());
    ensure!(keys(s, &a, &other_dim).await?.len() == 4);
    ensure!(keys(s, &a, &revision).await?.len() == 3);
    let b_state = state(s, &b).await?;
    results.push(state(s, &a).await?);
    // Full replace same body at a new location. Cache survives source identity change.
    bundle.chunks[0] = move_chunk(&c1, &a, &fa, &n1, 21);
    bundle.edges = valid.clone();
    let moved = bundle.chunks[0].clone();
    ensure!(moved.id != c1.id && input_hash(&moved) == input_hash(&c1));
    s.replace_repo(a.id, &bundle).await?;
    ensure!(keys(s, &a, &m).await?.is_empty());
    ensure!(!keys(s, &a, &revision).await?.contains(&moved.id));
    results.push(state(s, &a).await?);
    // Upsert same path with an incoming alternate file ID. Preserve old file identity.
    let fake_file = SourceFile {
        id: Uuid::new_v4(),
        content_hash: "updated".into(),
        ..fb.clone()
    };
    let moved_node = Node {
        file_id: Some(fake_file.id),
        line_start: Some(18),
        ..n2.clone()
    };
    let moved_c2 = move_chunk(&c2, &a, &fake_file, &moved_node, 18);
    let reinsert = IndexBundle {
        files: vec![fake_file],
        nodes: vec![moved_node],
        edges: vec![],
        chunks: vec![moved_c2.clone()],
    };
    s.merge_files(a.id, &[], &reinsert).await?;
    let current = s.load_graph(a.id).await?;
    ensure!(current
        .files
        .iter()
        .any(|f| f.id == fb.id && f.content_hash == "updated"));
    ensure!(current
        .nodes
        .iter()
        .any(|n| n.id == n2.id && n.file_id == Some(fb.id) && n.line_start == Some(18)));
    ensure!(!current.nodes.iter().any(|n| n.id == gone.id));
    ensure!(
        current.edges.contains(&incoming)
            && current.edges.contains(&outgoing)
            && !current.edges.contains(&doomed)
    );
    ensure!(keys(s, &a, &m).await?.is_empty());
    let all = s
        .chunks_missing_embeddings(a.id, &model("never-written", 3))
        .await?;
    ensure!(all
        .iter()
        .any(|c| c.id == moved_c2.id && c.file_id == Some(fb.id)));
    ensure!(all.iter().any(|c| c.id == cross.id && c.node_id.is_none()));
    results.push(state(s, &a).await?);
    // Purge and reinsert target. Keep incoming edges from files that stay, remove old outgoing.
    let new = node(&a, Some(&fb), "new");
    let changed = chunk(&a, Some(&fb), Some(&new), "fn new() {}", 8);
    let moved_again = move_chunk(&c2, &a, &fb, &n2, 30);
    let delta = IndexBundle {
        files: vec![fb.clone()],
        nodes: vec![n2.clone(), new],
        edges: vec![],
        chunks: vec![moved_again.clone(), changed.clone()],
    };
    s.merge_files(a.id, std::slice::from_ref(&fb.path), &delta)
        .await?;
    let graph = s.load_graph(a.id).await?;
    ensure!(
        graph.edges.contains(&incoming)
            && graph.edges.contains(&root_incoming)
            && !graph.edges.contains(&outgoing)
    );
    ensure!(keys(s, &a, &m).await? == vec![changed.id]);
    results.push(state(s, &a).await?);
    // Atomic failure: duplicate chunk ID in full replacement must leave state intact.
    let before = state(s, &a).await?;
    let bad = IndexBundle {
        chunks: vec![c1.clone(), c1.clone()],
        ..bundle.clone()
    };
    ensure!(s.replace_repo(a.id, &bad).await.is_err() && state(s, &a).await? == before);
    ensure!(keys(s, &a, &m).await? == vec![changed.id]);
    let [left, right] = chunking::split_rejected(&moved_again).unwrap();
    let invalid_replacements = [(left.clone(), vector.to_vec()), (right.clone(), Vec::new())];
    ensure!(
        s.replace_rejected_chunk(&moved_again, &m, &invalid_replacements)
            .await
            .is_err()
            && state(s, &a).await? == before
    );
    ensure!(keys(s, &a, &m).await? == vec![changed.id]);
    let replacements = [(left, vector.to_vec()), (right, vector.to_vec())];
    s.replace_rejected_chunk(&moved_again, &m, &replacements)
        .await?;
    ensure!(keys(s, &a, &m).await? == vec![changed.id]);
    ensure!(s
        .replace_rejected_chunk(&moved_again, &m, &replacements)
        .await
        .is_err());
    results.push(state(s, &a).await?);
    s.merge_files(
        a.id,
        std::slice::from_ref(&fb.path),
        &IndexBundle::default(),
    )
    .await?;
    ensure!(s.count_chunks(a.id).await? == 2 && s.load_graph(a.id).await?.files == vec![fa]);
    ensure!(state(s, &b).await? == b_state && keys(s, &b, &m).await?.is_empty());
    results.push(state(s, &a).await?);
    Ok(results)
}
