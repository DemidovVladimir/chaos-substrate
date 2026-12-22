//! Read-only logical comparison of a published Relate snapshot.
use anyhow::{bail, ensure, Context, Result};
use relate::{BatchFlow, CancelToken, Connection, Database, StreamEvent, Value};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

type RowDigest = [u8; 32];

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Group<K> {
    key: K,
    count: usize,
    sha256: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Manifest {
    format: &'static str,
    nodes: Vec<Group<Vec<String>>>,
    relationships: Vec<Group<String>>,
}

fn bytes(hash: &mut Sha256, value: &[u8]) {
    hash.update((value.len() as u64).to_be_bytes());
    hash.update(value);
}

// Encode property types explicitly. Keep list order and exact floating-point
// bits, including each coordinate of the native FLOAT32 code embeddings.
// Unknown persisted types fail the audit instead of being silently omitted.
fn property(hash: &mut Sha256, value: &Value) -> Result<()> {
    match value {
        Value::Null => hash.update(b"n"),
        Value::Bool(v) => hash.update([b'b', u8::from(*v)]),
        Value::Int(v) => {
            hash.update(b"i");
            hash.update(v.to_be_bytes());
        }
        Value::Float(v) => {
            hash.update(b"f");
            hash.update(v.to_bits().to_be_bytes());
        }
        Value::String(v) => {
            hash.update(b"s");
            bytes(hash, v.as_bytes());
        }
        Value::List(items) => {
            hash.update(b"l");
            hash.update((items.len() as u64).to_be_bytes());
            for item in items.iter() {
                property(hash, item)?;
            }
        }
        Value::Map(fields) => {
            hash.update(b"m");
            hash.update((fields.len() as u64).to_be_bytes());
            let mut fields: Vec<_> = fields.iter().collect();
            fields.sort_unstable_by(|a, b| a.0.cmp(b.0));
            for (key, value) in fields {
                bytes(hash, key.as_bytes());
                property(hash, value)?;
            }
        }
        Value::Uuid(v) => {
            hash.update(b"u");
            hash.update(v.to_be_bytes());
        }
        Value::Vector { coord, coords } => {
            hash.update(b"v");
            hash.update([coord.order_rank()]);
            let coordinates = coords
                .as_f32()
                .context("unsupported vector coordinate type")?;
            hash.update((coordinates.len() as u64).to_be_bytes());
            for value in coordinates {
                hash.update(value.to_bits().to_be_bytes());
            }
        }
        _ => bail!("unsupported persisted property type in logical snapshot"),
    }
    Ok(())
}

// Relate streams rows in bounded batches. Only fixed-size digests and node
// identities are retained, even when the original graph contains large code
// excerpts or native vectors. Propagate any failed row or query.
fn scan(
    connection: &mut Connection,
    query: &str,
    mut consume: impl FnMut(&[Value]) -> Result<()> + Send,
) -> Result<()> {
    connection.query_streaming(query, Default::default(), CancelToken::new(), |event| {
        if let StreamEvent::Batch(rows) = event {
            for row in rows {
                consume(&row).map_err(|error| relate::Error::Semantic(error.to_string()))?;
            }
        }
        Ok(BatchFlow::Continue)
    })?;
    Ok(())
}

fn groups<K: Ord>(rows: BTreeMap<K, Vec<RowDigest>>) -> Vec<Group<K>> {
    rows.into_iter()
        .map(|(key, mut digests)| {
            digests.sort_unstable();
            let mut hash = Sha256::new();
            hash.update(b"chaos-logical-group-v1");
            hash.update((digests.len() as u64).to_be_bytes());
            for digest in &digests {
                hash.update(digest);
            }
            Group {
                key,
                count: digests.len(),
                sha256: format!("{:x}", hash.finalize()),
            }
        })
        .collect()
}

fn manifest(connection: &mut Connection) -> Result<Manifest> {
    let mut identities = HashMap::<i64, RowDigest>::new();
    let mut nodes = BTreeMap::<Vec<String>, Vec<RowDigest>>::new();
    let mut unique = HashSet::<RowDigest>::new();
    let mut facts = HashSet::<i64>::new();
    let mut past_owners = HashMap::<i64, usize>::new();
    scan(
        connection,
        "MATCH (n) RETURN id(n), labels(n), properties(n)",
        |row| {
            let [id, Value::List(labels), fields] = row else {
                bail!("malformed node row")
            };
            let id = id.as_int().context("invalid node identity")?;
            let mut labels = labels
                .iter()
                .map(|label| {
                    label
                        .as_string()
                        .map(str::to_owned)
                        .context("invalid node label")
                })
                .collect::<Result<Vec<_>>>()?;
            labels.sort_unstable();
            let mut hash = Sha256::new();
            hash.update(b"chaos-logical-node-v1");
            hash.update((labels.len() as u64).to_be_bytes());
            for label in &labels {
                bytes(&mut hash, label.as_bytes());
            }
            property(&mut hash, fields)?;
            let digest = hash.finalize().into();
            ensure!(
                identities.insert(id, digest).is_none(),
                "duplicate physical node identity"
            );
            // Fact history is the only anonymous repeatable node in these
            // schemas. Each Past row has exactly one owning Fact. Other
            // nodes have stable identity properties and must be distinguishable.
            if labels.iter().any(|label| label == "Past") {
                past_owners.insert(id, 0);
            } else {
                ensure!(unique.insert(digest), "duplicate logical node identity");
                if labels.iter().any(|label| label == "Fact") {
                    facts.insert(id);
                }
            }
            nodes.entry(labels).or_default().push(digest);
            Ok(())
        },
    )?;

    let mut relationships = BTreeMap::<String, Vec<RowDigest>>::new();
    scan(
        connection,
        "MATCH (a)-[r]->(b) RETURN id(a), type(r), id(b), properties(r)",
        |row| {
            let [from, kind, to, fields] = row else {
                bail!("malformed relationship row")
            };
            let from = from.as_int().context("invalid source identity")?;
            let to = to.as_int().context("invalid target identity")?;
            let endpoint = |id: i64| -> Result<&RowDigest> {
                identities
                    .get(&id)
                    .context("relationship endpoint was not scanned")
            };
            let kind = kind.as_string().context("invalid relationship type")?;
            ensure!(
                !past_owners.contains_key(&from),
                "historical fact has an outgoing relationship"
            );
            if let Some(owners) = past_owners.get_mut(&to) {
                ensure!(
                    kind == "REPLACED" && facts.contains(&from),
                    "historical fact has an invalid owner relationship"
                );
                *owners += 1;
            }
            let mut hash = Sha256::new();
            hash.update(b"chaos-logical-relationship-v1");
            hash.update(endpoint(from)?);
            bytes(&mut hash, kind.as_bytes());
            hash.update(endpoint(to)?);
            property(&mut hash, fields)?;
            relationships
                .entry(kind.to_owned())
                .or_default()
                .push(hash.finalize().into());
            Ok(())
        },
    )?;
    ensure!(
        past_owners.values().all(|owners| *owners == 1),
        "each historical fact must have exactly one owner"
    );
    Ok(Manifest {
        format: "chaos-logical-snapshot-v1",
        nodes: groups(nodes),
        relationships: groups(relationships),
    })
}

fn read_manifest(path: &Path) -> Result<Manifest> {
    let db = Database::open_read_only(path.to_str().context("database path is not UTF-8")?)?;
    let mut connection = db.connect()?;
    connection.begin_read_only()?;
    let result = manifest(&mut connection)?;
    connection.commit()?;
    Ok(result)
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    ensure!(
        (1..=2).contains(&args.len()),
        "usage: snapshot_digest SOURCE [RESTORED]"
    );
    let original = read_manifest(Path::new(&args[0]))?;
    if let Some(restored) = args.get(1) {
        ensure!(
            original == read_manifest(Path::new(restored))?,
            "logical snapshot differs from source"
        );
    }
    println!("{}", serde_json::to_string(&original)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(order: bool) -> (tempfile::TempDir, std::path::PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("graph.rl");
        {
            let db = Database::open(path.to_str().unwrap()).unwrap();
            let mut c = db.connect().unwrap();
            let first = "CREATE (:Fact {print:'first',text:'Current fact',words:'fact',added:1})";
            let second = "CREATE (:Thing:Account {key:'account',name:'Account'}), (:Past {text:'Previous fact',until:3}), (:Thing:Account {key:'second',name:'Second'}), (:CodeEmbedding:CodeEmbeddingD3 {key:'v',embedding:vector([0.125,-0.5,0.75],3,FLOAT32)})";
            if order {
                c.query(first).unwrap();
                c.query(second).unwrap();
            } else {
                c.query(second).unwrap();
                c.query(first).unwrap();
            }
            c.query("MATCH (f:Fact), (p:Past), (a:Thing {key:'account'}), (b:Thing {key:'second'}) CREATE (f)-[:REPLACED]->(p), (f)-[:ABOUT]->(a), (a)-[:LINK {fact:'first'}]->(b)").unwrap();
        }
        (directory, path)
    }

    fn change(path: &Path, query: &str) {
        let db = Database::open(path.to_str().unwrap()).unwrap();
        db.connect().unwrap().query(query).unwrap();
    }

    #[test]
    fn digest_detects_same_count_fact_and_history_changes() {
        let (_dir, path) = snapshot(true);
        let original = read_manifest(&path).unwrap();
        change(&path, "MATCH (f:Fact) SET f.text='Different current fact'");
        assert_ne!(original, read_manifest(&path).unwrap());
        let edited = read_manifest(&path).unwrap();
        change(
            &path,
            "MATCH (p:Past) SET p.text='Different historical fact'",
        );
        assert_ne!(edited, read_manifest(&path).unwrap());
    }

    #[test]
    fn digest_ignores_physical_order_but_preserves_relationships_and_vectors() {
        let (_a, first) = snapshot(true);
        let (_b, second) = snapshot(false);
        let original = read_manifest(&first).unwrap();
        assert_eq!(original, read_manifest(&second).unwrap());
        change(&second, "MATCH (a:Thing {key:'account'})-[r:LINK]->(b:Thing {key:'second'}) DELETE r CREATE (b)-[:LINK {fact:'first'}]->(a)");
        assert_ne!(original, read_manifest(&second).unwrap());
        let edited = read_manifest(&second).unwrap();
        change(
            &second,
            "MATCH (v:CodeEmbedding) SET v.embedding=vector([0.125,-0.5,0.7500001],3,FLOAT32)",
        );
        assert_ne!(edited, read_manifest(&second).unwrap());
    }
    #[test]
    fn indistinguishable_past_rows_must_each_belong_to_one_fact() {
        let (_dir, path) = snapshot(true);
        change(&path, "CREATE (:Fact {print:'second',text:'Other fact',words:'fact',added:2})-[:REPLACED]->(:Past {text:'Previous fact',until:3})");
        assert!(read_manifest(&path).is_ok());
        // Sharing one historical row and orphaning its identical twin leaves
        // the counts and multiset of (source content, relationship, target
        // content) unchanged. It breaks the fact store's ownership invariant.
        change(&path, "MATCH (a:Fact {print:'first'})-[:REPLACED]->(p:Past), (b:Fact {print:'second'})-[r:REPLACED]->(:Past) DELETE r CREATE (b)-[:REPLACED]->(p)");
        assert!(read_manifest(&path).is_err());
    }
}
