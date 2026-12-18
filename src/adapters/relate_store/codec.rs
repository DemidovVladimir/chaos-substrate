//! Lossless domain row conversion. Nested metadata remains one JSON string:
//! Relate property values have a narrower type system than arbitrary JSON.
use crate::domain::hash;
use crate::domain::model::{Chunk, Edge, ModelRef, Node, SourceFile};
use anyhow::{bail, ensure, Context, Result};
use relate::Value;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value as Json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use uuid::Uuid;

pub fn str_value(text: impl AsRef<str>) -> Value {
    Value::String(Arc::from(text.as_ref()))
}

pub fn uuid_value(id: Uuid) -> Value {
    str_value(id.to_string())
}

pub fn params<'a>(values: impl IntoIterator<Item = (&'a str, Value)>) -> BTreeMap<String, Value> {
    values.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

pub fn list(values: impl IntoIterator<Item = Value>) -> Value {
    Value::List(Arc::new(values.into_iter().collect()))
}

pub fn value_map(values: BTreeMap<String, Value>) -> Value {
    Value::Map(Arc::new(values.into()))
}

fn json_to_value(value: &Json) -> Result<Value> {
    Ok(match value {
        Json::Null => Value::Null,
        Json::Bool(v) => Value::Bool(*v),
        Json::Number(v) if v.is_i64() => Value::Int(v.as_i64().unwrap()),
        Json::Number(v) if v.is_u64() => Value::Int(i64::try_from(v.as_u64().unwrap())?),
        Json::Number(v) => Value::Float(v.as_f64().context("invalid JSON number")?),
        Json::String(v) => str_value(v),
        Json::Array(v) => list(v.iter().map(json_to_value).collect::<Result<Vec<_>>>()?),
        Json::Object(_) => bail!("nested maps must use explicit metadata encoding"),
    })
}

fn value_to_json(value: &Value) -> Result<Json> {
    Ok(match value {
        Value::Null => Json::Null,
        Value::Bool(v) => json!(v),
        Value::Int(v) => json!(v),
        Value::Float(v) => json!(v),
        Value::String(v) => json!(v.as_ref()),
        Value::List(v) => Json::Array(v.iter().map(value_to_json).collect::<Result<Vec<_>>>()?),
        _ => bail!("unexpected persisted property type"),
    })
}

fn encode_row(mut row: Json, extra: BTreeMap<String, Value>) -> Result<Value> {
    let fields = row.as_object_mut().context("expected a domain object")?;
    if let Some(metadata) = fields.get_mut("metadata") {
        *metadata = Json::String(serde_json::to_string(metadata)?);
    }
    let mut encoded = fields
        .iter()
        .map(|(k, v)| Ok((k.clone(), json_to_value(v)?)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    encoded.extend(extra);
    Ok(value_map(encoded))
}

pub fn to_row<T: Serialize>(entity: &T) -> Result<Value> {
    encode_row(serde_json::to_value(entity)?, BTreeMap::new())
}

pub fn decode<T: DeserializeOwned>(value: &Value) -> Result<T> {
    let Value::Map(properties) = value else {
        bail!("expected a row property map")
    };
    let mut data = serde_json::Map::new();
    for (key, value) in properties.iter() {
        data.insert(
            key.to_string(),
            if key == "metadata" {
                serde_json::from_str(value.as_string().context("metadata must be JSON text")?)?
            } else {
                value_to_json(value)?
            },
        );
    }
    Ok(serde_json::from_value(Json::Object(data))?)
}

pub fn file_row(file: &SourceFile) -> Result<Value> {
    encode_row(
        serde_json::to_value(file)?,
        params([(
            "repo_path",
            str_value(format!("{}:{}", file.repo_id, file.path)),
        )]),
    )
}

pub fn node_row(node: &Node) -> Result<Value> {
    let string_property = |key: &str| {
        node.metadata
            .get(key)
            .and_then(Json::as_str)
            .map_or(Value::Null, str_value)
    };
    let fields = node
        .metadata
        .get("root_fields")
        .and_then(Json::as_array)
        .map(|items| list(items.iter().filter_map(Json::as_str).map(str_value)))
        .unwrap_or(Value::Null);
    encode_row(
        serde_json::to_value(node)?,
        params([
            (
                "repo_stable",
                str_value(format!("{}:{}", node.repo_id, node.stable_id)),
            ),
            ("qualified_name", string_property("qualified_name")),
            ("metadata_language", string_property("language")),
            ("root_fields", fields),
        ]),
    )
}

pub fn chunk_row(chunk: &Chunk) -> Result<Value> {
    encode_row(
        serde_json::to_value(chunk)?,
        params([
            (
                "embedding_input_hash",
                str_value(hash::sha256_hex(&chunk.text())),
            ),
            (
                "identifier_terms",
                str_value(identifier_terms(&format!(
                    "{}\n{}",
                    chunk.header, chunk.body
                ))),
            ),
        ]),
    )
}

pub fn edge_row(edge: &Edge) -> Result<Value> {
    encode_row(
        serde_json::to_value(edge)?,
        params([(
            "edge_key",
            uuid_value(hash::edge_id(
                edge.source_node_id,
                edge.target_node_id,
                edge.kind.as_str(),
            )),
        )]),
    )
}

pub fn model_key(model: &ModelRef) -> String {
    // A tuple encoding is unambiguous even for provider model IDs containing separators.
    let identity = serde_json::to_string(&(&model.provider, &model.model_id, model.dimensions))
        .expect("model identity consists of serializable primitives");
    hash::sha256_hex(&identity)
}

pub fn embedding_key(chunk: Uuid, model: &ModelRef) -> String {
    format!("{chunk}:{}", model_key(model))
}

pub fn vector_value(coordinates: &[f32]) -> Result<Value> {
    ensure!(
        !coordinates.is_empty() && coordinates.iter().all(|x| x.is_finite()),
        "invalid embedding vector"
    );
    Ok(list(
        coordinates.iter().map(|x| Value::Float(f64::from(*x))),
    ))
}

pub fn vector_f32(value: &Value) -> Result<&[f32]> {
    let Value::Vector { coords, .. } = value else {
        bail!("expected a native vector")
    };
    coords.as_f32().context("expected FLOAT32 vector")
}

/// Add only the component words of split identifiers. Raw header/body stay
/// independently indexed, so the database does not store a second code body.
pub fn identifier_terms(text: &str) -> String {
    let mut terms = BTreeSet::new();
    for token in
        text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '-')))
    {
        if token.is_empty() {
            continue;
        }
        let bytes = token.as_bytes();
        let mut start = 0;
        let mut parts = Vec::new();
        for i in 0..bytes.len() {
            let c = bytes[i];
            if matches!(c, b'_' | b'.' | b'/' | b'-') {
                if i > start {
                    parts.push(&token[start..i]);
                }
                start = i + 1;
            } else if i > start
                && c.is_ascii_uppercase()
                && (bytes[i - 1].is_ascii_lowercase()
                    || bytes[i - 1].is_ascii_digit()
                    || (bytes[i - 1].is_ascii_uppercase()
                        && bytes.get(i + 1).is_some_and(u8::is_ascii_lowercase)))
            {
                parts.push(&token[start..i]);
                start = i;
            }
        }
        if start < token.len() {
            parts.push(&token[start..]);
        }
        if parts.len() > 1 {
            terms.extend(parts.into_iter().map(str::to_ascii_lowercase));
        }
    }
    terms.into_iter().collect::<Vec<_>>().join(" ")
}
