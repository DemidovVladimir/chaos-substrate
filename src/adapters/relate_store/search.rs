//! Retrieval channels and graph expansion over the Relate code graph.
use super::{
    decode, identifier_terms, list, model_key, params, str_value, uuid_value, vector_value,
    RelateStore, VectorKind,
};
use crate::domain::model::{Chunk, Community, Edge, ModelRef, Node, NodeKind};
use crate::ports::search_store::{Hit, SearchStore, DECLARATION_KINDS};
use anyhow::{bail, ensure, Context, Result};
use async_trait::async_trait;
use relate::{Connection, Value};
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use uuid::Uuid;

const LITERAL_SCORE: f32 = 0.75;

fn ids(values: &[Uuid]) -> Value {
    list(values.iter().copied().map(uuid_value))
}

fn strings(values: &[String]) -> Value {
    list(values.iter().map(str_value))
}

fn score(row: &[Value]) -> Result<f32> {
    match row.last() {
        Some(Value::Float(value)) => Ok(*value as f32),
        other => bail!("Relate search returned {other:?} instead of a score"),
    }
}

fn path(value: &Value) -> Result<String> {
    match value {
        Value::Null => Ok(String::new()),
        Value::String(s) => Ok(s.to_string()),
        other => bail!("expected a file path, got {other:?}"),
    }
}

fn uuid(value: &Value) -> Result<Uuid> {
    Ok(Uuid::parse_str(
        value.as_string().context("expected a UUID property")?,
    )?)
}

fn search_limit(limit: i64) -> Result<usize> {
    usize::try_from(limit).context("search limit must be nonnegative")
}

fn query_vector(query: &[f32], model: &ModelRef) -> Result<Value> {
    ensure!(
        (1..=4096).contains(&model.dimensions),
        "Relate vector dimensions must be 1..=4096"
    );
    ensure!(
        query.len() == model.dimensions,
        "query vector does not match model dimensions"
    );
    ensure!(
        query.iter().any(|coordinate| *coordinate != 0.0),
        "query vector is zero"
    );
    vector_value(query)
}

fn scope_params(repo_id: Uuid, file_ids: Option<&[Uuid]>) -> BTreeMap<String, Value> {
    params([
        ("repo", uuid_value(repo_id)),
        ("files", ids(file_ids.unwrap_or_default())),
    ])
}

/// Relate's native index breaks boundary ties by its internal element ID.
/// The SearchStore contract uses the stable UUID. Fetch one extra row and
/// widen only a tied boundary, then retain the UUID-ordered top results.
fn ranked_rows(
    db: &mut Connection,
    statement: &str,
    mut parameters: BTreeMap<String, Value>,
    limit: usize,
) -> Result<Vec<Vec<Value>>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let mut window = i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX);
    loop {
        parameters.insert("window".into(), Value::Int(window));
        let mut rows = db.query_with_params(statement, parameters.clone())?.rows;
        let exhausted = rows.len() < usize::try_from(window).unwrap_or(usize::MAX);
        if rows.len() <= limit
            || exhausted
            || window == i64::MAX
            || score(&rows[limit - 1])? != score(&rows[limit])?
        {
            rows.truncate(limit);
            return Ok(rows);
        }
        window = window.saturating_mul(2);
    }
}

fn chunk_hits(rows: &[Vec<Value>], cosine: bool) -> Result<Vec<Hit>> {
    rows.iter()
        .map(|row| {
            let score = score(row)?;
            Ok(Hit {
                chunk: decode(&row[0])?,
                path: path(&row[1])?,
                // Stored vectors use cosine, but Relate reports a mapped score
                // [0,1]. Restore pgvector's [-1,1] range for community routing
                // and the existing channel normalization in the application.
                score: if cosine { 2.0 * score - 1.0 } else { score },
            })
        })
        .collect()
}

/// Escape the query syntax by construction. A compound code identifier is
/// one conjunction; independent whitespace terms are alternative matches.
fn keyword_query(query: &str) -> Result<String> {
    let mut clauses = Vec::new();
    let mut terms = 0;
    for token in query
        .split_whitespace()
        .filter(|term| !term.eq_ignore_ascii_case("or"))
    {
        let mut words = Vec::new();
        for word in token.split(|character: char| {
            !(character.is_alphanumeric() || matches!(character, '_' | '.' | '/' | '-'))
        }) {
            let split = if word.is_ascii() {
                identifier_terms(word)
            } else {
                String::new()
            };
            if split.is_empty() {
                words.extend(
                    word.split(|character: char| !character.is_alphanumeric())
                        .filter(|part| !part.is_empty())
                        .map(|part| format!("\"{}\"", part.to_lowercase())),
                );
            } else {
                words.extend(split.split_whitespace().map(|part| format!("\"{part}\"")));
            }
        }
        terms += words.len();
        ensure!(
            terms <= 1024,
            "full-text query exceeds Relate's 1024-clause limit"
        );
        match words.as_slice() {
            [] => {}
            [one] => clauses.push(one.clone()),
            _ => clauses.push(format!("({})", words.join(" AND "))),
        }
    }
    Ok(clauses.join(" OR "))
}

