//! Read-only logical comparison of a published Relate snapshot.
use anyhow::{Context, Result};
use relate::{Connection, Database};
use serde::Serialize;
use std::path::Path;

#[derive(Debug, PartialEq, Eq, Serialize)]
struct Manifest {
    nodes: usize,
    relationships: usize,
}

// Existing restore gate: opening the database and comparing counts.
fn manifest(connection: &mut Connection) -> Result<Manifest> {
    let count = |connection: &mut Connection, query: &str| -> Result<usize> {
        Ok(connection.query(query)?.rows[0][0]
            .as_int()
            .context("count")? as usize)
    };
    Ok(Manifest {
        nodes: count(connection, "MATCH (n) RETURN count(n)")?,
        relationships: count(connection, "MATCH ()-[r]->() RETURN count(r)")?,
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
    let path = std::env::args_os()
        .nth(1)
        .context("usage: snapshot_digest FILE")?;
    println!(
        "{}",
        serde_json::to_string(&read_manifest(Path::new(&path))?)?
    );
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
}
