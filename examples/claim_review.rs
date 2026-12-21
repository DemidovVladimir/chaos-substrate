//! Offline evaluation helper. Reads a private JSON batch from stdin and
//! returns compact prepared candidates or review dispositions. Opens no store.
use chaos_substrate::domain::claim_review::{
    prepare_claim, review_claim, ClaimProposal, ClaimSource, ReviewDecision,
};
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
struct Input {
    id: String,
    source: ClaimSource,
    proposal: ClaimProposal,
    review: Option<ReviewDecision>,
}

fn evaluate(input: Input) -> Value {
    let prepared = match prepare_claim(&input.source, &input.proposal) {
        Ok(prepared) => prepared,
        Err(error) => return json!({"id": input.id, "error": error}),
    };
    let Some(decision) = input.review else {
        return json!({"id": input.id, "prepared": prepared});
    };
    match review_claim(&prepared, &decision) {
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