impl RelateStore {
    fn read_entities<T: DeserializeOwned>(
        &self,
        statement: &str,
        parameters: BTreeMap<String, Value>,
    ) -> Result<Vec<T>> {
        self.read(|db| {
            let rows = db.query_with_params(statement, parameters)?.rows;
            rows.iter().map(|row| decode(&row[0])).collect()
        })
    }
}

#[async_trait]
impl SearchStore for RelateStore {
    async fn semantic(
        &self,
        repo_id: Uuid,
        model: &ModelRef,
        query: &[f32],
        file_ids: Option<&[Uuid]>,
        limit: i64,
    ) -> Result<Vec<Hit>> {
        let limit = search_limit(limit)?;
        if limit == 0 || file_ids.is_some_and(<[Uuid]>::is_empty) {
            return Ok(Vec::new());
        }
        let kind = VectorKind::Chunk;
        let vector = query_vector(query, model)?;
        let mut parameters = scope_params(repo_id, file_ids);
        parameters.extend(params([
            ("model", str_value(model_key(model))),
            ("query", vector),
        ]));
        let scope = if file_ids.is_some() {
            " AND e.file_id IN $files"
        } else {
            ""
        };
        let related_scope = if file_ids.is_some() {
            " AND c.file_id IN $files"
        } else {
            ""
        };
        let query = format!("MATCH (c:CodeChunk)-[:HAS_EMBEDDING]->(e:{}) \
            SEARCH e IN (VECTOR INDEX {} FOR $query WHERE e.repo_id=$repo AND e.model_key=$model{scope} LIMIT $window) SCORE AS score \
            WHERE c.repo_id=$repo AND c.id=e.chunk_id AND c.embedding_input_hash=e.content_hash{related_scope} \
            OPTIONAL MATCH (f:CodeFile {{id:c.file_id}}) RETURN properties(c), f.path, score ORDER BY score DESC, c.id",kind.label(model.dimensions),kind.index_name(model.dimensions));
        self.read(|db| {
            if !kind.exists(db, model.dimensions)? {
                return Ok(Vec::new());
            }
            chunk_hits(&ranked_rows(db, &query, parameters, limit)?, true)
        })
    }

    async fn keyword(
        &self,
        repo_id: Uuid,
        query: &str,
        file_ids: Option<&[Uuid]>,
        limit: i64,
    ) -> Result<Vec<Hit>> {
        let limit = search_limit(limit)?;
        if limit == 0 || file_ids.is_some_and(<[Uuid]>::is_empty) {
            return Ok(Vec::new());
        }
        let query = keyword_query(query)?;
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let mut parameters = scope_params(repo_id, file_ids);
        parameters.insert("words".into(), str_value(query));
        let scope = if file_ids.is_some() {
            " WHERE c.file_id IN $files"
        } else {
            ""
        };
        let statement = format!("MATCH (c:CodeChunk {{repo_id:$repo}}) SEARCH c IN (FULLTEXT INDEX code_words FOR $words LIMIT $window) SCORE AS score{scope} \
            OPTIONAL MATCH (f:CodeFile {{id:c.file_id}}) RETURN properties(c), f.path, score ORDER BY score DESC,c.id");
        self.read(|db| chunk_hits(&ranked_rows(db, &statement, parameters, limit)?, false))
    }

    async fn literal(
        &self,
        repo_id: Uuid,
        term: &str,
        file_ids: Option<&[Uuid]>,
        limit: i64,
    ) -> Result<Vec<Hit>> {
        if search_limit(limit)? == 0
            || term.trim().is_empty()
            || file_ids.is_some_and(<[Uuid]>::is_empty)
        {
            return Ok(Vec::new());
        }
        let mut parameters = scope_params(repo_id, file_ids);
        parameters.extend(params([
            ("term", str_value(term.to_lowercase())),
            ("limit", Value::Int(limit)),
        ]));
        let scope = if file_ids.is_some() {
            "c.file_id IN $files AND "
        } else {
            ""
        };
        // Retain a small ordered list of IDs per file before loading excerpt
        // bodies. Common substrings cannot fill the whole result with one file.
        let statement=format!("MATCH (c:CodeChunk {{repo_id:$repo}}) OPTIONAL MATCH (f:CodeFile {{id:c.file_id}}) \
            WITH c,f.path AS path WHERE {scope}(toLower(c.header) CONTAINS $term OR toLower(c.body) CONTAINS $term OR toLower(coalesce(path,'')) CONTAINS $term) \
            ORDER BY toLower(path),path DESC,c.line_start,c.id \
            WITH coalesce(path,c.id) AS partition,collect({{id:c.id,path:path,line:c.line_start}})[..2] AS hits \
            UNWIND hits AS hit WITH hit ORDER BY toLower(hit.path),hit.path DESC,hit.line,hit.id LIMIT $limit \
            MATCH (c:CodeChunk {{id:hit.id}}) RETURN properties(c),hit.path ORDER BY toLower(hit.path),hit.path DESC,hit.line,hit.id");
        self.read(|db| {
            let rows = db.query_with_params(&statement, parameters)?.rows;
            rows.iter()
                .map(|row| {
                    Ok(Hit {
                        chunk: decode(&row[0])?,
                        path: path(&row[1])?,
                        score: LITERAL_SCORE,
                    })
                })
                .collect()
        })
    }

