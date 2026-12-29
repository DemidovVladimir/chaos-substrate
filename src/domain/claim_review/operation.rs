//! Optional citation of a unique operation/state heading from the same snapshot.
use super::{
    locate_quote, prepare_capture_with_title, within_budget, ClaimError, ClaimProposal,
    ClaimSource, PreparedClaim, Quote, MAX_EVIDENCE, QUOTE_CHARS, QUOTE_WORDS,
};

/// Prepare the original proposal first. If a matching heading supplies missing
/// context, append it and prepare again so all budgets and bindings still apply.
/// Callers must obtain fresh decisions for the resulting candidate.
pub fn prepare_with_operation_context(
    source: &ClaimSource,
    proposal: &ClaimProposal,
    target: &str,
    source_title: &str,
) -> Result<PreparedClaim, ClaimError> {
    let original = prepare_capture_with_title(source, proposal, target, source_title)?;
    let Some(extra) = supplement(source, &original) else {
        return Ok(original);
    };
    let mut expanded = ClaimProposal {
        claim: proposal.claim.clone(),
        evidence: original
            .candidate
            .evidence
            .iter()
            .map(|span| Quote {
                block: span.block.clone(),
                quote: span.quote.clone(),
            })
            .collect(),
    };
    expanded.evidence.push(extra);
    prepare_capture_with_title(source, &expanded, target, source_title)
}

fn contains(text: &str, identifier: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|word| word == identifier)
}

fn supplement(source: &ClaimSource, original: &PreparedClaim) -> Option<Quote> {
    let claim = original.candidate.claim.as_deref()?;
    let spans = &original.candidate.evidence;
    if spans.len() >= MAX_EVIDENCE {
        return None;
    }
    let cited = |word| spans.iter().any(|s| contains(&s.quote, word));
    let mut selected = None;
    for (index, block) in source.blocks.iter().enumerate() {
        let Some((raw, op, state)) = heading(&block.text) else {
            continue;
        };
        if !contains(claim, op) || !contains(claim, state) {
            continue;
        }
        let (has_op, has_state) = (cited(op), cited(state));
        if has_op && has_state {
            continue;
        }
        // A standalone heading can qualify the very next line only if
        // the quote on that line repeats one of its identifiers.
        let local = spans.iter().any(|s| s.block == block.id);
        let adjacent = || {
            block.text.trim_end().ends_with(raw)
                && source.blocks.get(index + 1).is_some_and(|next| {
                    block.line.checked_add(1) == Some(next.line)
                        && heading(&next.text).is_none()
                        && spans.iter().any(|s| {
                            s.block == next.id
                                && (contains(&s.quote, op) || contains(&s.quote, state))
                        })
                })
        };
        if selected.is_some() || !(local || adjacent()) {
            return None;
        }
        locate_quote(&block.text, raw).ok()?;
        selected = Some(Quote {
            block: block.id.clone(),
            quote: raw.into(),
        });
    }
    selected
}

// Accept only a complete leading label, never an arbitrary window of prose.
// Preserve the Markdown and original bytes when citing it.
fn heading(text: &str) -> Option<(&str, &str, &str)> {
    let text = text.trim_start();
    let text = text
        .strip_prefix("- ")
        .or_else(|| text.strip_prefix("* "))
        .or_else(|| {
            let (n, rest) = text.split_once(". ")?;
            (!n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())).then_some(rest)
        })
        .unwrap_or(text)
        .trim_start();
    let (label, tail) = text.split_once(':')?;
    let tail = tail.strip_prefix("**").unwrap_or(tail);
    if !tail.is_empty() && !tail.starts_with(char::is_whitespace) {
        return None;
    }
    let raw = &text[..text.len() - tail.len()];
    if !within_budget(raw, QUOTE_CHARS, QUOTE_WORDS) {
        return None;
    }
    let mut parts = label
        .split_whitespace()
        .map(|word| word.trim_matches(['*', '`']));
    let (op, link, state) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some()
        || !matches!(link, "at" | "in" | "during")
        || !op.as_bytes().first()?.is_ascii_lowercase()
        || !op.bytes().all(|c| c.is_ascii_alphabetic())
        || !op.bytes().any(|c| c.is_ascii_uppercase())
        || !state.contains('_')
        || !state
            .split('_')
            .all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_uppercase()))
    {
        return None;
    }
    Some((raw, op, state))
}
