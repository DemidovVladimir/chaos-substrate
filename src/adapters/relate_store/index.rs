//! Relate implementation of the source graph and embedding cache port.
mod vectors;

use super::{
    chunk_row, decode, edge_row, file_row, list, model_key, node_row, params, str_value, to_row,
    uuid_value, value_map, RelateStore, VectorKind,
};
use crate::domain::hash;
use crate::domain::model::{Chunk, Edge, IndexBundle, ModelRef, Node, Repo, SourceFile};
use crate::ports::index_store::{Graph, IndexStore};
use anyhow::{ensure, Context, Result};
use async_trait::async_trait;
use relate::{Connection, Value};
use serde::de::DeserializeOwned;
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;
use vectors::Cache;

const BATCH: usize = 512;

fn expect_count(rows: &[Vec<Value>], expected: usize, error: &str) -> Result<()> {
    ensure!(rows == [vec![Value::Int(expected as i64)]], "{error}");
    Ok(())
}

fn decoded<T: DeserializeOwned>(
    conn: &mut Connection,
    statement: &str,
    args: BTreeMap<String, Value>,
) -> Result<Vec<T>> {
    conn.query_with_params(statement, args)?
        .rows
        .iter()
        .map(|r| decode(r.first().context("missing row")?))
        .collect()
}

fn uuid_list(ids: &[Uuid]) -> Value {
    list(ids.iter().copied().map(uuid_value))
}
fn string_list(strings: &[String]) -> Value {
    list(strings.iter().map(str_value))
}

fn upsert_row(row: Value) -> Result<Value> {
    let Value::Map(fields) = row else {
        anyhow::bail!("expected entity row")
    };
    let mut props: BTreeMap<String, Value> = fields
        .iter()
        .map(|(key, value)| (key.to_string(), value.clone()))
        .collect();
    let id = props.remove("id").context("entity id missing")?;
    Ok(value_map(params([("id", id), ("props", value_map(props))])))
}

fn insert_rows(
    conn: &mut Connection,
    statement: &str,
    rows: &[Value],
    context: &str,
) -> Result<()> {
    for batch in rows.chunks(BATCH) {
        let out = conn
            .query_with_params(statement, params([("rows", list(batch.iter().cloned()))]))?
            .rows;
        expect_count(&out, batch.len(), context)?;
    }
    Ok(())
}

fn upsert_files(conn: &mut Connection, files: &[SourceFile]) -> Result<()> {
    let rows = files
        .iter()
        .map(|f| upsert_row(file_row(f)?))
        .collect::<Result<Vec<_>>>()?;
    insert_rows(
        conn,
        "UNWIND $rows AS r
        MATCH (:CodeRepo {id:r.props.repo_id})
        MERGE (f:CodeFile {repo_path:r.props.repo_path})
        ON CREATE SET f.id=r.id
        SET f += r.props RETURN count(f)",
        &rows,
        "file references missing repository",
    )
}

fn upsert_nodes(conn: &mut Connection, nodes: &[Node]) -> Result<()> {
    let rows = nodes
        .iter()
        .map(|n| upsert_row(node_row(n)?))
        .collect::<Result<Vec<_>>>()?;
    insert_rows(
        conn,
        "UNWIND $rows AS r
        MATCH (:CodeRepo {id:r.props.repo_id})
        OPTIONAL MATCH (f:CodeFile {id:r.props.file_id,repo_id:r.props.repo_id})
        WITH r,f WHERE r.props.file_id IS NULL OR f IS NOT NULL
        MERGE (n:CodeNode {repo_stable:r.props.repo_stable})
        ON CREATE SET n.id=r.id
        SET n += r.props RETURN count(n)",
        &rows,
        "node references missing repository or file",
    )
}