    async fn declarations(
        &self,
        repo_id: Uuid,
        name: &str,
        file_ids: Option<&[Uuid]>,
        limit: i64,
    ) -> Result<Vec<Hit>> {
        if search_limit(limit)? == 0 || file_ids.is_some_and(<[Uuid]>::is_empty) {
            return Ok(Vec::new());
        }
        let mut parameters = scope_params(repo_id, file_ids);
        parameters.extend(params([
            ("name", str_value(name)),
            (
                "kinds",
                list(DECLARATION_KINDS.iter().map(|k| str_value(k.as_str()))),
            ),
            ("limit", Value::Int(limit)),
        ]));
        let scope = if file_ids.is_some() {
            " AND n.file_id IN $files"
        } else {
            ""
        };
        let statement = format!("MATCH (n:CodeNode {{repo_id:$repo}}) WHERE n.name=$name AND n.kind IN $kinds{scope} \
                 MATCH (c:CodeChunk {{node_id:n.id}}) WHERE c.repo_id=$repo AND c.file_id=n.file_id \
                     AND c.kind IN ['unit','part'] AND c.line_start IS NOT NULL \
                 WITH n,c ORDER BY c.line_start,c.id \
                 WITH n,collect({{id:c.id,file:c.file_id,line:c.line_start}})[0] AS first \
                 MATCH (f:CodeFile {{id:first.file}}) \
                 WITH first,f.path AS path ORDER BY toLower(path),path DESC,first.line,first.id LIMIT $limit \
                 MATCH (c:CodeChunk {{id:first.id}}) RETURN properties(c),path \
                 ORDER BY toLower(path),path DESC,first.line,first.id");
        self.read(|db| {
            let rows = db.query_with_params(&statement, parameters)?.rows;
            rows.iter()
                .map(|row| {
                    Ok(Hit {
                        chunk: decode(&row[0])?,
                        path: path(&row[1])?,
                        score: 1.0,
                    })
                })
                .collect()
        })
    }

    async fn communities_by_embedding(
        &self,
        repo_id: Uuid,
        model: &ModelRef,
        query: &[f32],
        limit: i64,
    ) -> Result<Vec<(Community, f32)>> {
        let limit = search_limit(limit)?;
        if limit == 0 {
            return Ok(Vec::new());
        }
        let kind = VectorKind::Summary;
        let vector = query_vector(query, model)?;
        let parameters = params([
            ("repo", uuid_value(repo_id)),
            ("model", str_value(model_key(model))),
            ("query", vector),
        ]);
        let statement=format!("MATCH (c:CodeCommunity)-[:HAS_SUMMARY]->(e:{}) SEARCH e IN (VECTOR INDEX {} FOR $query WHERE e.repo_id=$repo AND e.model_key=$model LIMIT $window) SCORE AS score \
            WHERE c.repo_id=$repo AND c.id=e.community_id AND c.summary_hash=e.summary_hash RETURN properties(c),score ORDER BY score DESC,c.id",kind.label(model.dimensions),kind.index_name(model.dimensions));
        self.read(|db| {
            if !kind.exists(db, model.dimensions)? {
                return Ok(Vec::new());
            }
            ranked_rows(db, &statement, parameters, limit)?
                .iter()
                .map(|row| Ok((decode(&row[0])?, 2.0 * score(row)? - 1.0)))
                .collect()
        })
    }

    async fn community_file_ids(&self, community_ids: &[Uuid]) -> Result<Vec<Uuid>> {
        if community_ids.is_empty() {
            return Ok(Vec::new());
        }
        self.read(|db| {
            let rows=db.query_with_params("MATCH (c:CodeCommunity)-[:MEMBER]->(n:CodeNode) WHERE c.id IN $ids AND n.file_id IS NOT NULL RETURN DISTINCT n.file_id AS file ORDER BY file",params([("ids",ids(community_ids))]))?.rows;
            rows.iter().map(|row|uuid(&row[0])).collect()
        })
    }

    async fn edges_for_nodes(&self, repo_id: Uuid, node_ids: &[Uuid]) -> Result<Vec<Edge>> {
        if node_ids.is_empty() {
            return Ok(Vec::new());
        }
        self.read_entities("MATCH (n:CodeNode)-[e:CODE_EDGE]-(:CodeNode) WHERE n.id IN $ids AND e.repo_id=$repo RETURN DISTINCT properties(e) AS edge ORDER BY edge.source_node_id,edge.target_node_id,edge.kind",params([("repo",uuid_value(repo_id)),("ids",ids(node_ids))]))
    }

