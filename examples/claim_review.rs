//! Offline evaluation helper. Reads a private JSON batch from stdin and
//! returns compact prepared candidates or review dispositions. Opens no store.
use chaos_substrate::domain::claim_review::{
    prepare_capture_with_title, prepare_claim, prepare_structured_capture,
    prepare_with_operation_context, prepare_with_quote_context, review_capture,
    review_capture_only, review_claim, CaptureDecision, CitationDecision, ClaimError,
    ClaimProposal, ClaimSource, ReviewDecision, StructuredProposal,
};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
struct Input {
    id: String,
    source: ClaimSource,
    #[serde(default)]
    source_title: String,
    #[serde(default)]
    operation_context: bool,
    #[serde(default)]
    quote_context: bool,
    proposal: Option<ClaimProposal>,
    structured_proposal: Option<StructuredProposal>,
    target: Option<String>,
    #[serde(default)]
    capture_only: bool,
    review: Option<ReviewDecision>,
    capture_review: Option<CaptureDecision>,
    citation_review: Option<CitationDecision>,
}

fn evaluate(input: Input) -> Value {
    if input.capture_only && input.target.is_none() {
        return json!({"id": input.id, "error": ClaimError::InvalidTarget});
    }
    let prepared = match (
        &input.proposal,
        &input.structured_proposal,
        input.target.as_deref(),
    ) {
        (Some(proposal), None, Some(target)) if input.quote_context && !input.operation_context => {
            prepare_with_quote_context(&input.source, proposal, target, &input.source_title)
        }
        (_, _, _) if input.quote_context => Err(ClaimError::InvalidProposal),
        (Some(proposal), None, Some(target)) if input.operation_context => {
            prepare_with_operation_context(&input.source, proposal, target, &input.source_title)
        }
        (_, _, _) if input.operation_context => Err(ClaimError::InvalidProposal),
        (Some(proposal), None, Some(target)) => {
            prepare_capture_with_title(&input.source, proposal, target, &input.source_title)
        }
        (Some(proposal), None, None) => prepare_claim(&input.source, proposal),
        (None, Some(proposal), Some(target)) => {
            prepare_structured_capture(&input.source, proposal, target)
        }
        (None, Some(_), None) => Err(ClaimError::InvalidTarget),
        _ => Err(ClaimError::InvalidProposal),
    };
    let prepared = match prepared.and_then(|claim| match input.citation_review {
        Some(review) => claim.with_citation_review(&review),
        None => Ok(claim),
    }) {
        Ok(prepared) => prepared,
        Err(error) => return json!({"id": input.id, "error": error}),
    };
    let disposition = match (input.target.is_some(), input.review, input.capture_review) {
        (_, None, None) => return json!({"id": input.id, "prepared": prepared}),
        (true, Some(entailment), Some(capture)) => review_capture(&prepared, &entailment, &capture),
        (true, None, Some(capture)) if input.capture_only => {
            review_capture_only(&prepared, &capture)
        }
        (false, Some(entailment), None) => review_claim(&prepared, &entailment),
        (true, _, _) => Err(ClaimError::CaptureReviewRequired),
        (false, _, Some(_)) => Err(ClaimError::InvalidTarget),
    };
    match disposition {
        Ok(disposition) => json!({
            "id": input.id,
            "disposition": disposition,
            "candidate_sha256": prepared.candidate_sha256(),
        }),
        Err(error) => json!({"id": input.id, "error": error}),
    }
}