fn insert_chunks(conn: &mut Connection, chunks: &[Chunk]) -> Result<()> {
    let rows = chunks.iter().map(chunk_row).collect::<Result<Vec<_>>>()?;
    insert_rows(conn, "UNWIND $rows AS r
        MATCH (:CodeRepo {id:r.repo_id})
        OPTIONAL MATCH (f:CodeFile {id:r.file_id,repo_id:r.repo_id})
        OPTIONAL MATCH (n:CodeNode {id:r.node_id,repo_id:r.repo_id})
        WITH r,f,n WHERE (r.file_id IS NULL OR f IS NOT NULL) AND (r.node_id IS NULL OR n IS NOT NULL)
        CREATE (c:CodeChunk) SET c += r RETURN count(c)", &rows, "chunk references missing repository, file or node")
}

/// Relevant nodes and existing relationship identities are read once in the
/// same transaction. Bound native node values allow direct graph edge creation,
/// avoiding a correlated relationship lookup for every edge's duplicate check.
fn insert_edges<'a>(
    conn: &mut Connection,
    repo: Uuid,
    edges: impl IntoIterator<Item = &'a Edge>,
) -> Result<()> {
    let edges: Vec<_> = edges
        .into_iter()
        .filter(|edge| edge.source_node_id != edge.target_node_id)
        .collect();
    if edges.is_empty() {
        return Ok(());
    }
    let ids: Vec<_> = edges
        .iter()
        .flat_map(|edge| [edge.source_node_id, edge.target_node_id])
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut nodes = BTreeMap::new();
    for batch in ids.chunks(BATCH) {
        let rows = conn
            .query_with_params(
                "MATCH (:CodeRepo {id:$repo}), (n:CodeNode {repo_id:$repo})
            WHERE n.id IN $ids RETURN n.id,n",
                params([("repo", uuid_value(repo)), ("ids", uuid_list(batch))]),
            )?
            .rows;
        for row in rows {
            let [id, node] = row.as_slice() else {
                anyhow::bail!("invalid edge endpoint row")
            };
            nodes.insert(
                Uuid::parse_str(id.as_string().context("invalid edge endpoint id")?)?,
                node.clone(),
            );
        }
    }
    let existing = conn
        .query_with_params(
            "MATCH ()-[e:CODE_EDGE {repo_id:$repo}]->() RETURN e.id,e.edge_key",
            params([("repo", uuid_value(repo))]),
        )?
        .rows;
    let mut used_ids = BTreeSet::new();
    let mut used_keys = BTreeSet::new();
    for row in existing {
        let [id, key] = row.as_slice() else {
            anyhow::bail!("invalid persisted edge identity")
        };
        used_ids.insert(Uuid::parse_str(id.as_string().context("invalid edge id")?)?);
        used_keys.insert(Uuid::parse_str(
            key.as_string().context("invalid edge key")?,
        )?);
    }
    let mut rows = Vec::with_capacity(BATCH);
    for edge in edges {
        let (Some(source), Some(target)) = (
            nodes.get(&edge.source_node_id),
            nodes.get(&edge.target_node_id),
        ) else {
            continue;
        };
        let key = hash::edge_id(edge.source_node_id, edge.target_node_id, edge.kind.as_str());
        if used_ids.contains(&edge.id) || used_keys.contains(&key) {
            continue;
        }
        used_ids.insert(edge.id);
        used_keys.insert(key);
        rows.push(value_map(params([
            ("source", source.clone()),
            ("target", target.clone()),
            ("props", edge_row(edge)?),
        ])));
        if rows.len() == BATCH {
            create_edges(conn, &rows)?;
            rows.clear();
        }
    }
    create_edges(conn, &rows)
}

fn create_edges(conn: &mut Connection, rows: &[Value]) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let result = conn
        .query_with_params(
            "UNWIND $rows AS r WITH r.source AS a,r.target AS b,r.props AS props
        CREATE (a)-[e:CODE_EDGE]->(b) SET e += props RETURN count(e)",
            params([("rows", list(rows.iter().cloned()))]),
        )?
        .rows;
    expect_count(&result, rows.len(), "edge creation failed")
}

fn selected_files(
    conn: &mut Connection,
    repo: Uuid,
    paths: &[String],
) -> Result<BTreeMap<String, Uuid>> {
    conn.query_with_params(
        "MATCH (f:CodeFile {repo_id:$repo}) WHERE f.path IN $paths RETURN f.path,f.id",
        params([("repo", uuid_value(repo)), ("paths", string_list(paths))]),
    )?
    .rows
    .iter()
    .map(|r| {
        let [path, id] = r.as_slice() else {
            anyhow::bail!("invalid indexed file row")
        };
        Ok((
            path.as_string().context("invalid file path")?.into(),
            Uuid::parse_str(id.as_string().context("invalid file id")?)?,
        ))
    })
    .collect()
}

