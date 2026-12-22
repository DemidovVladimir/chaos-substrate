//! Audit recorded agent feature calls without exposing source text or answers.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Deserialize)]
struct Fixture {
    cases: Vec<Case>,
}
#[derive(Debug, Deserialize)]
struct Case {
    id: String,
    dataset: String,
    repo: String,
    question: String,
    budget: usize,
    kind: String,
    targets: Vec<Target>,
}
#[derive(Debug, Deserialize)]
struct Target {
    path: String,
    marker: String,
}
#[derive(Debug, Deserialize)]
struct Trial {
    rows: Vec<Trace>,
}
#[derive(Debug, Deserialize)]
struct Trace {
    id: String,
    dataset: String,
    calls: Vec<Call>,
    answer: Option<Answer>,
}
#[derive(Debug, Deserialize)]
struct Call {
    args: Option<Args>,
    answer: Option<Evidence>,
    #[serde(default)]
    denied: bool,
}
#[derive(Debug, Deserialize)]
struct Args {
    question: String,
    repo: String,
    budget_tokens: usize,
    persist: bool,
}
#[derive(Debug, Deserialize)]
struct Evidence {
    excerpts: Vec<Excerpt>,
    #[serde(default)]
    warnings: Vec<String>,
}
#[derive(Debug, Deserialize)]
struct Excerpt {
    path: String,
    code: String,
}
#[derive(Debug, Deserialize)]
struct Answer {
    status: String,
    citations: Vec<Citation>,
}
#[derive(Debug, Deserialize)]
struct Citation {
    path: String,
    quote: String,
}
#[derive(Debug, Serialize)]
struct Audit {
    id: String,
    dataset: String,
    kind: String,
    status: Option<String>,
    calls: usize,
    invalid_citations: usize,
    first_target_markers: Vec<bool>,
    retrieved_target_markers: Vec<bool>,
    cited_target_excerpts: Vec<bool>,
    calls_after_explicit_missing: usize,
    calls_after_complete_first: usize,
    invalid_scope_calls: usize,
}
fn audit(case: &Case, trace: &Trace) -> Audit {
    let first = trace.calls.first().and_then(|c| c.answer.as_ref());
    let excerpts: Vec<_> = trace
        .calls
        .iter()
        .filter_map(|c| c.answer.as_ref())
        .flat_map(|e| &e.excerpts)
        .collect();
    let present = |target: &Target, excerpt: &Excerpt| {
        target.path == excerpt.path && excerpt.code.contains(&target.marker)
    };
    // Previous metric: presence of the expected source marker in retrieved
    // excerpts. It does not establish that an answer's citation is valid.
    Audit {
        id: case.id.clone(),
        dataset: case.dataset.clone(),
        kind: case.kind.clone(),
        status: trace.answer.as_ref().map(|a| a.status.clone()),
        calls: trace.calls.len(),
        invalid_citations: 0,
        first_target_markers: case
            .targets
            .iter()
            .map(|t| first.is_some_and(|f| f.excerpts.iter().any(|e| present(t, e))))
            .collect(),
        retrieved_target_markers: case
            .targets
            .iter()
            .map(|t| excerpts.iter().any(|e| present(t, e)))
            .collect(),
        cited_target_excerpts: vec![false; case.targets.len()],
        calls_after_explicit_missing: 0,
        calls_after_complete_first: 0,
        invalid_scope_calls: 0,
    }
}
fn run(fixture: Fixture, trial: Trial) -> Result<Vec<Audit>> {
    let mut rows = BTreeMap::new();
    for row in &trial.rows {
        ensure!(
            rows.insert((&row.dataset, &row.id), row).is_none(),
            "duplicate agent trace"
        );
    }
    ensure!(
        rows.len() == fixture.cases.len(),
        "fixture and trace counts differ"
    );
    fixture
        .cases
        .iter()
        .map(|case| {
            let trace = rows
                .remove(&(&case.dataset, &case.id))
                .context("missing agent trace")?;
            Ok(audit(case, trace))
        })
        .collect()
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    ensure!(args.len() == 2, "usage: agent_followup_audit FIXTURE TRACE");
    let fixture = serde_json::from_reader(std::fs::File::open(Path::new(&args[0]))?)?;
    let trace = serde_json::from_reader(std::fs::File::open(Path::new(&args[1]))?)?;
    println!("{}", serde_json::to_string(&run(fixture, trace)?)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn case(kind: &str) -> Case {
        serde_json::from_value(json!({"id":"q","dataset":"synthetic","repo":"test","question":"What is the limit?","budget":2000,"kind":kind,"targets":[{"path":"src/a.rs","marker":"limit = 7"}]})).unwrap()
    }
    fn call(question: &str, excerpts: serde_json::Value, warnings: serde_json::Value) -> Call {
        serde_json::from_value(json!({"args":{"question":question,"repo":"test","budget_tokens":2000,"persist":false},"answer":{"excerpts":excerpts,"warnings":warnings}})).unwrap()
    }
    #[test]
    fn wrong_path_and_invented_quote_are_not_supported_citations() {
        let trace = Trace { id:"q".into(),dataset:"synthetic".into(), calls:vec![call("What is the limit?",json!([{"path":"src/a.rs","code":"let limit = 7;"}]),json!([]))], answer:Some(serde_json::from_value(json!({"status":"answered","citations":[{"path":"src/b.rs","quote":"limit = 7"},{"path":"src/a.rs","quote":"limit = 8"}]})).unwrap()) };
        let result = audit(&case("supported"), &trace);
        assert_eq!(result.retrieved_target_markers, vec![true]);
        assert_eq!(result.invalid_citations, 2);
        assert_eq!(result.cited_target_excerpts, vec![false]);
    }
    #[test]
    fn an_explicit_missing_file_must_not_trigger_another_lookup() {
        let trace = Trace{id:"q".into(),dataset:"synthetic".into(), calls:vec![call("What is the limit?",json!([]),json!(["Indexed source src/missing.rs was not found in this repository. No evidence from that file."])),call("Find another limit",json!([{"path":"src/a.rs","code":"let limit = 7;"}]),json!([]))],answer:None};
        assert_eq!(
            audit(&case("missing"), &trace).calls_after_explicit_missing,
            1
        );
    }
    #[test]
    fn a_followup_citation_is_bound_to_an_actual_returned_excerpt() {
        let trace = Trace{id:"q".into(),dataset:"synthetic".into(),calls:vec![call("What is the limit?",json!([]),json!([])),call("What limit does src/a.rs set?",json!([{"path":"src/a.rs","code":"let limit = 7;"}]),json!([]))],answer:Some(serde_json::from_value(json!({"status":"answered","citations":[{"path":"src/a.rs","quote":"limit = 7"}]})).unwrap())};
        let result = audit(&case("supported"), &trace);
        assert_eq!(result.first_target_markers, vec![false]);
        assert_eq!(result.cited_target_excerpts, vec![true]);
        assert_eq!(result.invalid_citations, 0);
    }
}