fn main() -> anyhow::Result<()> {
    let inputs: Vec<Input> = serde_json::from_reader(std::io::stdin().lock())?;
    let results: Vec<Value> = inputs.into_iter().map(evaluate).collect();
    serde_json::to_writer(std::io::stdout().lock(), &results)?;
    println!();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_context_keeps_four_spans_and_binds_the_trigger_and_unit() {
        let mut request = json!({
            "id":"quota",
            "source":{"source_id":"record","revision":"v1","blocks":[
                {"id":"A","line":1,"text":"If the link fails, Café retries after 15 seconds."},
                {"id":"B","line":2,"text":"Log a warning."},
                {"id":"C","line":3,"text":"Keep the queue."},
                {"id":"D","line":4,"text":"Notify the owner."}
            ]},
            "proposal":{"claim":"If the link fails, Café retries after 15 seconds, logs a warning, keeps the queue and notifies the owner.",
                "evidence":[{"block":"A","quote":"Café retries after 15"},
                            {"block":"B","quote":"Log a warning."},
                            {"block":"C","quote":"Keep the queue."},
                            {"block":"D","quote":"Notify the owner."}]},
            "target":"What happens on link failure?"
        });
        let run = |v: &Value| evaluate(serde_json::from_value(v.clone()).unwrap());
        let original = run(&request);
        request["quote_context"] = json!(true);
        let expanded = run(&request);
        let spans = expanded["prepared"]["evidence"].as_array().unwrap();
        assert_eq!(spans.len(), 4);
        assert_eq!(spans[0]["quote"], request["source"]["blocks"][0]["text"]);
        assert_eq!(spans[0]["start_byte"], 0);
        assert_eq!(
            spans[0]["end_byte"],
            spans[0]["quote"].as_str().unwrap().len()
        );
        assert_eq!(expanded["prepared"]["claim"], original["prepared"]["claim"]);
        let old = &original["prepared"]["candidate_sha256"];
        assert_ne!(expanded["prepared"]["candidate_sha256"], *old);
        request["capture_only"] = json!(true);
        request["capture_review"] =
            json!({"candidate_sha256":old,"reviewer":"Source","verdict":"durable"});
        assert_eq!(run(&request)["error"], "review_mismatch");
        request["capture_review"] = Value::Null;
        request["citation_review"] = json!({"candidate_sha256":old,"reviewer":"Quotes","parts":[]});
        assert_eq!(run(&request)["error"], "review_mismatch");
    }

    #[test]
    fn operation_context_adds_an_exact_heading_and_requires_new_reviews() {
        let mut request = json!({
            "id":"pilot",
            "source":{"source_id":"record", "revision":"v1", "blocks":[
                {"id":"A","line":1,"text":"2. `startJob` **at** `JOB_READY`**:**"},
                {"id":"B","line":2,"text":"At JOB_READY, require consent before running."}
            ]},
            "proposal":{"claim":"startJob at JOB_READY requires consent before running.",
                        "evidence":[{"block":"B","quote":"At JOB_READY, require consent before running."}]},
            "target":"When is consent required?"
        });
        let run = |v: &Value| evaluate(serde_json::from_value(v.clone()).unwrap());
        let original = run(&request);
        request["operation_context"] = json!(true);
        let updated = run(&request);
        let evidence = updated["prepared"]["evidence"].as_array().unwrap();
        assert_eq!(evidence.len(), 2);
        assert_eq!(evidence[0], original["prepared"]["evidence"][0]);
        assert_eq!(evidence[1]["quote"], "`startJob` **at** `JOB_READY`**:**");
        assert_eq!(evidence[1]["block"], "A");
        assert_eq!(evidence[1]["start_byte"], 3);
        assert_eq!(updated["prepared"]["claim"], original["prepared"]["claim"]);
        let old = &original["prepared"]["candidate_sha256"];
        assert_ne!(updated["prepared"]["candidate_sha256"], *old);
        request["capture_only"] = json!(true);
        request["capture_review"] =
            json!({"candidate_sha256":old,"reviewer":"Source","verdict":"durable"});
        assert_eq!(run(&request)["error"], "review_mismatch");
        request["capture_review"] = Value::Null;
        request["citation_review"] = json!({"candidate_sha256":old,"reviewer":"Quotes","parts":[]});
        assert_eq!(run(&request)["error"], "review_mismatch");
    }
}
