//! Local validation of compact history import and bounded retrieval. Input is a
//! normalized JSON array produced by a private collector, never committed data.
use anyhow::{ensure, Context, Result};
use chaos_substrate::adapters::history::RelateHistoryStore;
use chaos_substrate::domain::history::{HistoricalRecord, HistoryBatch, HistoryQuery};
use chaos_substrate::ports::history::HistoryStore;
use serde::Deserialize;
use serde_json::json;
use std::{path::PathBuf, time::Instant};

#[derive(Deserialize)]
struct Sample {
    repository: String,
    number: u64,
    path: String,
    title_query: String,
    reference_workspace: String,
    reference_identifier: String,
}

fn main() -> Result<()> {
    let args = std::env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    ensure!(
        (2..=3).contains(&args.len()),
        "usage: history_measure compact-batches.json scratch.rl [sample.json]"
    );
    ensure!(!args[1].exists(), "scratch output already exists");
    let batches: Vec<HistoryBatch> = serde_json::from_reader(std::fs::File::open(&args[0])?)?;
    let store = RelateHistoryStore::open(&args[1])?;
    let start = Instant::now();
    let mut reports = Vec::new();
    for batch in &batches {
        let start = Instant::now();
        let report = store.apply(batch)?;
        ensure!(
            report.commits == batch.commits.len()
                && report.pull_requests == batch.pull_requests.len()
                && report.issues == batch.issues.len(),
            "initial import count mismatch"
        );
        let took = start.elapsed().as_secs_f64() * 1000.;
        let checkpoint = store
            .checkpoint(&batch.repository.key)?
            .context("missing checkpoint")?;
        ensure!(
            checkpoint.observed_merges.len() == batch.merge_changes.len(),
            "merge path checkpoint mismatch"
        );
        reports.push(json!({"commits":report.commits,"pull_requests":report.pull_requests,"issues":report.issues,"merge_changes":report.observed_merge_changes,"files":report.observed_files,"import_ms":took}));
        eprintln!(
            "imported {} commits / {} PRs in {:.2}s",
            report.commits,
            report.pull_requests,
            took / 1000.
        );
    }
    let import_ms = start.elapsed().as_secs_f64() * 1000.;
    let largest = batches
        .iter()
        .max_by_key(|b| b.pull_requests.len())
        .context("missing repository")?;
    let selected: Option<Sample> = args
        .get(2)
        .map(|path| -> Result<Sample> { Ok(serde_json::from_reader(std::fs::File::open(path)?)?) })
        .transpose()?;
    let sample = batches
        .iter()
        .flat_map(|batch| batch.pull_requests.iter().map(move |p| (batch, p)))
        .find(|(b, p)| {
            if let Some(s) = &selected {
                return b.repository.key == s.repository && p.number == s.number;
            }
            p.merge_sha.as_ref().is_some_and(|sha| {
                b.merge_changes
                    .iter()
                    .any(|m| &m.sha == sha && !m.changes.is_empty())
            }) && p.references.iter().any(|r| {
                matches!(
                    r,
                    chaos_substrate::domain::history::HistoryReference::LinearLink { .. }
                )
            })
        })
        .context("missing reference/file sample")?;
    let (batch, pull) = sample;
    let merge = pull.merge_sha.as_ref().unwrap();
    let merge_record = batch
        .merge_changes
        .iter()
        .find(|m| &m.sha == merge)
        .unwrap();
    let change = if let Some(s) = &selected {
        merge_record
            .changes
            .iter()
            .find(|c| c.path == s.path)
            .context("selected first-parent path missing")?
    } else {
        &merge_record.changes[0]
    };
    let path = &change.path;
    let reference = pull
        .references
        .iter()
        .find_map(|r| match r {
            chaos_substrate::domain::history::HistoryReference::LinearLink {
                workspace,
                identifier,
                ..
            } if selected.as_ref().is_none_or(|s| {
                s.reference_workspace == *workspace && s.reference_identifier == *identifier
            }) =>
            {
                Some((workspace, identifier))
            }
            _ => None,
        })
        .unwrap();
    let queries = [
        (
            "exact_pr",
            HistoryQuery::PullRequest {
                repository: batch.repository.key.clone(),
                number: pull.number,
            },
        ),
        (
            "file",
            HistoryQuery::File {
                repository: batch.repository.key.clone(),
                path: path.clone(),
            },
        ),
        (
            "explicit_ref",
            HistoryQuery::Reference {
                identifier: reference.1.clone(),
                workspace: Some(reference.0.clone()),
                explicit_only: true,
            },
        ),
        (
            "title",
            HistoryQuery::Title {
                query: selected
                    .as_ref()
                    .map_or_else(|| pull.title.clone(), |s| s.title_query.clone()),
                repository: Some(batch.repository.key.clone()),
            },
        ),
        (
            "commit",
            HistoryQuery::Commit {
                repository: batch.repository.key.clone(),
                sha: merge.clone(),
            },
        ),
    ];
    let mut scores = Vec::new();
    for (kind, query) in queries {
        let mut timings = Vec::new();
        let mut found = false;
        let mut count = 0;
        for _ in 0..3 {
            let now = Instant::now();
            let hits = store.search(&query, 20)?;
            timings.push(now.elapsed().as_secs_f64() * 1000.);
            count = hits.len();
            found = hits.iter().any(|h| match &h.record {
                HistoricalRecord::PullRequest(p) => {
                    p == pull && h.repository.as_deref() == Some(&batch.repository.key) && h.reachable==Some(true)
                        && (kind!="file" || matches!(&h.evidence,chaos_substrate::domain::history::HistoryEvidence::FirstParentFileChange{merge_sha,path,status}if merge_sha==merge&&path==&change.path&&status==&change.status))
                        && (kind!="explicit_ref" || matches!(&h.evidence,chaos_substrate::domain::history::HistoryEvidence::Reference{reference:chaos_substrate::domain::history::HistoryReference::LinearLink{workspace,identifier,..}}if workspace==reference.0&&identifier==reference.1))
                }
                HistoricalRecord::Commit(c) => batch.commits.iter().any(|expected|&expected.sha==merge && expected==c),
                _ => false,
            });
        }
        ensure!(found, "sample parity failed for {kind}");
        timings.sort_by(f64::total_cmp);
        scores.push(
            json!({"query":kind,"median_ms":timings[1],"result_count":count,"target_found":found}),
        );
    }
    let before = std::fs::metadata(&args[1])?.len();
    let checkpoint = store.checkpoint(&largest.repository.key)?.unwrap();
    let mut empty = largest.clone();
    empty.base_generation = Some(checkpoint.generation);
    empty.full_pulls = false;
    empty.full_issues = false;
    empty.commits.clear();
    empty.pull_requests.clear();
    empty.issues.clear();
    empty.merge_changes.clear();
    empty.external_issues.clear();
    empty.collected_at = chrono::Utc::now();
    let start = Instant::now();
    let report = store.apply(&empty)?;
    let delta_ms = start.elapsed().as_secs_f64() * 1000.;
    let after = std::fs::metadata(&args[1])?.len();
    println!(
        "{}",
        json!({"import_ms":import_ms,"snapshot_bytes":before,"repository_imports":reports,"queries":scores,"empty_delta_ms":delta_ms,"empty_delta_generation":report.generation,"empty_delta_snapshot_bytes":after})
    );
    Ok(())
}