    async fn nodes_by_ids(&self, node_ids: &[Uuid]) -> Result<Vec<Node>> {
        if node_ids.is_empty() {
            return Ok(Vec::new());
        }
        self.read_entities(
            "MATCH (n:CodeNode) WHERE n.id IN $ids RETURN properties(n) ORDER BY toLower(n.stable_id),n.stable_id DESC,n.id",
            params([("ids", ids(node_ids))]),
        )
    }

    async fn chunks_for_nodes(&self, node_ids: &[Uuid]) -> Result<Vec<Chunk>> {
        if node_ids.is_empty() {
            return Ok(Vec::new());
        }
        self.read_entities("MATCH (c:CodeChunk) WHERE c.node_id IN $ids RETURN properties(c) ORDER BY c.node_id,c.line_start,c.id",params([("ids",ids(node_ids))]))
    }

    async fn surfaces(
        &self,
        repo_id: Uuid,
        kinds: &[NodeKind],
        file_ids: Option<&[Uuid]>,
    ) -> Result<Vec<Node>> {
        if kinds.is_empty() || file_ids.is_some_and(<[Uuid]>::is_empty) {
            return Ok(Vec::new());
        }
        let scope = if file_ids.is_some() {
            " AND n.file_id IN $files"
        } else {
            ""
        };
        let mut parameters = scope_params(repo_id, file_ids);
        parameters.insert(
            "kinds".into(),
            list(kinds.iter().map(|kind| str_value(kind.as_str()))),
        );
        self.read_entities(&format!("MATCH (n:CodeNode {{repo_id:$repo}}) WHERE n.kind IN $kinds{scope} RETURN properties(n) ORDER BY n.kind,toLower(n.name),n.name DESC,toLower(n.stable_id),n.stable_id DESC"),parameters)
    }

    async fn file_paths(&self, file_ids: &[Uuid]) -> Result<Vec<(Uuid, String)>> {
        if file_ids.is_empty() {
            return Ok(Vec::new());
        }
        self.read(|db| {
            let rows = db
                .query_with_params(
                    "MATCH (f:CodeFile) WHERE f.id IN $ids RETURN f.id,f.path ORDER BY toLower(f.path),f.path DESC,f.id",
                    params([("ids", ids(file_ids))]),
                )?
                .rows;
            rows.iter()
                .map(|row| Ok((uuid(&row[0])?, path(&row[1])?)))
                .collect()
        })
    }

    async fn repo_file_paths(&self, repo_id: Uuid) -> Result<Vec<(Uuid, String)>> {
        self.read(|db| {
            db.query_with_params(
                "MATCH (f:CodeFile {repo_id:$repo}) RETURN f.id,f.path ORDER BY f.path,f.id",
                params([("repo", uuid_value(repo_id))]),
            )?
            .rows
            .iter()
            .map(|row| Ok((uuid(&row[0])?, path(&row[1])?)))
            .collect()
        })
    }

    async fn graphql_fields(&self, repo_id: Uuid, coordinates: &[String]) -> Result<Vec<Node>> {
        if coordinates.is_empty() {
            return Ok(Vec::new());
        }
        self.read_entities("MATCH (n:CodeNode {repo_id:$repo,kind:'field',metadata_language:'graphql'}) WHERE n.qualified_name IN $coordinates RETURN properties(n) ORDER BY toLower(n.stable_id),n.stable_id DESC",params([("repo",uuid_value(repo_id)),("coordinates",strings(coordinates))]))
    }

