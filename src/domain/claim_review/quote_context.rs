//! Extend verified quotations in place, keeping the original block and order.
use super::{
    locate_quote, prepare_capture_with_title, within_budget, ClaimError, ClaimProposal,
    ClaimSource, PreparedClaim, Quote, QUOTE_CHARS, QUOTE_WORDS,
};

/// Include the surrounding text of a short block, or the enclosing sentence
/// in a longer block. Never add a fifth span or change the proposed assertion.
pub fn prepare_with_quote_context(
    source: &ClaimSource,
    proposal: &ClaimProposal,
    target: &str,
    source_title: &str,
) -> Result<PreparedClaim, ClaimError> {
    let original = prepare_capture_with_title(source, proposal, target, source_title)?;
    let spans = &original.candidate.evidence;
    let mut changed = false;
    let mut evidence = Vec::with_capacity(spans.len());
    for span in spans {
        let block = source
            .blocks
            .iter()
            .find(|b| b.id == span.block)
            .ok_or(ClaimError::UnknownBlock)?;
        // Keep separately cited passages in the same block independent.
        let mut quote = span.quote.as_str();
        if spans.iter().filter(|s| s.block == span.block).count() == 1 {
            if let Some(context) = surrounding(&block.text, span.start_byte, span.end_byte) {
                changed |= context != quote;
                quote = context;
            }
        }
        evidence.push(Quote {
            block: span.block.clone(),
            quote: quote.into(),
        });
    }
    if !changed {
        return Ok(original);
    }
    let expanded = ClaimProposal {
        claim: proposal.claim.clone(),
        evidence,
    };
    prepare_capture_with_title(source, &expanded, target, source_title)
}

fn surrounding(text: &str, start: usize, end: usize) -> Option<&str> {
    let mut candidate = text.trim();
    if !within_budget(candidate, QUOTE_CHARS, QUOTE_WORDS) {
        let mut left = 0;
        let mut right = text.len();
        // Split only after punctuation followed by whitespace, never inside
        // a decimal, identifier or the original matched substring.
        for (index, _) in text.match_indices(['.', '?', '!']) {
            let boundary = index + 1;
            if !text[boundary..].starts_with(char::is_whitespace) {
                continue;
            }
            if boundary <= start {
                left = boundary;
            } else if boundary >= end {
                right = boundary;
                break;
            }
        }
        candidate = text[left..right].trim();
    }
    if !within_budget(candidate, QUOTE_CHARS, QUOTE_WORDS) {
        return None;
    }
    let (from, to) = locate_quote(text, candidate).ok()?;
    if from > start || to < end {
        return None;
    }
    // Do not invalidate existing reviews just to include a list marker.
    let adds_words = text[from..start].contains(char::is_alphanumeric)
        || text[end..to].contains(char::is_alphanumeric);
    adds_words.then_some(candidate)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expand<'a>(text: &'a str, quote: &str) -> Option<&'a str> {
        let (start, end) = locate_quote(text, quote).unwrap();
        surrounding(text, start, end)
    }

    #[test]
    fn preserves_sentence_boundaries_and_budget() {
        let sentence = "If it rains, wait 2.5 hours.";
        let text = format!("前文. {sentence} {}", "More. ".repeat(35));
        assert_eq!(expand(&text, "wait 2.5"), Some(sentence));
        assert_eq!(expand(&text, "wait 2.5 hours."), Some(sentence));
        assert_eq!(
            expand(&format!("{}wait here.", "a ".repeat(24)), "wait"),
            None
        );
        assert_eq!(expand(&format!("{} wait.", "é".repeat(195)), "wait"), None);
        assert_eq!(expand("- [ ] Save it.", "Save it"), None);
        assert_eq!(expand("* **Save** it.", "Save it."), None);
    }
}
