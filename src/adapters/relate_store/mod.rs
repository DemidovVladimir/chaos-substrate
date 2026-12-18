//! Embedded graph storage for the code index.

use anyhow::{ensure, Context, Result};
use relate::{Connection, Database, OpenMode, OpenOptions};
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};

pub mod codec;
pub mod community;
pub mod index;
#[cfg(unix)]
pub mod read_cache;
pub mod schema;
pub mod search;
pub mod snapshot;
pub use codec::*;
pub use schema::VectorKind;
use std::time::Duration;

pub struct RelateStore {
    db: Database,
    writable: bool,
    changed: AtomicBool,
    writer: Mutex<()>,
}

impl RelateStore {
    pub fn open(path: &Path, writable: bool) -> Result<Self> {
        let initialized = path.exists() && path.metadata()?.len() > 0;
        let path = path.to_str().context("Relate path must be UTF-8")?;
        let db = if writable {
            Database::open_with(
                path,
                OpenOptions {
                    checkpoint_interval: Some(Duration::ZERO),
                    ..OpenOptions::with_mode(OpenMode::Writable)
                },
            )?
        } else {
            Database::open_read_only(path)?
        };
        let mut conn = db.connect()?;
        if writable && !initialized {
            schema::initialize(&mut conn)?;
        } else {
            schema::verify(&mut conn)?;
        }
        drop(conn);
        Ok(Self {
            db,
            writable,
            changed: AtomicBool::new(writable && !initialized),
            writer: Mutex::new(()),
        })
    }

    pub fn read<T>(&self, query: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let mut connection = self.db.connect()?;
        connection.begin_read_only()?;
        finish(&mut connection, query)
    }

    pub fn write<T>(&self, change: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        ensure!(self.writable, "code store is read-only");
        let _writer = self
            .writer
            .lock()
            .map_err(|_| anyhow::anyhow!("Relate writer lock poisoned"))?;
        let mut connection = self.db.connect()?;
        connection.begin()?;
        let result = finish(&mut connection, change)?;
        self.changed.store(true, Ordering::Release);
        Ok(result)
    }

    fn has_committed_changes(&self) -> bool {
        self.changed.load(Ordering::Acquire)
    }

    pub fn ensure_vector_index(&self, kind: VectorKind, dimensions: usize) -> Result<()> {
        ensure!(self.writable, "code store is read-only");
        let _writer = self
            .writer
            .lock()
            .map_err(|_| anyhow::anyhow!("Relate writer lock poisoned"))?;
        let mut conn = self.db.connect()?;
        kind.create_index(&mut conn, dimensions)?;
        self.changed.store(true, Ordering::Release);
        Ok(())
    }
}

