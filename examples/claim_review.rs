//! Offline evaluation helper. Reads a private JSON batch from stdin and
//! returns compact prepared candidates or review dispositions. Opens no store.
use chaos_substrate::domain::claim_review::{
    prepare_capture_with_title, prepare_claim, prepare_structured_capture, review_capture,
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