fn delete_nodes(conn: &mut Connection, query: &str, args: BTreeMap<String, Value>) -> Result<()> {
    let rows = conn.query_with_params(query, args)?.rows;
    let ids: Vec<_> = rows
        .into_iter()
        .map(|row| row.into_iter().next().context("missing source node id"))
        .collect::<Result<_>>()?;
    for batch in ids.chunks(BATCH) {
        let args = params([("ids", list(batch.iter().cloned()))]);
        // PG sets a surviving chunk's optional node reference to NULL.
        conn.query_with_params(
            "MATCH (c:CodeChunk) WHERE c.node_id IN $ids SET c.node_id=null",
            args.clone(),
        )?;
        conn.query_with_params(
            "MATCH (n:CodeNode) WHERE n.id IN $ids DETACH DELETE n",
            args,
        )?;
    }
    Ok(())
}

fn delete_file_chunks(conn: &mut Connection, repo: Uuid, files: &[Uuid]) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    let args = params([("repo", uuid_value(repo)), ("files", uuid_list(files))]);
    conn.query_with_params("MATCH (c:CodeChunk {repo_id:$repo})-[:HAS_EMBEDDING]->(e:CodeEmbedding) WHERE c.file_id IN $files DETACH DELETE e",args.clone())?;
    conn.query_with_params(
        "MATCH (c:CodeChunk {repo_id:$repo}) WHERE c.file_id IN $files DETACH DELETE c",
        args,
    )?;
    Ok(())
}

fn validate_bundle(repo: Uuid, bundle: &IndexBundle) -> Result<()> {
    ensure!(
        bundle.files.iter().all(|f| f.repo_id == repo)
            && bundle.nodes.iter().all(|n| n.repo_id == repo)
            && bundle.chunks.iter().all(|c| c.repo_id == repo)
            && bundle.edges.iter().all(|e| e.repo_id == repo),
        "bundle contains foreign repository rows"
    );
    Ok(())
}

