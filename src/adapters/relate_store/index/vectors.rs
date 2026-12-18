//! Native vector cache. Cache entries retain the original FLOAT32 value so a
//! source line move does not require decoding or recomputing an embedding.
use super::{expect_count, BATCH};
use crate::adapters::relate_store::{
    embedding_key, list, model_key, params, str_value, uuid_value, value_map, vector_f32,
    vector_value, VectorKind,
};
use crate::domain::{
    hash,
    model::{Chunk, ModelRef},
};
use anyhow::{ensure, Context, Result};
use relate::{Connection, Value};
use std::collections::BTreeMap;
use uuid::Uuid;

struct CachedVector {
    model: ModelRef,
    value: Value,
}

pub(super) struct Cache(BTreeMap<String, BTreeMap<String, CachedVector>>);

impl Cache {
    pub(super) fn harvest(
        conn: &mut Connection,
        repo: Uuid,
        files: Option<&[Uuid]>,
    ) -> Result<Self> {
        if files.is_some_and(|files| files.is_empty()) {
            return Ok(Self(BTreeMap::new()));
        }
        let mut args = params([("repo", uuid_value(repo))]);
        let filter = if let Some(files) = files {
            args.insert("files".into(), list(files.iter().copied().map(uuid_value)));
            "AND c.file_id IN $files"
        } else {
            ""
        };
        let rows = conn
            .query_with_params(
                &format!(
                    "MATCH (c:CodeChunk {{repo_id:$repo}})-[:HAS_EMBEDDING]->(e:CodeEmbedding)
            WHERE e.content_hash=c.embedding_input_hash {filter}
            WITH e.content_hash AS fingerprint,e.model_key AS model_key,min(e.key) AS chosen
            MATCH (v:CodeEmbedding {{key:chosen}})
            RETURN fingerprint,v.provider,v.model_id,v.dimensions,v.embedding"
                ),
                args,
            )?
            .rows;
        let mut cache = BTreeMap::<String, BTreeMap<String, CachedVector>>::new();
        for row in rows {
            let [fingerprint, provider, model_id, dimensions, vector] = row.as_slice() else {
                anyhow::bail!("malformed cached embedding row")
            };
            let model = ModelRef {
                provider: provider
                    .as_string()
                    .context("invalid embedding provider")?
                    .into(),
                model_id: model_id.as_string().context("invalid model id")?.into(),
                dimensions: usize::try_from(
                    dimensions
                        .as_int()
                        .context("invalid embedding dimensions")?,
                )?,
            };
            ensure!(
                vector_f32(vector)?.len() == model.dimensions,
                "stored embedding dimension mismatch"
            );
            cache
                .entry(
                    fingerprint
                        .as_string()
                        .context("invalid embedding fingerprint")?
                        .into(),
                )
                .or_default()
                .entry(model_key(&model))
                .or_insert_with(|| CachedVector {
                    model,
                    value: vector.clone(),
                });
        }
        Ok(Self(cache))
    }

    pub(super) fn restore(&self, conn: &mut Connection, chunks: &[Chunk]) -> Result<()> {
        let mut groups = BTreeMap::<usize, Vec<Value>>::new();
        for chunk in chunks {
            let fingerprint = hash::sha256_hex(&chunk.text());
            if let Some(vectors) = self.0.get(&fingerprint) {
                for item in vectors.values() {
                    groups
                        .entry(item.model.dimensions)
                        .or_default()
                        .push(embedding_row(
                            chunk.id,
                            &item.model,
                            &fingerprint,
                            item.value.clone(),
                        ));
                }
            }
        }
        for (dimensions, rows) in groups {
            write_embeddings(conn, dimensions, &rows, true)?;
        }
        Ok(())
    }
}

fn embedding_row(chunk: Uuid, model: &ModelRef, fingerprint: &str, vector: Value) -> Value {
    let key = embedding_key(chunk, model);
    value_map(params([
        ("key", str_value(&key)),
        (
            "props",
            value_map(params([
                ("chunk_id", uuid_value(chunk)),
                ("provider", str_value(&model.provider)),
                ("model_id", str_value(&model.model_id)),
                ("dimensions", Value::Int(model.dimensions as i64)),
                ("model_key", str_value(model_key(model))),
                ("content_hash", str_value(fingerprint)),
            ])),
        ),
        ("vector", vector),
    ]))
}

pub(super) fn fresh_rows(
    model: &ModelRef,
    rows: &[(Uuid, String, Vec<f32>)],
) -> Result<Vec<Value>> {
    rows.iter()
        .map(|(id, fingerprint, vector)| {
            ensure!(
                vector.len() == model.dimensions,
                "embedding for chunk {id} has {} dimensions; model {} expects {}",
                vector.len(),
                model.model_id,
                model.dimensions
            );
            Ok(embedding_row(
                *id,
                model,
                fingerprint,
                vector_value(vector)?,
            ))
        })
        .collect()
}

pub(super) fn write_embeddings(
    conn: &mut Connection,
    dimensions: usize,
    rows: &[Value],
    native: bool,
) -> Result<()> {
    let label = VectorKind::Chunk.label(dimensions);
    let vector = if native {
        "r.vector"
    } else {
        "vector(r.vector,$dims,FLOAT32)"
    };
    let statement = format!("UNWIND $rows AS r
        MATCH (c:CodeChunk {{id:r.props.chunk_id}}) WHERE c.embedding_input_hash=r.props.content_hash
        MERGE (e:CodeEmbedding {{key:r.key}})
        SET e += r.props, e.repo_id=c.repo_id, e.file_id=c.file_id, e.embedding={vector}
        SET e:{label}
        MERGE (c)-[:HAS_EMBEDDING]->(e) RETURN count(e)");
    for batch in rows.chunks(BATCH) {
        let out = conn
            .query_with_params(
                &statement,
                params([
                    ("rows", list(batch.iter().cloned())),
                    ("dims", Value::Int(dimensions as i64)),
                ]),
            )?
            .rows;
        expect_count(
            &out,
            batch.len(),
            "embedding write references missing or changed source input",
        )?;
    }
    Ok(())
}