fn finish<T>(
    conn: &mut Connection,
    operation: impl FnOnce(&mut Connection) -> Result<T>,
) -> Result<T> {
    match operation(conn) {
        Ok(value) => {
            conn.commit()?;
            Ok(value)
        }
        Err(error) => {
            conn.rollback().context("rollback Relate transaction")?;
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;
    use relate::Value;

    #[test]
    fn domain_metadata_and_generated_search_fields_round_trip() {
        use crate::domain::model::{Node, NodeKind};
        use uuid::Uuid;
        let dir = tempfile::tempdir().unwrap();
        let store = RelateStore::open(&dir.path().join("code.rl"), true).unwrap();
        let node = Node {
            id: Uuid::new_v4(),
            repo_id: Uuid::nil(),
            file_id: None,
            kind: NodeKind::Field,
            stable_id: "é::field".into(),
            name: "field".into(),
            signature: None,
            doc: None,
            line_start: Some(1),
            line_end: None,
            metadata: serde_json::json!({
                "language":"graphql","qualified_name":"Query.field",
                "root_fields":["Query.field"],"large":u64::MAX,"nested":{"k":null}
            }),
        };
        store
            .write(|c| {
                c.query_with_params(
                    "CREATE (n:CodeNode) SET n += $row",
                    params([("row", node_row(&node)?)]),
                )?;
                Ok(())
            })
            .unwrap();
        store.read(|c| {
            let rows = c.query("MATCH (n:CodeNode {qualified_name:'Query.field'}) RETURN properties(n),n.metadata_language,n.root_fields")?.rows;
            assert_eq!(rows.len(),1);
            assert_eq!(decode::<Node>(&rows[0][0])?,node);
            assert_eq!(rows[0][1],str_value("graphql"));
            assert_eq!(rows[0][2],list([str_value("Query.field")]));
            Ok(())
        }).unwrap();
        assert_eq!(
            identifier_terms("zebraMango HTTPRouter snake_case / raw"),
            "case http mango router snake zebra"
        );
    }

    #[test]
    fn native_vector_indexes_filter_model_and_scope_before_ranking() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("code.rl");
        let store = RelateStore::open(&path, true).unwrap();
        store.ensure_vector_index(VectorKind::Chunk, 3).unwrap();
        store.ensure_vector_index(VectorKind::Chunk, 3).unwrap();
        store.ensure_vector_index(VectorKind::Summary, 3).unwrap();
        store.write(|c| {
            c.query_with_params("CREATE (:CodeEmbedding:CodeEmbeddingD3 {key:'outside',repo_id:'other',model_key:'m',file_id:'f',embedding:vector($a,3,FLOAT32)}), (:CodeEmbedding:CodeEmbeddingD3 {key:'inside',repo_id:'r',model_key:'m',file_id:'f',embedding:vector($b,3,FLOAT32)})",params([
                ("a",vector_value(&[1.,0.,0.])?),("b",vector_value(&[0.,1.,0.])?)
            ]))?;
            Ok(())
        }).unwrap();
        drop(store);
        let reader = RelateStore::open(&path, false).unwrap();
        reader.read(|c|{
            assert!(VectorKind::Chunk.exists(c,3)?);
            assert!(!VectorKind::Chunk.exists(c,4)?);
            let rows=c.query_with_params("MATCH (e:CodeEmbeddingD3) SEARCH e IN (VECTOR INDEX code_embedding_d3 FOR $v WHERE e.repo_id='r' AND e.model_key='m' AND e.file_id IN ['f'] LIMIT 1) SCORE AS score RETURN e.key,e.embedding",params([("v",vector_value(&[1.,0.,0.])?)]))?.rows;
            assert_eq!(rows.len(),1);
            assert_eq!(rows[0][0],str_value("inside"));
            assert_eq!(vector_f32(&rows[0][1])?, &[0.,1.,0.]);
            Ok(())
        }).unwrap();
    }

    #[test]
    fn failed_graph_write_leaves_no_partial_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("code.rl");
        let store = RelateStore::open(&path, true).unwrap();
        let result: Result<()> = store.write(|conn| {
            conn.query("CREATE (:CodeRepo {id:'first', root_path:'/test/first'})")?;
            bail!("injected failure after first mutation");
        });
        assert!(result.unwrap_err().to_string().contains("injected failure"));
        drop(store);
        let reader = RelateStore::open(&path, false).unwrap();
        assert_eq!(
            reader
                .read(|c| Ok(c.query("MATCH (r:CodeRepo) RETURN count(r)")?.rows))
                .unwrap(),
            vec![vec![Value::Int(0)]],
            "failed transaction must not publish a partial graph"
        );
    }

    #[test]
    fn code_schema_rejects_duplicate_repository_identity() {
        let dir = tempfile::tempdir().unwrap();
        let store = RelateStore::open(&dir.path().join("code.rl"), true).unwrap();
        store
            .write(|c| {
                c.query("CREATE (:CodeRepo {id:'r', root_path:'/repo'})")?;
                Ok(())
            })
            .unwrap();
        assert!(store
            .write(|c| {
                c.query("CREATE (:CodeRepo {id:'r', root_path:'/other'})")?;
                Ok(())
            })
            .is_err());
    }
}