#[async_trait]
impl IndexStore for RelateStore {
    async fn upsert_repo(&self, repo: &Repo) -> Result<()> {
        self.write(|conn| {
            let row = upsert_row(to_row(repo)?)?;
            conn.query_with_params(
                "WITH $row AS row
                MERGE (r:CodeRepo {root_path:row.props.root_path})
                ON CREATE SET r.id=row.id SET r += row.props",
                params([("row", row)]),
            )?;
            Ok(())
        })
    }
    async fn find_repo(&self, root: &str) -> Result<Option<Repo>> {
        self.read(|c| {
            Ok(decoded(
                c,
                "MATCH (r:CodeRepo {root_path:$root}) RETURN properties(r)",
                params([("root", str_value(root))]),
            )?
            .into_iter()
            .next())
        })
    }
    async fn list_repos(&self) -> Result<Vec<Repo>> {
        self.read(|c| {
            decoded(
                c,
                "MATCH (r:CodeRepo) RETURN properties(r) ORDER BY r.root_path",
                BTreeMap::new(),
            )
        })
    }
    async fn set_repo_stamp(
        &self,
        repo: Uuid,
        commit: Option<&str>,
        worktree_paths: &[String],
        rules: &str,
    ) -> Result<()> {
        self.write(|c| {
            c.query_with_params("MATCH (r:CodeRepo {id:$id}) SET r.commit_sha=$commit,r.worktree_paths=$paths,r.listing_rules=$rules",
                params([("id",uuid_value(repo)),("commit",commit.map_or(Value::Null,str_value)),("paths",string_list(worktree_paths)),("rules",str_value(rules))]))?;
            Ok(())
        })
    }
    async fn replace_repo(&self, repo: Uuid, bundle: &IndexBundle) -> Result<()> {
        validate_bundle(repo, bundle)?;
        self.write(|conn| {
            let cache = Cache::harvest(conn, repo, None)?;
            let args = params([("repo", uuid_value(repo))]);
            conn.query_with_params(
                "MATCH (e:CodeEmbedding {repo_id:$repo}) DETACH DELETE e",
                args.clone(),
            )?;
            conn.query_with_params(
                "MATCH (c:CodeChunk {repo_id:$repo}) DETACH DELETE c",
                args.clone(),
            )?;
            conn.query_with_params(
                "MATCH ()-[e:CODE_EDGE {repo_id:$repo}]->() DELETE e",
                args.clone(),
            )?;
            delete_nodes(
                conn,
                "MATCH (n:CodeNode {repo_id:$repo}) RETURN n.id",
                args.clone(),
            )?;
            conn.query_with_params("MATCH (f:CodeFile {repo_id:$repo}) DETACH DELETE f", args)?;
            upsert_files(conn, &bundle.files)?;
            upsert_nodes(conn, &bundle.nodes)?;
            insert_edges(conn, repo, bundle.edges.iter())?;
            insert_chunks(conn, &bundle.chunks)?;
            cache.restore(conn, &bundle.chunks)
        })
    }
    async fn merge_files(
        &self,
        repo: Uuid,
        purge_paths: &[String],
        bundle: &IndexBundle,
    ) -> Result<()> {
        validate_bundle(repo, bundle)?;
        self.write(|conn| {
            let mut touched: Vec<_> = purge_paths
                .iter()
                .cloned()
                .chain(bundle.files.iter().map(|f| f.path.clone()))
                .collect();
            touched.sort();
            touched.dedup();
            let existing = selected_files(conn, repo, &touched)?;
            let touched_ids: Vec<_> = existing.values().copied().collect();
            let cache = Cache::harvest(conn, repo, Some(&touched_ids))?;
            let purged: Vec<_> = purge_paths
                .iter()
                .filter_map(|path| existing.get(path).copied())
                .collect();
            let incoming: Vec<Edge> = if purged.is_empty() {
                Vec::new()
            } else {
                let args = params([("repo", uuid_value(repo)), ("files", uuid_list(&purged))]);
                let incoming = decoded(
                    conn,
                    "MATCH (s:CodeNode)-[e:CODE_EDGE {repo_id:$repo}]->(t:CodeNode)
                    WHERE t.file_id IN $files AND (s.file_id IS NULL OR NOT (s.file_id IN $files))
                    RETURN properties(e)",
                    args.clone(),
                )?;
                delete_file_chunks(conn, repo, &purged)?;
                delete_nodes(
                    conn,
                    "MATCH (n:CodeNode {repo_id:$repo}) WHERE n.file_id IN $files RETURN n.id",
                    args.clone(),
                )?;
                conn.query_with_params(
                    "MATCH (f:CodeFile {repo_id:$repo}) WHERE f.id IN $files DETACH DELETE f",
                    args,
                )?;
                incoming
            };
            merge_reinserted(conn, repo, bundle, &incoming, &cache)
        })
    }
    async fn load_graph(&self, repo: Uuid) -> Result<Graph> {
        self.read(|c| {
            let args=params([("repo",uuid_value(repo))]);
            Ok(Graph {
                files:decoded(c,"MATCH (f:CodeFile {repo_id:$repo}) RETURN properties(f) ORDER BY f.path",args.clone())?,
                nodes:decoded(c,"MATCH (n:CodeNode {repo_id:$repo}) RETURN properties(n) ORDER BY n.stable_id",args.clone())?,
                edges:decoded(c,"MATCH ()-[e:CODE_EDGE {repo_id:$repo}]->() RETURN properties(e) ORDER BY e.source_node_id,e.target_node_id,e.kind",args)?,
            })
        })
    }
    async fn file_hashes(&self, repo: Uuid) -> Result<Vec<(String, String)>> {
        self.read(|c| {
            c.query_with_params(
                "MATCH (f:CodeFile {repo_id:$repo}) RETURN f.path,f.content_hash ORDER BY f.path",
                params([("repo", uuid_value(repo))]),
            )?
            .rows
            .iter()
            .map(|r| {
                Ok((
                    r[0].as_string().context("invalid file path")?.into(),
                    r[1].as_string().context("invalid content hash")?.into(),
                ))
            })
            .collect()
        })
    }
    async fn chunks_missing_embeddings(&self, repo: Uuid, model: &ModelRef) -> Result<Vec<Chunk>> {
        self.read(|c|decoded(c,"MATCH (c:CodeChunk {repo_id:$repo}) OPTIONAL MATCH (c)-[:HAS_EMBEDDING]->(e:CodeEmbedding {model_key:$model}) WHERE e.content_hash=c.embedding_input_hash WITH c,e WHERE e IS NULL RETURN properties(c) ORDER BY c.id",params([("repo",uuid_value(repo)),("model",str_value(model_key(model)))])))
    }
    async fn save_embeddings(
        &self,
        model: &ModelRef,
        rows: &[(Uuid, String, Vec<f32>)],
    ) -> Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let rows = vectors::fresh_rows(model, rows)?;
        self.ensure_vector_index(VectorKind::Chunk, model.dimensions)?;
        self.write(|c| vectors::write_embeddings(c, model.dimensions, &rows, false))
    }
    async fn replace_rejected_chunk(
        &self,
        original: &Chunk,
        model: &ModelRef,
        replacements: &[(Chunk, Vec<f32>)],
    ) -> Result<()> {
        ensure!(
            !replacements.is_empty()
                && replacements
                    .iter()
                    .all(|(c, _)| c.repo_id == original.repo_id),
            "invalid context replacements"
        );
        let chunks: Vec<_> = replacements.iter().map(|(c, _)| c.clone()).collect();
        let rows: Vec<_> = replacements
            .iter()
            .map(|(c, v)| (c.id, hash::sha256_hex(&c.text()), v.clone()))
            .collect();
        let rows = vectors::fresh_rows(model, &rows)?;
        self.ensure_vector_index(VectorKind::Chunk, model.dimensions)?;
        self.write(|conn| {
            let args = params([
                ("id", uuid_value(original.id)),
                ("repo", uuid_value(original.repo_id)),
                ("hash", str_value(&original.content_hash)),
            ]);
            let out = conn
                .query_with_params(
                    "MATCH (c:CodeChunk {id:$id,repo_id:$repo,content_hash:$hash}) RETURN count(c)",
                    args.clone(),
                )?
                .rows;
            expect_count(&out, 1, "context-rejected chunk changed during embedding")?;
            conn.query_with_params(
                "MATCH (c:CodeChunk {id:$id})-[:HAS_EMBEDDING]->(e:CodeEmbedding) DETACH DELETE e",
                args.clone(),
            )?;
            conn.query_with_params("MATCH (c:CodeChunk {id:$id}) DETACH DELETE c", args)?;
            insert_chunks(conn, &chunks)?;
            vectors::write_embeddings(conn, model.dimensions, &rows, false)
        })
    }
    async fn count_chunks(&self, repo: Uuid) -> Result<i64> {
        self.read(|c| {
            let rows = c
                .query_with_params(
                    "MATCH (c:CodeChunk {repo_id:$repo}) RETURN count(c)",
                    params([("repo", uuid_value(repo))]),
                )?
                .rows;
            rows.first()
                .and_then(|r| r.first())
                .and_then(Value::as_int)
                .context("invalid chunk count")
        })
    }
}

