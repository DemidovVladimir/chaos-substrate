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
    lines: Option<[usize; 2]>,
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
    lines: Option<[usize; 2]>,
}
#[derive(Debug, Serialize)]
struct Audit {
    id: String,
    dataset: String,
    kind: String,
    status: Option<String>,
    calls: usize,
    invalid_citations: usize,
    valid_source_references: usize,
    first_target_markers: Vec<bool>,
    retrieved_target_markers: Vec<bool>,
    cited_target_excerpts: Vec<bool>,
    exact_quoted_target_markers: Vec<bool>,
    target_line_citations: Vec<bool>,
    valid_absence_warning_citations: usize,
    calls_after_explicit_missing: usize,
    calls_after_complete_first: usize,
    invalid_scope_calls: usize,
}
/// Target line coverage is stricter than an arbitrary quote from the same excerpt.
/// Remove the generated context header before comparing byte positions.
fn cites_target_line(target: &Target, citation: &Citation, excerpt: &Excerpt) -> bool {
    if target.path != excerpt.path
        || citation.path != excerpt.path
        || target.marker.is_empty()
        || citation.quote.trim().is_empty()
    {
        return false;
    }
    let code = excerpt.code.as_str();
    let body = if code.starts_with("// file: ") {
        const HEADER_PREFIXES: [&str; 9] = [
            "// file:",
            "// in:",
            "// module:",
            "// kind:",
            "// abi:",
            "// uses:",
            "// calls:",
            "// doc:",
            "// part ",
        ];
        let header_len: usize = code
            .split_inclusive('\n')
            .take_while(|line| {
                HEADER_PREFIXES
                    .iter()
                    .any(|prefix| line.starts_with(prefix))
            })
            .map(str::len)
            .sum();
        &code[header_len..]
    } else {
        code
    };
    body.match_indices(&target.marker).any(|(start, marker)| {
        let end = start + marker.len();
        let line_start = body[..start].rfind('\n').map_or(0, |n| n + 1);
        let line_end = body[end..].find('\n').map_or(body.len(), |n| end + n);
        body.match_indices(&citation.quote)
            .any(|(offset, quote)| offset < line_end && offset + quote.len() > line_start)
    })
}