    async fn operations_selecting(
        &self,
        repo_id: Uuid,
        coordinates: &[String],
    ) -> Result<Vec<Node>> {
        if coordinates.is_empty() {
            return Ok(Vec::new());
        }
        self.read_entities("MATCH (n:CodeNode {repo_id:$repo,kind:'operation'}) WHERE ANY(coordinate IN $coordinates WHERE coordinate IN n.root_fields) RETURN properties(n) ORDER BY toLower(n.stable_id),n.stable_id DESC",params([("repo",uuid_value(repo_id)),("coordinates",strings(coordinates))]))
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
                    // Three equal valid vectors inserted in reverse UUID
                    // order force the native LIMIT window to widen.
                    (
                        8,
                        100,
                        101,
                        8,
                        "fn zebra_mango() { /* guard */ }",
                        2,
                        false,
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

    #[tokio::test]
    async fn empty_scopes_absent_models_and_query_syntax_are_safe() {
        let (_dir, store) = fixture();
        let model = model();
        assert!(store
            .semantic(id(100), &model, &VECTORS[0], Some(&[]), 10)
            .await
            .unwrap()
            .is_empty());
        let missing = ModelRef {
            dimensions: 2,
            ..model.clone()
        };
        assert!(store
            .semantic(id(100), &missing, &VECTORS[0][..2], None, 10)
            .await
            .unwrap()
            .is_empty());
        assert!(store
            .semantic(id(100), &model, &VECTORS[0][..2], None, 10)
            .await
            .is_err());
        assert!(store
            .keyword(id(100), "\" +? [] OR /", None, 10)
            .await
            .unwrap()
            .is_empty());
        for query in [
            "zebraMango",
            "zebra_mango",
            "ZebraMango OR",
            "zebra_the_mango",
        ] {
            let hits = store.keyword(id(100), query, None, 10).await.unwrap();
            assert!(
                hits.iter().any(|hit| hit.chunk.id == id(6)),
                "{query}: {hits:?}"
            );
            assert!(hits.iter().all(|hit| hit.chunk.repo_id == id(100)));
        }
        assert!(store
            .literal(id(100), "needle", Some(&[]), 10)
            .await
            .unwrap()
            .is_empty());
        let paths = store.literal(id(100), "SRC/A.RS", None, 10).await.unwrap();
        assert_eq!(
            paths.iter().map(|h| h.chunk.id).collect::<Vec<_>>(),
            [id(1), id(2)]
        );
    }

    fn graph_node(
        number: u128,
        repo: u128,
        file: u128,
        kind: NodeKind,
        stable: &str,
        metadata: serde_json::Value,
    ) -> Node {
        Node {
            id: id(number),
            repo_id: id(repo),
            file_id: Some(id(file)),
            kind,
            stable_id: stable.into(),
            name: stable.into(),
            signature: None,
            doc: None,
            line_start: Some(1),
            line_end: Some(2),
            metadata,
        }
    }
    fn community(number: u128, repo: u128, label: &str) -> Community {
        Community {
            id: id(number),
            repo_id: id(repo),
            label: label.into(),
            member_count: 2,
            summary: Some(label.into()),
            summary_hash: Some(hash::sha256_hex(label)),
            top_members: vec![label.into()],
            files: vec!["src/a.rs".into()],
        }
    }
    struct GraphFixture {
        nodes: Vec<Node>,
        edges: Vec<Edge>,
        communities: Vec<Community>,
        members: Vec<(Uuid, Uuid)>,
    }

    fn graph_fixture(store: &RelateStore) -> GraphFixture {
        use crate::adapters::relate_store::{edge_row, node_row, to_row};
        use crate::domain::model::EdgeKind;
        let nodes = vec![
            graph_node(
                301,
                100,
                101,
                NodeKind::Field,
                "gql:Mutation.createLab",
                json!({"language":"graphql","qualified_name":"Mutation.createLab","data":{"large":u64::MAX}}),
            ),
            graph_node(
                302,
                100,
                102,
                NodeKind::Operation,
                "gql:createLabOperation",
                json!({"root_fields":["Mutation.createLab","Query.other"]}),
            ),
            graph_node(
                303,
                100,
                101,
                NodeKind::Resolver,
                "resolver:createLab",
                json!({"language":"typescript"}),
            ),
            graph_node(304, 100, 101, NodeKind::EnvVar, "env:API_URL", json!({})),
            graph_node(305, 100, 102, NodeKind::HttpRoute, "route:/labs", json!({})),
            graph_node(
                306,
                200,
                201,
                NodeKind::Field,
                "gql:Mutation.createLab",
                json!({"language":"graphql","qualified_name":"Mutation.createLab"}),
            ),
        ];
        let edges = vec![
            Edge {
                id: id(350),
                repo_id: id(100),
                source_node_id: id(302),
                target_node_id: id(301),
                kind: EdgeKind::Queries,
                confidence: 1.0,
            },
            Edge {
                id: id(351),
                repo_id: id(100),
                source_node_id: id(303),
                target_node_id: id(301),
                kind: EdgeKind::Resolves,
                confidence: 1.0,
            },
        ];
        let communities = vec![
            community(401, 100, "stale summary"),
            community(402, 100, "current feature"),
            community(403, 100, "another feature"),
            community(404, 200, "foreign feature"),
        ];
        let members = vec![
            (id(402), id(301)),
            (id(402), id(302)),
            (id(403), id(301)),
            (id(403), id(303)),
            (id(404), id(306)),
        ];
        let model = model();
        store
            .ensure_vector_index(VectorKind::Summary, model.dimensions)
            .unwrap();
        store.write(|c|{
            for node in &nodes {c.query_with_params("CREATE (n:CodeNode) SET n += $row",params([("row",node_row(node)?)]))?;}
            for edge in &edges {c.query_with_params("MATCH (a:CodeNode {id:$source}),(b:CodeNode {id:$target}) CREATE (a)-[e:CODE_EDGE]->(b) SET e += $row",params([("source",uuid_value(edge.source_node_id)),("target",uuid_value(edge.target_node_id)),("row",edge_row(edge)?)]))?;}
            for chunk_number in [2,3,4] {c.query_with_params("MATCH (k:CodeChunk {id:$id}) SET k.node_id=$node",params([("id",uuid_value(id(chunk_number))),("node",uuid_value(id(303)))]))?;}
            for (index,community) in communities.iter().enumerate(){
                c.query_with_params("CREATE (n:CodeCommunity) SET n += $row",params([("row",to_row(community)?)]))?;
                let row=value_map(params([("key",uuid_value(community.id)),("community_id",uuid_value(community.id)),("repo_id",uuid_value(community.repo_id)),("model_key",str_value(model_key(&model))),("provider",str_value(&model.provider)),("model_id",str_value(&model.model_id)),("dimensions",Value::Int(model.dimensions as i64)),("summary_hash",str_value(if index==0{"obsolete"}else{community.summary_hash.as_deref().unwrap()}))]));
                c.query_with_params(&format!("MATCH (n:CodeCommunity {{id:$id}}) CREATE (e:CodeSummaryEmbedding:{}) SET e += $row,e.embedding=vector($vector,{},FLOAT32) CREATE (n)-[:HAS_SUMMARY]->(e)",VectorKind::Summary.label(model.dimensions),model.dimensions),params([("id",uuid_value(community.id)),("row",row),("vector",vector_value(&VECTORS[[0,2,1,0][index]])?)]))?;
            }
            for (community,node) in &members {c.query_with_params("MATCH (c:CodeCommunity {id:$community}),(n:CodeNode {id:$node}) CREATE (c)-[:MEMBER]->(n)",params([("community",uuid_value(*community)),("node",uuid_value(*node))]))?;}
            Ok(())
        }).unwrap();
        GraphFixture {
            nodes,
            edges,
            communities,
            members,
        }
    }

    #[tokio::test]
    async fn community_routing_and_every_graph_lookup_preserve_scope_and_metadata() {
        let (_dir, store) = fixture();
        let GraphFixture {
            nodes,
            edges,
            communities,
            ..
        } = graph_fixture(&store);
        let routed = store
            .communities_by_embedding(id(100), &model(), &VECTORS[0], 1)
            .await
            .unwrap();
        assert_eq!(routed[0].0, communities[1]);
        assert!((routed[0].1 - 0.9711789).abs() < 1e-6);
        assert_eq!(
            store.community_file_ids(&[id(402), id(403)]).await.unwrap(),
            [id(101), id(102)]
        );
        assert_eq!(
            store
                .edges_for_nodes(id(100), &[id(301), id(302)])
                .await
                .unwrap(),
            edges
        );
        assert!(store
            .edges_for_nodes(id(200), &[id(301)])
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            store.nodes_by_ids(&[id(301)]).await.unwrap(),
            [nodes[0].clone()]
        );
        assert_eq!(
            store
                .chunks_for_nodes(&[id(303)])
                .await
                .unwrap()
                .iter()
                .map(|c| c.id)
                .collect::<Vec<_>>(),
            [id(2), id(3), id(4)]
        );
        assert_eq!(
            store
                .surfaces(
                    id(100),
                    &[NodeKind::EnvVar, NodeKind::HttpRoute],
                    Some(&[id(101)])
                )
                .await
                .unwrap(),
            [nodes[3].clone()]
        );
        assert_eq!(
            store.file_paths(&[id(102), id(101)]).await.unwrap(),
            [
                (id(101), "src/a.rs".to_string()),
                (id(102), "src/b.rs".to_string())
            ]
        );
        let coordinates = ["Mutation.createLab".to_string()];
        assert_eq!(
            store.graphql_fields(id(100), &coordinates).await.unwrap(),
            [nodes[0].clone()]
        );
        assert_eq!(
            store
                .operations_selecting(id(100), &coordinates)
                .await
                .unwrap(),
            [nodes[1].clone()]
        );
    }

    #[tokio::test]
    async fn index_writer_feeds_search_and_invalidates_replaced_inputs() {
        use crate::domain::model::{IndexBundle, Repo};
        use crate::ports::index_store::IndexStore;
        let dir = tempfile::tempdir().unwrap();
        let store = RelateStore::open(&dir.path().join("code.rl"), true).unwrap();
        let repo = Repo {
            id: id(100),
            name: "fixture".into(),
            root_path: "/scratch/index-search".into(),
            commit_sha: None,
            worktree_paths: None,
            listing_rules: None,
        };
        store.upsert_repo(&repo).await.unwrap();
        let source = file(101, 100, "src/a.rs");
        let first = chunk(1, 100, 101, 1, "fn zebra_mango() {}");
        let bundle = |chunk: Chunk| IndexBundle {
            files: vec![source.clone()],
            chunks: vec![chunk],
            ..Default::default()
        };
        let m = model();
        store
            .replace_repo(repo.id, &bundle(first.clone()))
            .await
            .unwrap();
        store
            .save_embeddings(
                &m,
                &[(
                    first.id,
                    hash::sha256_hex(&first.text()),
                    VECTORS[0].to_vec(),
                )],
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .semantic(repo.id, &m, &VECTORS[0], Some(&[source.id]), 1)
                .await
                .unwrap()[0]
                .chunk,
            first
        );
        let revised = chunk(1, 100, 101, 1, "fn replacement_receipt() {}");
        store
            .replace_repo(repo.id, &bundle(revised.clone()))
            .await
            .unwrap();
        assert!(store
            .semantic(repo.id, &m, &VECTORS[0], None, 10)
            .await
            .unwrap()
            .is_empty());
        assert!(store
            .keyword(repo.id, "zebraMango", None, 10)
            .await
            .unwrap()
            .is_empty());
        store
            .save_embeddings(
                &m,
                &[(
                    revised.id,
                    hash::sha256_hex(&revised.text()),
                    VECTORS[1].to_vec(),
                )],
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .semantic(repo.id, &m, &VECTORS[1], None, 1)
                .await
                .unwrap()[0]
                .chunk,
            revised
        );
    }

    #[tokio::test]
    async fn community_writer_changes_visible_routing_and_persists_members() {
        use crate::ports::community_store::CommunityStore;
        let (dir, store) = fixture();
        let GraphFixture {
            communities,
            members,
            ..
        } = graph_fixture(&store);
        assert_eq!(
            store
                .communities_by_embedding(id(100), &model(), &VECTORS[0], 1)
                .await
                .unwrap()[0]
                .0
                .id,
            id(402)
        );
        let mut selected = communities
            .into_iter()
            .filter(|c| c.repo_id == id(100))
            .collect::<Vec<_>>();
        selected[1].summary = Some("different feature policy".into());
        selected[1].summary_hash = Some(hash::sha256_hex("different feature policy"));
        let selected_members = members
            .into_iter()
            .filter(|(community, _)| *community != id(404))
            .collect::<Vec<_>>();
        store
            .replace_communities(id(100), &selected, &selected_members)
            .await
            .unwrap();
        // A changed summary is absent from routing until its new embedding is
        // persisted; the unchanged community retains its original vector.
        assert_eq!(
            store
                .communities_by_embedding(id(100), &model(), &VECTORS[0], 1)
                .await
                .unwrap()[0]
                .0
                .id,
            id(403)
        );
        store
            .save_summary_embedding(id(402), &model(), &VECTORS[0])
            .await
            .unwrap();
        drop(store);
        let reader = RelateStore::open(&dir.path().join("code.rl"), false).unwrap();
        let routes = reader
            .communities_by_embedding(id(100), &model(), &VECTORS[0], 1)
            .await
            .unwrap();
        assert_eq!(routes[0].0, selected[1]);
        assert!((routes[0].1 - 1.0).abs() < 1e-6);
        assert_eq!(
            reader.community_file_ids(&[id(402)]).await.unwrap(),
            [id(101), id(102)]
        );
    }

    #[tokio::test]
    async fn native_and_pg_search_contracts_match_on_real_databases() {
        use crate::adapters::postgres::Postgres;
        use crate::adapters::relate_store::vector_f32;
        use crate::domain::model::{IndexBundle, Repo};
        use crate::ports::{community_store::CommunityStore, index_store::IndexStore};
        let Ok(url) = std::env::var("CHAOS_RELATE_SEARCH_PG_URL") else {
            return;
        };
        // This test seeds fixed IDs in a dedicated disposable comparison DB.
        assert!(
            url.rsplit('/')
                .next()
                .unwrap_or_default()
                .starts_with("chaos_relate_search_test"),
            "use the dedicated Relate search comparison database"
        );
        let pg = Postgres::connect(&url).await.unwrap();
        pg.migrate(true).await.unwrap();
        let (_dir, store) = fixture();
        let GraphFixture {
            nodes,
            edges,
            communities,
            members,
        } = graph_fixture(&store);
        let files: Vec<SourceFile> = store
            .read_entities("MATCH (f:CodeFile) RETURN properties(f)", params([]))
            .unwrap();
        let chunks: Vec<Chunk> = store
            .read_entities("MATCH (c:CodeChunk) RETURN properties(c)", params([]))
            .unwrap();
        for repo_id in [id(100), id(200)] {
            let repo = Repo {
                id: repo_id,
                name: "comparison".into(),
                root_path: format!("/scratch/{repo_id}"),
                commit_sha: None,
                worktree_paths: None,
                listing_rules: None,
            };
            pg.upsert_repo(&repo).await.unwrap();
            let bundle = IndexBundle {
                files: files
                    .iter()
                    .filter(|f| f.repo_id == repo_id)
                    .cloned()
                    .collect(),
                nodes: nodes
                    .iter()
                    .filter(|n| n.repo_id == repo_id)
                    .cloned()
                    .collect(),
                edges: edges
                    .iter()
                    .filter(|e| e.repo_id == repo_id)
                    .cloned()
                    .collect(),
                chunks: chunks
                    .iter()
                    .filter(|c| c.repo_id == repo_id)
                    .cloned()
                    .collect(),
            };
            pg.replace_repo(repo_id, &bundle).await.unwrap();
            let selected = communities
                .iter()
                .filter(|community| community.repo_id == repo_id)
                .cloned()
                .collect::<Vec<_>>();
            let selected_members = members
                .iter()
                .filter(|(community_id, _)| selected.iter().any(|c| c.id == *community_id))
                .copied()
                .collect::<Vec<_>>();
            pg.replace_communities(repo_id, &selected, &selected_members)
                .await
                .unwrap();
        }
        let vectors=store.read(|db| {
            let rows=db.query("MATCH (e:CodeEmbedding) RETURN e.chunk_id,e.provider,e.model_id,e.dimensions,e.content_hash,e.embedding")?.rows;
            rows.iter().map(|row|Ok((uuid(&row[0])?,ModelRef{provider:row[1].as_string().context("provider")?.into(),model_id:row[2].as_string().context("model")?.into(),dimensions:usize::try_from(row[3].as_int().context("dimensions")?)?},row[4].as_string().context("hash")?.to_owned(),vector_f32(&row[5])?.to_vec()))).collect::<Result<Vec<_>>>()
        }).unwrap();
        for (chunk, model, hash, vector) in vectors {
            pg.save_embeddings(&model, &[(chunk, hash, vector)])
                .await
                .unwrap();
        }
        // The stale summary is absent from PG's current summary row. Native
        // still holds that stale derivative and must exclude it before LIMIT.
        for (community, vector) in [(402, 2), (403, 1), (404, 0)] {
            pg.save_summary_embedding(id(community), &model(), &VECTORS[vector])
                .await
                .unwrap();
        }
        let same_hits = |native: Vec<Hit>, postgres: Vec<Hit>| {
            assert_eq!(native.len(), postgres.len());
            for (a, b) in native.iter().zip(postgres.iter()) {
                assert_eq!(a.chunk, b.chunk);
                assert_eq!(a.path, b.path);
                assert!(
                    (a.score - b.score).abs() < 2e-6,
                    "{} != {}",
                    a.score,
                    b.score
                );
            }
        };
        for scope in [None, Some(vec![id(101)]), Some(vec![id(102)]), Some(vec![])] {
            for limit in [1, 3, 10] {
                for query in [&VECTORS[0], &VECTORS[2]] {
                    same_hits(
                        store
                            .semantic(id(100), &model(), query, scope.as_deref(), limit)
                            .await
                            .unwrap(),
                        pg.semantic(id(100), &model(), query, scope.as_deref(), limit)
                            .await
                            .unwrap(),
                    );
                }
                same_hits(
                    store
                        .literal(id(100), "needle_%\\", scope.as_deref(), limit)
                        .await
                        .unwrap(),
                    pg.literal(id(100), "needle_%\\", scope.as_deref(), limit)
                        .await
                        .unwrap(),
                );
            }
        }
        // BM25 differs from ts_rank_cd; compare exact identifier candidates
        // with enough room for the complete fixture, without asserting equal scores.
        for query in ["zebraMango", "zebra_mango", "routeAudit"] {
            let a = store.keyword(id(100), query, None, 20).await.unwrap();
            let b = pg.keyword(id(100), query, None, 20).await.unwrap();
            let keys = |hits: Vec<Hit>| {
                hits.into_iter()
                    .map(|h| h.chunk.id)
                    .collect::<std::collections::BTreeSet<_>>()
            };
            assert_eq!(keys(a), keys(b), "keyword candidates for {query}");
        }
        let a = store
            .communities_by_embedding(id(100), &model(), &VECTORS[0], 10)
            .await
            .unwrap();
        let b = pg
            .communities_by_embedding(id(100), &model(), &VECTORS[0], 10)
            .await
            .unwrap();
        assert_eq!(a.len(), b.len());
        for (one, two) in a.iter().zip(b.iter()) {
            assert_eq!(one.0, two.0);
            assert!((one.1 - two.1).abs() < 2e-6);
        }
        let coordinates = ["Mutation.createLab".to_owned()];
        assert_eq!(
            store.community_file_ids(&[id(402), id(403)]).await.unwrap(),
            pg.community_file_ids(&[id(402), id(403)]).await.unwrap()
        );
        assert_eq!(
            store
                .edges_for_nodes(id(100), &[id(301), id(302)])
                .await
                .unwrap(),
            pg.edges_for_nodes(id(100), &[id(301), id(302)])
                .await
                .unwrap()
        );
        assert_eq!(
            store.nodes_by_ids(&[id(301), id(302)]).await.unwrap(),
            pg.nodes_by_ids(&[id(301), id(302)]).await.unwrap()
        );
        assert_eq!(
            store.chunks_for_nodes(&[id(303)]).await.unwrap(),
            pg.chunks_for_nodes(&[id(303)]).await.unwrap()
        );
        assert_eq!(
            store
                .surfaces(id(100), &[NodeKind::EnvVar, NodeKind::HttpRoute], None)
                .await
                .unwrap(),
            pg.surfaces(id(100), &[NodeKind::EnvVar, NodeKind::HttpRoute], None)
                .await
                .unwrap()
        );
        assert_eq!(
            store.file_paths(&[id(101), id(102)]).await.unwrap(),
            pg.file_paths(&[id(101), id(102)]).await.unwrap()
        );
        assert_eq!(
            store.graphql_fields(id(100), &coordinates).await.unwrap(),
            pg.graphql_fields(id(100), &coordinates).await.unwrap()
        );
        assert_eq!(
            store
                .operations_selecting(id(100), &coordinates)
                .await
                .unwrap(),
            pg.operations_selecting(id(100), &coordinates)
                .await
                .unwrap()
        );
    }
}