fn merge_reinserted(
    conn: &mut Connection,
    repo: Uuid,
    bundle: &IndexBundle,
    incoming: &[Edge],
    cache: &Cache,
) -> Result<()> {
    upsert_files(conn, &bundle.files)?;
    let paths: Vec<_> = bundle.files.iter().map(|f| f.path.clone()).collect();
    let persisted = selected_files(conn, repo, &paths)?;
    let remap: BTreeMap<_, _> = bundle
        .files
        .iter()
        .map(|f| {
            Ok((
                f.id,
                *persisted.get(&f.path).context("missing reinserted file")?,
            ))
        })
        .collect::<Result<_>>()?;
    let ids: Vec<_> = remap
        .values()
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let stable: Vec<_> = bundle.nodes.iter().map(|n| n.stable_id.clone()).collect();
    delete_nodes(conn,"MATCH (n:CodeNode {repo_id:$repo}) WHERE n.file_id IN $files AND NOT (n.stable_id IN $stable) RETURN n.id",params([("repo",uuid_value(repo)),("files",uuid_list(&ids)),("stable",string_list(&stable))]))?;
    delete_file_chunks(conn, repo, &ids)?;
    let map = |id: Option<Uuid>| id.map(|i| remap.get(&i).copied().unwrap_or(i));
    let nodes: Vec<_> = bundle
        .nodes
        .iter()
        .map(|n| Node {
            file_id: map(n.file_id),
            ..n.clone()
        })
        .collect();
    upsert_nodes(conn, &nodes)?;
    // Preserve PG conflict precedence: newly derived edges are considered
    // before incoming edges harvested from unchanged files.
    insert_edges(conn, repo, bundle.edges.iter().chain(incoming))?;
    let chunks: Vec<_> = bundle
        .chunks
        .iter()
        .map(|c| Chunk {
            file_id: map(c.file_id),
            ..c.clone()
        })
        .collect();
    insert_chunks(conn, &chunks)?;
    cache.restore(conn, &chunks)
}

