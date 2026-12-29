//! Coverage for target-bound prose. A reviewer judges meaning from the quotes
//! alone. Rust checks the binding, complete partition and numerical literals.
use super::{validate_review, ClaimError, ClaimSource, PreparedClaim};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CitedPart {
    pub text: String,
    pub evidence_indices: Vec<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CitationDecision {
    pub candidate_sha256: String,
    pub reviewer: String,
    /// Empty if any assertion lacks support. Otherwise partition the entire claim.
    pub parts: Vec<CitedPart>,
}

impl PreparedClaim {
    pub fn with_citation_review(mut self, review: &CitationDecision) -> Result<Self, ClaimError> {
        validate_review(&self, &review.candidate_sha256, &review.reviewer)?;
        let candidate = &self.candidate;
        if candidate.target.is_none() || candidate.structure.is_some() {
            return Err(ClaimError::InvalidProposal);
        }
        let claim = candidate
            .claim
            .as_deref()
            .ok_or(ClaimError::InvalidProposal)?;
        let mut rest = claim.trim();
        for part in &review.parts {
            if part.text.is_empty() || part.text.trim() != part.text {
                return Err(ClaimError::InvalidCoverage);
            }
            rest = rest
                .strip_prefix(&part.text)
                .ok_or(ClaimError::InvalidCoverage)?;
            if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
                return Err(ClaimError::InvalidCoverage);
            }
            rest = rest.trim_start();
            let indices = &part.evidence_indices;
            if indices.is_empty()
                || indices.windows(2).any(|w| w[0] >= w[1])
                || indices.iter().any(|&i| i >= candidate.evidence.len())
            {
                return Err(ClaimError::InvalidCoverage);
            }
            for (_, literal) in numbers(&part.text) {
                if !indices
                    .iter()
                    .any(|&i| numbers(&candidate.evidence[i].quote).any(|(_, n)| n == literal))
                {
                    return Err(ClaimError::UncitedNumber);
                }
            }
        }
        if !review.parts.is_empty() && !rest.is_empty() {
            return Err(ClaimError::InvalidCoverage);
        }
        self.citation_coverage = Some(!review.parts.is_empty());
        Ok(self)
    }
}

// Compare literals, never floating point approximations. Keep punctuation
// between digits (dates, ranges, decimal/group separators), signs and percent.
fn numbers(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut chars = text.char_indices().peekable();
    std::iter::from_fn(move || {
        let (mut start, _) = chars.find(|(_, c)| c.is_numeric())?;
        if let Some((i, '+' | '-' | '−' | '.')) = text[..start].char_indices().next_back() {
            start = i;
        }
        while let Some(&(i, c)) = chars.peek() {
            let exponent = matches!(c, 'e' | 'E')
                && text[i + 1..]
                    .trim_start_matches(['+', '-'])
                    .starts_with(char::is_numeric);
            if exponent {
                chars.next();
                chars.next_if(|(_, c)| matches!(c, '+' | '-'));
            } else if c.is_numeric()
                || (matches!(c, '.' | ',' | ':' | '/' | '-' | '–' | '_' | '٫' | '٬' | ' ')
                    && text[i + c.len_utf8()..].starts_with(char::is_numeric))
            {
                chars.next();
            } else {
                if matches!(c, '%' | '％' | '‰') {
                    chars.next();
                }
                break;
            }
        }
        // Keep a hyphenated reference intact on both sides of comparison.
        // Its suffix alone cannot support a signed amount, or vice versa.
        if text[start..].starts_with('-') {
            let stem = text[..start]
                .rsplit(|c: char| !c.is_alphanumeric())
                .next()
                .unwrap_or("");
            if stem.starts_with(char::is_alphabetic) {
                start -= stem.len();
                while chars.next_if(|(_, c)| c.is_alphanumeric()).is_some() {}
            }
        }
        let end = chars.peek().map_or(text.len(), |&(i, _)| i);
        Some((start, &text[start..end]))
    })
}

pub(super) fn check_numbers(
    source: &ClaimSource,
    prepared: &PreparedClaim,
) -> Result<(), ClaimError> {
    let Some(claim) = prepared.candidate.claim.as_deref() else {
        return Ok(());
    };
    for span in &prepared.candidate.evidence {
        let block = source
            .blocks
            .iter()
            .find(|b| b.id == span.block)
            .ok_or(ClaimError::UnknownBlock)?;
        // A quote of "20" cut out of "120" or "20.5" is an exact substring
        // but cannot be used as independent evidence for 20.
        if numbers(&block.text).any(|(start, n)| {
            let end = start + n.len();
            (start < span.start_byte && span.start_byte < end)
                || (start < span.end_byte && span.end_byte < end)
        }) {
            return Err(ClaimError::UncitedNumber);
        }
    }
    for (_, literal) in numbers(claim) {
        if !prepared
            .candidate
            .evidence
            .iter()
            .any(|span| numbers(&span.quote).any(|(_, n)| n == literal))
        {
            return Err(ClaimError::UncitedNumber);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_numeric_spelling_and_utf8_offsets() {
        let text = "価格 12.50%, −3.2e-4, 2026-12-25, 50,000; ２–６ and ١٢٫٥";
        let mut values = Vec::new();
        for (start, n) in numbers(text) {
            assert_eq!(&text[start..start + n.len()], n);
            values.push(n);
        }
        assert_eq!(
            values,
            ["12.50%", "−3.2e-4", "2026-12-25", "50,000", "２–６", "١٢٫٥"]
        );
    }
}
