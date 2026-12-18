//! Private benchmark of native clone parity (generic source inputs).
use anyhow::{ensure, Context, Result};
use chaos_substrate::adapters::history::RelateHistoryStore;
use chaos_substrate::domain::history::{HistoricalRecord, HistoryHit, HistoryQuery};
use chaos_substrate::ports::history::HistoryStore;
use relate::{CloneOptions, Database, Value};
use serde::Deserialize;
use serde_json::json;
use std::time::Instant;

#[derive(Deserialize)]
struct Sample {
    repository: String,
    number: u64,
    path: String,
    title_query: String,
    reference_workspace: String,
    reference_identifier: String,
}

fn logical_rows(path: &str, q: &str) -> Result<Vec<Vec<Value>>> {
    let db = Database::open_read_only(path)?;
    Ok(db.connect()?.query(q)?.rows)
}
fn query_sample(path: &str, s: &Sample) -> Result<(Vec<Vec<HistoryHit>>, Vec<serde_json::Value>)> {
    let store = RelateHistoryStore::open(path)?;
    let exact = HistoryQuery::PullRequest {
        repository: s.repository.clone(),
        number: s.number,
    };
    let pr = store
        .search(&exact, 20)?
        .into_iter()
        .next()
        .context("missing sample PR")?;
    let HistoricalRecord::PullRequest(pr) = pr.record else {
        anyhow::bail!("sample is not PR")
    };
    let sha = pr.merge_sha.context("missing sample merge")?;
    let queries = [
        ("exact_pr", exact),
        (
            "file",
            HistoryQuery::File {
                repository: s.repository.clone(),
                path: s.path.clone(),
            },
        ),
        (
            "explicit_ref",
            HistoryQuery::Reference {
                identifier: s.reference_identifier.clone(),
                workspace: Some(s.reference_workspace.clone()),
                explicit_only: true,
            },
        ),
        (
            "title",
            HistoryQuery::Title {
                query: s.title_query.clone(),
                repository: Some(s.repository.clone()),
            },
        ),
        (
            "commit",
            HistoryQuery::Commit {
                repository: s.repository.clone(),
                sha,
            },
        ),
    ];
    let mut all = Vec::new();
    let mut stats = Vec::new();
    for (name, query) in queries {
        let mut ms = Vec::new();
        let mut results = Vec::new();
        for _ in 0..3 {
            let now = Instant::now();
            results = store.search(&query, 20)?;
            ms.push(now.elapsed().as_secs_f64() * 1000.);
        }
        ms.sort_by(f64::total_cmp);
        stats.push(json!({"query":name,"median_ms":ms[1],"count":results.len()}));
        all.push(results);
    }
    Ok((all, stats))
}
fn main() -> Result<()> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    match args.as_slice() {
        [mode, source, dest] if mode == "clone" => {
            let now = Instant::now();
            Database::clone(source, dest, CloneOptions::default())?;
            println!(
                "{}",
                json!({"clone_ms":now.elapsed().as_secs_f64()*1000.,"source_bytes":std::fs::metadata(source)?.len(),"compact_bytes":std::fs::metadata(dest)?.len()})
            );
        }
        [mode, source, dest, sample] if mode == "verify" => {
            let nodes =
                "MATCH (n:HistoryEntity) RETURN n.key,labels(n),properties(n) ORDER BY n.key";
            let edges="MATCH (a:HistoryEntity)-[r]->(b:HistoryEntity) RETURN a.key,type(r),b.key,properties(r) ORDER BY a.key,type(r),b.key,r.key";
            let original_nodes = logical_rows(source, nodes)?;
            let cloned_nodes = logical_rows(dest, nodes)?;
            ensure!(
                original_nodes == cloned_nodes,
                "clone logical node mismatch"
            );
            let n = original_nodes.len();
            drop(original_nodes);
            drop(cloned_nodes);
            let original_edges = logical_rows(source, edges)?;
            let cloned_edges = logical_rows(dest, edges)?;
            ensure!(
                original_edges == cloned_edges,
                "clone logical edge mismatch"
            );
            let e = original_edges.len();
            drop(original_edges);
            drop(cloned_edges);
            let sample: Sample = serde_json::from_reader(std::fs::File::open(sample)?)?;
            ensure!(
                query_sample(source, &sample)?.0 == query_sample(dest, &sample)?.0,
                "clone typed result mismatch"
            );
            println!(
                "{}",
                json!({"logical_nodes_equal":n,"logical_edges_equal":e,"typed_queries_equal":5})
            );
        }
        [mode, path, sample] if mode == "query" => {
            let sample: Sample = serde_json::from_reader(std::fs::File::open(sample)?)?;
            let (_results, stats) = query_sample(path, &sample)?;
            println!(
                "{}",
                json!({"queries":stats,"snapshot_bytes":std::fs::metadata(path)?.len()})
            );
        }
        _ => anyhow::bail!(
            "usage: clone source dest | verify source dest sample.json | query source sample.json"
        ),
    }
    Ok(())
}