#[cfg(test)]
mod conformance;

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn cache_reuses_native_vector_coordinates_and_cascades_membership() {
        use super::conformance::{chunk, file, model, move_chunk, node, repo};
        use crate::adapters::relate_store::{str_value, vector_f32};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("code.rl");
        let store = RelateStore::open(&path, true).unwrap();
        let repo = repo("cache");
        let file = file(&repo, "src/café.rs");
        let n = node(&repo, Some(&file), "target");
        let vanished = node(&repo, Some(&file), "vanished");
        let first = chunk(&repo, Some(&file), Some(&n), "fn target() { /* 😃 */ }", 2);
        let second = move_chunk(&first, &repo, &file, &n, 20);
        let model_a = model("revision-a", 3);
        let model_b = model("revision-b", 3);
        let a = [0.125, -0.5, 0.75];
        let b = [-0.25, 0.625, 0.375];
        let mut bundle = IndexBundle {
            files: vec![file.clone()],
            nodes: vec![n.clone(), vanished.clone()],
            chunks: vec![first.clone(), second.clone()],
            edges: vec![],
        };
        store.upsert_repo(&repo).await.unwrap();
        store.replace_repo(repo.id, &bundle).await.unwrap();
        store
            .save_embeddings(
                &model_a,
                &[(first.id, hash::sha256_hex(&first.text()), a.to_vec())],
            )
            .await
            .unwrap();
        store
            .save_embeddings(
                &model_b,
                &[(second.id, hash::sha256_hex(&second.text()), b.to_vec())],
            )
            .await
            .unwrap();
        store.write(|c| { c.query_with_params("MATCH (a:CodeNode {id:$a}),(b:CodeNode {id:$b}) CREATE (community:CodeCommunity {id:'cache-member-graph'})-[:MEMBER]->(a),(community)-[:MEMBER]->(b)",params([("a",uuid_value(n.id)),("b",uuid_value(vanished.id))]))?;Ok(()) }).unwrap();
        // A stable node in an ordinary replacement keeps membership, a vanished
        // node loses it. Both source occurrences can reuse the same vector.
        bundle.nodes.truncate(1);
        bundle.chunks = vec![
            move_chunk(&first, &repo, &file, &n, 102),
            move_chunk(&second, &repo, &file, &n, 220),
        ];
        store.merge_files(repo.id, &[], &bundle).await.unwrap();
        let expected = bundle.chunks.iter().map(|c| c.id).collect::<BTreeSet<_>>();
        store.read(|c| {
            let members=c.query("MATCH (:CodeCommunity {id:'cache-member-graph'})-[:MEMBER]->(n:CodeNode) RETURN n.id")?.rows;
            assert_eq!(members,vec![vec![uuid_value(n.id)]]);
            for (model,vector) in [(&model_a,a),(&model_b,b)] {
                let rows=c.query_with_params("MATCH (c:CodeChunk)-[:HAS_EMBEDDING]->(e:CodeEmbedding {model_key:$model}) RETURN c.id,c.embedding_input_hash,e.content_hash,e.embedding",params([("model",str_value(model_key(model)))]))?.rows;
                assert_eq!(rows.len(),2);
                let mut ids=BTreeSet::new();
                for row in rows {
                    ids.insert(Uuid::parse_str(row[0].as_string().unwrap())?);
                    assert_eq!(row[1],row[2]);
                    assert_eq!(vector_f32(&row[3])?.iter().map(|v|v.to_bits()).collect::<Vec<_>>(),vector.iter().map(|v|v.to_bits()).collect::<Vec<_>>());
                }
                assert_eq!(ids,expected);
            }
            Ok(())
        }).unwrap();
        let first = &bundle.chunks[0];
        assert!(store
            .save_embeddings(
                &model_a,
                &[(first.id, "stale source input".into(), vec![1., 0., 0.])]
            )
            .await
            .is_err());
        assert!(store
            .chunks_missing_embeddings(repo.id, &model_a)
            .await
            .unwrap()
            .is_empty());
        store.replace_repo(repo.id, &bundle).await.unwrap();
        assert!(store.read(|c|Ok(c.query("MATCH (:CodeCommunity {id:'cache-member-graph'})-[:MEMBER]->() RETURN count(*)")?.rows)).unwrap()==vec![vec![Value::Int(0)]]);
        drop(store);
        let reader = RelateStore::open(&path, false).unwrap();
        assert!(reader
            .chunks_missing_embeddings(repo.id, &model_b)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn mutation_cannot_attach_rows_to_a_foreign_repository() {
        use super::conformance::{file, node, repo};
        let dir = tempfile::tempdir().unwrap();
        let store = RelateStore::open(&dir.path().join("code.rl"), true).unwrap();
        let a = repo("isolated-a");
        let b = repo("isolated-b");
        let foreign = file(&b, "src/file.rs");
        store.upsert_repo(&a).await.unwrap();
        store.upsert_repo(&b).await.unwrap();
        store
            .replace_repo(
                b.id,
                &IndexBundle {
                    files: vec![foreign.clone()],
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let invalid = node(&a, Some(&foreign), "foreign");
        assert!(store
            .replace_repo(
                a.id,
                &IndexBundle {
                    nodes: vec![invalid],
                    ..Default::default()
                }
            )
            .await
            .is_err());
        assert!(store.load_graph(a.id).await.unwrap().nodes.is_empty());
        assert_eq!(store.load_graph(b.id).await.unwrap().files, vec![foreign]);
    }

    /// Manual single-process latency probe. The limit is chosen from the
    /// measured baseline on the host; normal correctness tests remain untimed.
    #[tokio::test]
    #[ignore = "run with CHAOS_RELATE_EDGE_WRITE_LIMIT_MS on the benchmark host"]
    async fn bulk_edge_write_latency() {
        use super::conformance::{file, node, repo};
        use crate::domain::model::EdgeKind;
        let dir = tempfile::tempdir().unwrap();
        let store = RelateStore::open(&dir.path().join("code.rl"), true).unwrap();
        let repo = repo("bulk-edge-latency");
        let file = file(&repo, "src/fixture.rs");
        let root = node(&repo, None, "root");
        let mut bundle = IndexBundle {
            files: vec![file.clone()],
            nodes: vec![root.clone()],
            ..Default::default()
        };
        let symbols: Vec<_> = (0..2000)
            .map(|i| node(&repo, Some(&file), &format!("symbol-{i:04}")))
            .collect();
        for (i, symbol) in symbols.iter().enumerate() {
            for (from, to, kind) in [
                (root.id, symbol.id, EdgeKind::Contains),
                (
                    symbol.id,
                    symbols[(i + 1) % symbols.len()].id,
                    EdgeKind::Calls,
                ),
            ] {
                bundle.edges.push(Edge {
                    id: hash::edge_id(from, to, kind.as_str()),
                    repo_id: repo.id,
                    source_node_id: from,
                    target_node_id: to,
                    kind,
                    confidence: 1.,
                });
            }
        }
        bundle.nodes.extend(symbols);
        store.upsert_repo(&repo).await.unwrap();
        let start = std::time::Instant::now();
        store.replace_repo(repo.id, &bundle).await.unwrap();
        let elapsed = start.elapsed().as_secs_f64() * 1000.;
        assert_eq!(store.load_graph(repo.id).await.unwrap().edges.len(), 4000);
        let limit: f64 = std::env::var("CHAOS_RELATE_EDGE_WRITE_LIMIT_MS")
            .unwrap()
            .parse()
            .unwrap();
        eprintln!("bulk 4,000-edge write: {elapsed:.2} ms, limit {limit:.2} ms");
        assert!(
            elapsed < limit,
            "bulk edge write exceeded measured latency budget"
        );
    }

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