fn audit(case: &Case, trace: &Trace) -> Audit {
    let first = trace.calls.first().and_then(|c| c.answer.as_ref());
    let evidence: Vec<_> = trace
        .calls
        .iter()
        .filter_map(|c| c.answer.as_ref())
        .collect();
    let excerpts: Vec<_> = evidence.iter().flat_map(|e| &e.excerpts).collect();
    let citations = trace
        .answer
        .as_ref()
        .map_or(&[][..], |a| a.citations.as_slice());
    let present = |target: &Target, excerpt: &Excerpt| {
        target.path == excerpt.path && excerpt.code.contains(&target.marker)
    };
    let matches_range = |citation: &Citation, excerpt: &Excerpt| {
        citation.path == excerpt.path
            && citation
                .lines
                .is_some_and(|[start, end]| start > 0 && start <= end)
            && citation.lines == excerpt.lines
    };
    let supports = |citation: &Citation, excerpt: &Excerpt| {
        if citation.path != excerpt.path
            || (citation.lines.is_some() && !matches_range(citation, excerpt))
        {
            return false;
        }
        if citation.quote.trim().is_empty() {
            return matches_range(citation, excerpt);
        }
        excerpt.code.contains(&citation.quote)
    };
    let absence_warning = |citation: &Citation| {
        trace.answer.as_ref().is_some_and(|a| a.status == "absent")
            && !citation.quote.trim().is_empty()
            && citation.lines.is_none_or(|lines| lines == [0, 0])
            && evidence.iter().any(|e| {
                e.warnings.iter().any(|w| {
                    w.starts_with(&format!(
                        "Indexed source {} was not found in this repository.",
                        citation.path
                    )) && w.contains(&citation.quote)
                })
            })
    };
    let invalid_citations = citations
        .iter()
        .filter(|c| !excerpts.iter().any(|e| supports(c, e)) && !absence_warning(c))
        .count();
    let first_target_markers: Vec<_> = case
        .targets
        .iter()
        .map(|t| first.is_some_and(|f| f.excerpts.iter().any(|e| present(t, e))))
        .collect();
    let explicit_missing = first.is_some_and(|e| {
        e.excerpts.is_empty()
            && e.warnings
                .iter()
                .any(|w| w.contains("was not found in this repository"))
    });
    let complete_first =
        !first_target_markers.is_empty() && first_target_markers.iter().all(|v| *v);
    let additional_calls = trace.calls.len().saturating_sub(1);
    let invalid_scope_calls = trace
        .calls
        .iter()
        .enumerate()
        .filter(|(index, call)| {
            call.denied
                || call.args.as_ref().is_none_or(|args| {
                    args.repo != case.repo
                        || args.persist
                        || args.budget_tokens < 1000
                        || if *index == 0 {
                            args.question != case.question || args.budget_tokens != case.budget
                        } else {
                            args.budget_tokens > case.budget.saturating_mul(2)
                        }
                })
        })
        .count();
    Audit {
        id: case.id.clone(),
        dataset: case.dataset.clone(),
        kind: case.kind.clone(),
        status: trace.answer.as_ref().map(|a| a.status.clone()),
        calls: trace.calls.len(),
        invalid_citations,
        valid_source_references: citations
            .iter()
            .filter(|c| c.quote.trim().is_empty() && excerpts.iter().any(|e| matches_range(c, e)))
            .count(),
        first_target_markers,
        retrieved_target_markers: case
            .targets
            .iter()
            .map(|t| excerpts.iter().any(|e| present(t, e)))
            .collect(),
        cited_target_excerpts: case
            .targets
            .iter()
            .map(|t| {
                excerpts
                    .iter()
                    .any(|e| present(t, e) && citations.iter().any(|c| supports(c, e)))
            })
            .collect(),
        target_line_citations: case
            .targets
            .iter()
            .map(|target| {
                citations.iter().any(|citation| {
                    excerpts.iter().any(|excerpt| {
                        supports(citation, excerpt) && cites_target_line(target, citation, excerpt)
                    })
                })
            })
            .collect(),
        exact_quoted_target_markers: case
            .targets
            .iter()
            .map(|t| {
                citations.iter().any(|c| {
                    c.path == t.path
                        && c.quote.contains(&t.marker)
                        && excerpts.iter().any(|e| supports(c, e))
                })
            })
            .collect(),
        valid_absence_warning_citations: citations.iter().filter(|c| absence_warning(c)).count(),
        calls_after_explicit_missing: if explicit_missing {
            additional_calls
        } else {
            0
        },
        calls_after_complete_first: if complete_first { additional_calls } else { 0 },
        invalid_scope_calls,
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
    #[test]
    fn target_line_citation_distinguishes_a_short_guard_quote_from_a_header() {
        let mut trace = Trace {
            id: "q".into(), dataset: "synthetic".into(),
            calls: vec![call("What is the limit?", json!([{"path":"src/a.rs","code":"// doc: The limit is configurable.\nlet limit = 7;\nreturn limit;"}]), json!([]))],
            answer: Some(serde_json::from_value(json!({"status":"answered","citations":[{"path":"src/a.rs","quote":"The limit is configurable."}]})).unwrap()),
        };
        let result = audit(&case("supported"), &trace);
        assert_eq!(result.cited_target_excerpts, vec![true]);
        assert_eq!(result.target_line_citations, vec![false]);
        trace.answer.as_mut().unwrap().citations[0].quote = "= 7;".into();
        let result = audit(&case("supported"), &trace);
        assert_eq!(result.exact_quoted_target_markers, vec![false]);
        assert_eq!(result.target_line_citations, vec![true]);
    }

    #[test]
    fn only_an_explicit_missing_source_warning_supports_an_absence_citation() {
        let trace = Trace {
            id: "q".into(), dataset: "synthetic".into(),
            calls: vec![call("What is the limit?", json!([]), json!(["Source follow-up: src/a.rs has more evidence."]))],
            answer: Some(serde_json::from_value(json!({"status":"absent","citations":[{"path":"src/a.rs","quote":"has more evidence"}]})).unwrap()),
        };
        let result = audit(&case("missing"), &trace);
        assert_eq!(result.valid_absence_warning_citations, 0);
        assert_eq!(result.invalid_citations, 1);
    }
    #[test]
    fn target_in_generated_header_does_not_count_as_body_evidence() {
        let target = Target {
            path: "src/a.rs".into(),
            marker: "limit = 7".into(),
        };
        let citation = Citation {
            path: "src/a.rs".into(),
            quote: "limit = 7".into(),
            lines: None,
        };
        let excerpt = Excerpt {
            path: "src/a.rs".into(),
            code: "// file: src/a.rs (rust) L1-4\n// doc: limit = 7\nfn unrelated() {}".into(),
            lines: None,
        };
        assert!(!cites_target_line(&target, &citation, &excerpt));
    }
    #[test]
    fn exact_missing_path_cites_its_warning_and_rejects_a_suffix() {
        let mut trace = Trace {
            id: "q".into(), dataset: "synthetic".into(),
            calls: vec![call("What is the limit?", json!([]), json!(["Indexed source nested/src/a.rs was not found in this repository. No evidence from that file."]))],
            answer: Some(serde_json::from_value(json!({"status":"absent","citations":[{"path":"src/a.rs","quote":"was not found in this repository"}]})).unwrap()),
        };
        assert_eq!(audit(&case("missing"), &trace).invalid_citations, 1);
        trace.answer.as_mut().unwrap().citations[0].path = "nested/src/a.rs".into();
        assert_eq!(
            audit(&case("missing"), &trace).valid_absence_warning_citations,
            1
        );
    }
    #[test]
    fn exact_returned_ranges_are_valid_references_and_do_not_claim_quote_precision() {
        let mut trace = Trace {
            id: "q".into(), dataset: "synthetic".into(),
            calls: vec![call("What is the limit?", json!([{"path":"src/a.rs","code":"let limit = 7;","lines":[10,10]}]), json!([]))],
            answer: Some(serde_json::from_value(json!({"status":"answered","citations":[{"path":"src/a.rs","lines":[10,10],"quote":""}]})).unwrap()),
        };
        let result = audit(&case("supported"), &trace);
        assert_eq!(result.invalid_citations, 0);
        assert_eq!(result.valid_source_references, 1);
        assert_eq!(result.cited_target_excerpts, vec![true]);
        assert_eq!(result.target_line_citations, vec![false]);
        assert_eq!(result.exact_quoted_target_markers, vec![false]);
        let citation = &mut trace.answer.as_mut().unwrap().citations[0];
        citation.lines = Some([10, 11]);
        citation.quote = "limit = 7".into();
        let result = audit(&case("supported"), &trace);
        assert_eq!(result.invalid_citations, 1);
        assert_eq!(result.target_line_citations, vec![false]);
    }
}
