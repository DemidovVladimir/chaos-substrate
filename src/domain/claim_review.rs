//! Offline evidence verification for source-backed claim candidates.
//! A passing entailment review is a human-review candidate, never a store write.

use crate::domain::hash::sha256_hex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const CLAIM_WORDS: usize = 45;
const CLAIM_CHARS: usize = 320;
const QUOTE_WORDS: usize = 25;
const QUOTE_CHARS: usize = 200;
const MAX_EVIDENCE: usize = 4;

mod coverage;
mod operation;
mod quote_context;
mod ticket;
pub use coverage::{CitationDecision, CitedPart};
pub use operation::prepare_with_operation_context;
pub use quote_context::prepare_with_quote_context;

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClaimError {
    UnanchoredQuote,
    AmbiguousQuote,
    InvalidSource,
    DuplicateBlock,
    UnknownBlock,
    ClaimBudget,
    QuoteBudget,
    TooManyEvidence,
    ClaimEvidenceMismatch,
    DuplicateEvidence,
    ReviewMismatch,
    MissingReviewer,
    InvalidTarget,
    CaptureReviewRequired,
    FieldEvidenceMismatch,
    SubjectMismatch,
    UnusedEvidence,
    DuplicateField,
    InvalidProposal,
    UncitedNumber,
    CitationReviewRequired,
    InvalidCoverage,
}

// Remove literal Markdown bold markers while retaining original byte offsets.
fn markdown_view(text: &str) -> (String, Vec<usize>) {
    let mut plain = String::new();
    let mut positions = Vec::new();
    let mut i = 0;
    while i < text.len() {
        if text[i..].starts_with("**") {
            i += 2;
            continue;
        }
        let width = text[i..].chars().next().unwrap().len_utf8();
        plain.push_str(&text[i..i + width]);
        positions.extend(i..i + width);
        i += width;
    }
    (plain, positions)
}

/// Search at every valid character boundary, including overlapping matches.
fn unique_match(text: &str, quote: &str) -> Result<Option<usize>, ClaimError> {
    if quote.trim().is_empty() {
        return Err(ClaimError::UnanchoredQuote);
    }
    let mut matches = text
        .char_indices()
        .filter_map(|(i, _)| text[i..].starts_with(quote).then_some(i));
    let first = matches.next();
    if matches.next().is_some() {
        return Err(ClaimError::AmbiguousQuote);
    }
    Ok(first)
}

/// Return the exact original byte range of a unique quote. The only repair
/// allowed is removal of literal `**` markers during matching.
pub fn locate_quote(text: &str, quote: &str) -> Result<(usize, usize), ClaimError> {
    if let Some(start) = unique_match(text, quote)? {
        return Ok((start, start + quote.len()));
    }
    let (plain, positions) = markdown_view(text);
    let needle = quote.replace("**", "");
    let start = unique_match(&plain, &needle)?.ok_or(ClaimError::UnanchoredQuote)?;
    Ok((positions[start], positions[start + needle.len() - 1] + 1))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceBlock {
    pub id: String,
    pub line: usize,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimSource {
    pub source_id: String,
    pub revision: String,
    pub locator: Option<String>,
    pub blocks: Vec<SourceBlock>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Quote {
    pub block: String,
    pub quote: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimProposal {
    pub claim: Option<String>,
    pub evidence: Vec<Quote>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClaimField {
    pub text: String,
    pub evidence_index: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructuredFact {
    pub subject: ClaimField,
    pub property: ClaimField,
    pub value: ClaimField,
    pub qualifiers: Vec<ClaimField>,
}

impl StructuredFact {
    fn fields(&self) -> impl Iterator<Item = &ClaimField> {
        [&self.subject, &self.property, &self.value]
            .into_iter()
            .chain(&self.qualifiers)
    }

    fn render(&self) -> String {
        self.fields()
            .map(|field| field.text.as_str())
            .collect::<Vec<_>>()
            .join(" — ")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StructuredProposal {
    pub fact: Option<StructuredFact>,
    pub evidence: Vec<Quote>,
    pub required_subject: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct SourceSpan {
    pub block: String,
    pub line: usize,
    pub start_byte: usize,
    pub end_byte: usize,
    pub quote: String,
    pub block_sha256: String,
}

#[derive(Debug, Serialize)]
struct VerifiedCandidate {
    source_id: String,
    revision: String,
    locator: Option<String>,
    source_sha256: String,
    claim: Option<String>,
    evidence: Vec<SourceSpan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    structure: Option<VerifiedStructure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    attribution: Option<ticket::Attribution>,
}

#[derive(Debug, Serialize)]
struct FieldSpan {
    evidence_index: usize,
    start_byte: usize,
    end_byte: usize,
}

#[derive(Debug, Serialize)]
struct VerifiedStructure {
    required_subject: Option<String>,
    fact: Option<StructuredFact>,
    // Ordered as subject, property, value, then qualifiers.
    spans: Vec<FieldSpan>,
}

#[derive(Debug, Serialize)]
pub struct PreparedClaim {
    candidate_sha256: String,
    #[serde(skip)]
    citation_coverage: Option<bool>,
    #[serde(flatten)]
    candidate: VerifiedCandidate,
}

impl PreparedClaim {
    pub fn candidate_sha256(&self) -> &str {
        &self.candidate_sha256
    }
}

fn within_budget(text: &str, chars: usize, words: usize) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= chars
        && text.split_whitespace().count() <= words
}

/// Verify source identity, evidence and the pilot's compactness budget. The
/// source may be empty for a genuine abstention. The fingerprint covers the
/// complete supplied source snapshot (including uncited blocks) and candidate.
pub fn prepare_claim(
    source: &ClaimSource,
    proposal: &ClaimProposal,
) -> Result<PreparedClaim, ClaimError> {
    prepare(source, proposal, None, None)
}

fn prepare(
    source: &ClaimSource,
    proposal: &ClaimProposal,
    target: Option<String>,
    ticket_title: Option<&str>,
) -> Result<PreparedClaim, ClaimError> {
    if source.source_id.trim().is_empty() || source.revision.trim().is_empty() {
        return Err(ClaimError::InvalidSource);
    }
    let mut blocks = BTreeMap::new();
    for block in &source.blocks {
        if block.id.trim().is_empty() || block.line == 0 {
            return Err(ClaimError::InvalidSource);
        }
        if blocks.insert(block.id.as_str(), block).is_some() {
            return Err(ClaimError::DuplicateBlock);
        }
    }
    if proposal.claim.is_none() != proposal.evidence.is_empty() {
        return Err(ClaimError::ClaimEvidenceMismatch);
    }
    if proposal
        .claim
        .as_ref()
        .is_some_and(|claim| !within_budget(claim, CLAIM_CHARS, CLAIM_WORDS))
    {
        return Err(ClaimError::ClaimBudget);
    }
    if proposal.evidence.len() > MAX_EVIDENCE {
        return Err(ClaimError::TooManyEvidence);
    }
    let mut evidence = Vec::new();
    let mut seen = BTreeSet::new();
    for quoted in &proposal.evidence {
        let block = blocks
            .get(quoted.block.as_str())
            .ok_or(ClaimError::UnknownBlock)?;
        let (start_byte, end_byte) = locate_quote(&block.text, &quoted.quote)?;
        let quote = &block.text[start_byte..end_byte];
        if !within_budget(quote, QUOTE_CHARS, QUOTE_WORDS) {
            return Err(ClaimError::QuoteBudget);
        }
        if !seen.insert((block.id.as_str(), start_byte, end_byte)) {
            return Err(ClaimError::DuplicateEvidence);
        }
        evidence.push(SourceSpan {
            block: block.id.clone(),
            line: block.line,
            start_byte,
            end_byte,
            quote: quote.to_owned(),
            block_sha256: sha256_hex(&block.text),
        });
    }
    // Apply the original compactness limit first, then bind the exact prefix
    // and remaining assertion in the same digest as the verified evidence.
    let mut claim = proposal.claim.clone();
    let attribution = match (ticket_title, &mut claim) {
        (Some(title), Some(text)) => ticket::split(source, title, text)?,
        _ => None,
    };
    // All fields have infallible JSON representations (strings, integers, lists).
    let source_sha256 =
        sha256_hex(&serde_json::to_string(source).map_err(|_| ClaimError::InvalidSource)?);
    let candidate = VerifiedCandidate {
        source_id: source.source_id.clone(),
        revision: source.revision.clone(),
        locator: source.locator.clone(),
        source_sha256,
        claim,
        evidence,
        target,
        structure: None,
        attribution,
    };
    let candidate_sha256 = candidate_digest(&candidate)?;
    Ok(PreparedClaim {
        candidate_sha256,
        citation_coverage: None,
        candidate,
    })
}

fn candidate_digest(candidate: &VerifiedCandidate) -> Result<String, ClaimError> {
    Ok(sha256_hex(
        &serde_json::to_string(candidate).map_err(|_| ClaimError::InvalidSource)?,
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewVerdict {
    Supported,
    Partial,
    Unsupported,
    CorrectAbstention,
    MissedAnswer,
}

#[derive(Debug, Deserialize)]
pub struct ReviewDecision {
    pub candidate_sha256: String,
    pub reviewer: String,
    pub verdict: ReviewVerdict,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    ReviewReady,
    Abstained,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureVerdict {
    Durable,
    MissingValue,
    Transient,
    IncompleteScope,
    Unsupported,
}

#[derive(Debug, Deserialize)]
pub struct CaptureDecision {
    pub candidate_sha256: String,
    pub reviewer: String,
    pub verdict: CaptureVerdict,
}

pub fn prepare_capture(
    source: &ClaimSource,
    proposal: &ClaimProposal,
    target: &str,
) -> Result<PreparedClaim, ClaimError> {
    prepare_capture_with_title(source, proposal, target, "")
}

/// As in `prepare_capture`, with an optional provider title from the same
/// verified revision. Never take the title from a generated proposal.
pub fn prepare_capture_with_title(
    source: &ClaimSource,
    proposal: &ClaimProposal,
    target: &str,
    source_title: &str,
) -> Result<PreparedClaim, ClaimError> {
    if target.trim().is_empty() {
        return Err(ClaimError::InvalidTarget);
    }
    let prepared = prepare(
        source,
        proposal,
        Some(target.to_owned()),
        Some(source_title),
    )?;
    coverage::check_numbers(source, &prepared)?;
    Ok(prepared)
}

/// Build the displayed claim from exact, field-specific source substrings.
/// The optional subject is supplied by the caller and must match exactly.
/// The original evidence bytes, field mapping and target all bind the review.
pub fn prepare_structured_capture(
    source: &ClaimSource,
    proposal: &StructuredProposal,
    target: &str,
) -> Result<PreparedClaim, ClaimError> {
    if proposal
        .required_subject
        .as_ref()
        .is_some_and(|subject| subject.trim().is_empty())
    {
        return Err(ClaimError::InvalidTarget);
    }
    if target.trim().is_empty() {
        return Err(ClaimError::InvalidTarget);
    }
    let mut prepared = prepare(
        source,
        &ClaimProposal {
            claim: proposal.fact.as_ref().map(StructuredFact::render),
            evidence: proposal.evidence.clone(),
        },
        Some(target.to_owned()),
        None,
    )?;
    let mut spans = Vec::new();
    let mut used_quotes = BTreeSet::new();
    let mut used_fields = BTreeSet::new();
    if let Some(fact) = &proposal.fact {
        if proposal
            .required_subject
            .as_ref()
            .is_some_and(|required| required != &fact.subject.text)
        {
            return Err(ClaimError::SubjectMismatch);
        }
        for field in fact.fields() {
            let evidence = prepared
                .candidate
                .evidence
                .get(field.evidence_index)
                .ok_or(ClaimError::FieldEvidenceMismatch)?;
            if field.text.trim() != field.text {
                return Err(ClaimError::FieldEvidenceMismatch);
            }
            let start = unique_match(&evidence.quote, &field.text)
                .map_err(|_| ClaimError::FieldEvidenceMismatch)?
                .ok_or(ClaimError::FieldEvidenceMismatch)?;
            let end = start + field.text.len();
            if !used_fields.insert(field.text.as_str()) {
                return Err(ClaimError::DuplicateField);
            }
            used_quotes.insert(field.evidence_index);
            spans.push(FieldSpan {
                evidence_index: field.evidence_index,
                start_byte: evidence.start_byte + start,
                end_byte: evidence.start_byte + end,
            });
        }
    }
    if used_quotes.len() != prepared.candidate.evidence.len() {
        return Err(ClaimError::UnusedEvidence);
    }
    prepared.candidate.structure = Some(VerifiedStructure {
        required_subject: proposal.required_subject.clone(),
        fact: proposal.fact.clone(),
        spans,
    });
    prepared.candidate_sha256 = candidate_digest(&prepared.candidate)?;
    coverage::check_numbers(source, &prepared)?;
    Ok(prepared)
}

/// Evaluate one explicitly chosen capture assessment for human review. The
/// caller supplies the semantic assessment; this function checks its binding
/// and consistency with the proposed claim, and opens no store.
pub fn review_capture_only(
    prepared: &PreparedClaim,
    capture: &CaptureDecision,
) -> Result<Disposition, ClaimError> {
    if prepared.candidate.target.is_none() {
        return Err(ClaimError::InvalidTarget);
    }
    validate_review(prepared, &capture.candidate_sha256, &capture.reviewer)?;
    Ok(
        match (prepared.candidate.claim.is_some(), capture.verdict) {
            (true, CaptureVerdict::Durable) if prepared.candidate.structure.is_none() => {
                match prepared.citation_coverage {
                    None => return Err(ClaimError::CitationReviewRequired),
                    Some(false) => Disposition::Rejected,
                    Some(true) => Disposition::ReviewReady,
                }
            }
            (true, CaptureVerdict::Durable) => Disposition::ReviewReady,
            (false, CaptureVerdict::MissingValue | CaptureVerdict::Transient) => {
                Disposition::Abstained
            }
            _ => Disposition::Rejected,
        },
    )
}

/// A durable fact needs both evidence support and a separate capture decision
/// bound to the exact source, proposed claim and requested value. A null claim
/// can correctly skip a transient answer even when the answer exists in source.
pub fn review_capture(
    prepared: &PreparedClaim,
    entailment: &ReviewDecision,
    capture: &CaptureDecision,
) -> Result<Disposition, ClaimError> {
    if prepared.candidate.target.is_none() {
        return Err(ClaimError::InvalidTarget);
    }
    validate_review(prepared, &entailment.candidate_sha256, &entailment.reviewer)?;
    let disposition = review_capture_only(prepared, capture)?;
    Ok(match (disposition, entailment.verdict, capture.verdict) {
        (Disposition::ReviewReady, ReviewVerdict::Supported, _) => Disposition::ReviewReady,
        (Disposition::Abstained, ReviewVerdict::CorrectAbstention, _)
        | (Disposition::Abstained, ReviewVerdict::MissedAnswer, CaptureVerdict::Transient) => {
            Disposition::Abstained
        }
        _ => Disposition::Rejected,
    })
}

/// A second review must identify the exact verified candidate and complete
/// source snapshot. This records its disposition; it does not authorize a write.
pub fn review_claim(
    prepared: &PreparedClaim,
    decision: &ReviewDecision,
) -> Result<Disposition, ClaimError> {
    if prepared.candidate.target.is_some() {
        return Err(ClaimError::CaptureReviewRequired);
    }
    validate_review(prepared, &decision.candidate_sha256, &decision.reviewer)?;
    Ok(
        match (prepared.candidate.claim.is_some(), decision.verdict) {
            (true, ReviewVerdict::Supported) => Disposition::ReviewReady,
            (false, ReviewVerdict::CorrectAbstention) => Disposition::Abstained,
            _ => Disposition::Rejected,
        },
    )
}

fn validate_review(
    prepared: &PreparedClaim,
    candidate_sha256: &str,
    reviewer: &str,
) -> Result<(), ClaimError> {
    if candidate_sha256 != prepared.candidate_sha256 {
        return Err(ClaimError::ReviewMismatch);
    }
    if reviewer.trim().is_empty() {
        return Err(ClaimError::MissingReviewer);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_ambiguous_exact_and_overlapping_markdown_matches() {
        assert_eq!(
            locate_quote("same same", "same"),
            Err(ClaimError::AmbiguousQuote)
        );
        assert_eq!(
            locate_quote("a**a**a", "aa"),
            Err(ClaimError::AmbiguousQuote)
        );
    }

    #[test]
    fn recovers_unicode_quote_as_exact_source_bytes_without_changing_dates() {
        let text = "实验 **批准** 七天，12月21日";
        let (start, end) = locate_quote(text, "批准 七天").unwrap();
        assert_eq!(&text[start..end], "批准** 七天");
        assert_eq!(
            locate_quote(text, "批准 七天，12月22日"),
            Err(ClaimError::UnanchoredQuote)
        );
    }

    fn source() -> ClaimSource {
        ClaimSource {
            source_id: "issue-uuid".into(),
            revision: "2026-12-21".into(),
            locator: Some("issue:42".into()),
            blocks: vec![
                SourceBlock {
                    id: "L1.1".into(),
                    line: 1,
                    text: "Approved **Cedar** limit: 20 items.".into(),
                },
                SourceBlock {
                    id: "L2.1".into(),
                    line: 2,
                    text: "Earlier draft: 50 items.".into(),
                },
            ],
        }
    }
    fn proposal() -> ClaimProposal {
        ClaimProposal {
            claim: Some("Cedar's approved limit is 20 items.".into()),
            evidence: vec![Quote {
                block: "L1.1".into(),
                quote: "Cedar limit: 20 items.".into(),
            }],
        }
    }

    #[test]
    fn context_never_repairs_invalid_input_or_combines_distinct_quotes() {
        let mut src = source();
        let mut p = proposal();
        src.blocks[0].text = "Cedar limit: 20 items. Previous limit: 30 items.".into();
        let prepare = |p: &ClaimProposal| prepare_with_quote_context(&src, p, "Limit?", "");
        p.claim = Some("Cedar permits 30 items.".into());
        assert!(prepare(&p).is_err());
        p.evidence.push(Quote {
            block: "L1.1".into(),
            quote: "Previous limit: 30 items.".into(),
        });
        let original = prepare_capture_with_title(&src, &p, "Limit?", "").unwrap();
        assert_eq!(
            prepare(&p).unwrap().candidate_sha256(),
            original.candidate_sha256()
        );
        p.claim = None;
        p.evidence.clear();
        assert!(prepare(&p).unwrap().candidate.evidence.is_empty());
    }

    #[test]
    fn operation_context_is_local_unique_and_optional() {
        let mut src = source();
        let mut p = proposal();
        p.claim = Some("startJob at JOB_READY requires consent.".into());
        p.evidence[0].quote = "Require consent.".into();
        src.blocks[0].text = "　- startJob at JOB_READY: Require consent.".into();
        let prepare =
            |s: &ClaimSource, p: &ClaimProposal| prepare_with_operation_context(s, p, "Rule?", "");
        let unchanged = |s: &ClaimSource, p: &ClaimProposal| {
            let before = prepare_capture_with_title(s, p, "Rule?", "").unwrap();
            assert_eq!(
                prepare(s, p).unwrap().candidate_sha256(),
                before.candidate_sha256()
            );
        };
        let result = prepare(&src, &p).unwrap();
        let extra = &result.candidate.evidence[1];
        assert_eq!(extra.start_byte, "　- ".len());
        assert_eq!(extra.quote, "startJob at JOB_READY:");
        src.blocks[1].text = "startJob at JOB_READY: Other rule.".into();
        unchanged(&src, &p);
        src.blocks[1].text = "Other rule.".into();
        for label in [
            "restartJob at JOB_READY:",
            "startJob at JOB_READ:",
            "startJob at JOB_READY_NOW:",
            "startJob after JOB_READY:",
            "startJob at JOB_READY:extra",
            "Do not startJob at JOB_READY:",
        ] {
            src.blocks[0].text = format!("{label} Require consent.");
            unchanged(&src, &p);
        }
        src.blocks[0].text = "startJob at JOB_READY:".into();
        p.evidence[0].block = "L2.1".into();
        src.blocks[1].text = "Require consent.".into();
        unchanged(&src, &p);
        src.blocks[1].text = "At JOB_READY require consent.".into();
        p.evidence[0].quote.clone_from(&src.blocks[1].text);
        src.blocks[1].line = 4;
        unchanged(&src, &p);
        src.blocks[1].line = 2;
        src.blocks[0].text.push_str(" Different rule.");
        unchanged(&src, &p);
    }

    #[test]
    fn operation_context_preserves_validation_budgets_and_abstentions() {
        let mut src = source();
        src.blocks[0].text = "startJob in JOB_READY: Read, check, sign, submit.".into();
        let mut p = proposal();
        p.claim = Some("startJob in JOB_READY requires signing.".into());
        let prepare = |p: &ClaimProposal| prepare_with_operation_context(&src, p, "Rule?", "");
        assert!(prepare(&p).is_err());
        p.evidence[0].quote.clone_from(&src.blocks[0].text);
        assert_eq!(prepare(&p).unwrap().candidate.evidence.len(), 1);
        p.evidence = ["Read", "check", "sign", "submit"]
            .into_iter()
            .map(|q| Quote {
                block: "L1.1".into(),
                quote: q.into(),
            })
            .collect();
        assert_eq!(prepare(&p).unwrap().candidate.evidence.len(), MAX_EVIDENCE);
        p.evidence.truncate(1);
        p.claim = Some("startJob in JOB_READY requires 99 signatures.".into());
        assert!(prepare(&p).is_err());
        p.claim = None;
        p.evidence.clear();
        assert!(prepare(&p).unwrap().candidate.evidence.is_empty());
    }

    #[test]
    fn verified_issue_attribution_is_separate_from_the_supported_claim() {
        let mut doc = source();
        doc.locator = Some("https://linear.app/forest/issue/TREE-42/limit".into());
        let mut claim = proposal();
        claim.claim = Some("TREE-42: Cedar permits 20 items.".into());
        let prepared = prepare_capture(&doc, &claim, "Cedar limit").unwrap();
        assert_eq!(
            prepared.candidate.claim.as_deref(),
            Some("Cedar permits 20 items.")
        );
        let review = CitationDecision {
            candidate_sha256: prepared.candidate_sha256().into(),
            reviewer: "Quote reviewer".into(),
            parts: vec![CitedPart {
                text: "Cedar permits 20 items.".into(),
                evidence_indices: vec![0],
            }],
        };
        assert!(prepared.with_citation_review(&review).is_ok());
        claim.claim = Some("TREE-42: Cedar permits 42 items.".into());
        assert_eq!(
            prepare_capture(&doc, &claim, "Cedar limit").unwrap_err(),
            ClaimError::UncitedNumber
        );
        claim.claim = Some("Cedar permits 20 items.".into());
        let bare = prepare_capture(&doc, &claim, "Cedar limit").unwrap();
        assert_eq!(
            bare.with_citation_review(&review).unwrap_err(),
            ClaimError::ReviewMismatch
        );
    }

    #[test]
    fn title_attribution_requires_the_exact_leading_label_and_binds_the_title() {
        let mut doc = source();
        doc.locator = Some("https://linear.app/forest/issue/TREE-42/cedar".into());
        let mut claim = proposal();
        claim.claim = Some("[GROW-3b] Cedar permits 20 items.".into());
        let prepare = |title| prepare_capture_with_title(&doc, &claim, "Cedar limit", title);
        let first = prepare("[Ops] GROW-3b: Cedar limit").unwrap();
        assert_eq!(
            first.candidate.claim.as_deref(),
            Some("Cedar permits 20 items.")
        );
        let next = prepare("[Ops] GROW-3b: New title").unwrap();
        assert_ne!(first.candidate_sha256(), next.candidate_sha256());
        for title in [
            "",
            "Refs GROW-3b: Cedar",
            "GROW-3: Cedar",
            "GROW-3bc: Cedar",
        ] {
            assert_eq!(prepare(title).unwrap_err(), ClaimError::UncitedNumber);
        }
        claim.claim = Some("TREE-42: ".into());
        assert!(prepare_capture(&doc, &claim, "Cedar limit").is_err());
    }

    #[test]
    fn attribution_cannot_come_from_a_slug_query_or_different_issue() {
        let mut doc = source();
        let mut claim = proposal();
        claim.claim = Some("TREE-42: Cedar permits 20 items.".into());
        for url in [
            "https://linear.app/forest/issue/TREE-7/TREE-42",
            "https://linear.app/forest/issue/TREE-42/../TREE-7",
            "https://linear.app/forest/issue/TREE-7?ref=TREE-42",
            "https://linear.app.example/forest/issue/TREE-42",
            "https://linear.app/forest/issue/TREE-420",
        ] {
            doc.locator = Some(url.into());
            assert_eq!(
                prepare_capture(&doc, &claim, "Cedar limit").unwrap_err(),
                ClaimError::UncitedNumber
            );
        }
    }

    #[test]
    fn an_issue_reference_cannot_supply_a_negative_quantity() {
        let mut doc = source();
        doc.blocks[0].text = "See TREE-42 for the minimum temperature.".into();
        let mut claim = proposal();
        claim.claim = Some("The minimum is -42 degrees.".into());
        claim.evidence[0].quote = doc.blocks[0].text.clone();
        assert_eq!(
            prepare_capture(&doc, &claim, "Minimum").unwrap_err(),
            ClaimError::UncitedNumber
        );
    }

    #[test]
    fn capture_requires_the_whole_number_inside_a_quote() {
        for (number, source_text, quote) in [
            ("50", "20 items", "20 items"),
            ("20", "120 items", "20 items"),
            ("20", "20.5 items", "20"),
            ("20", "-20 items", "20 items"),
            ("20", "20% of items", "20"),
            ("50,000", "50 items", "50 items"),
            ("20", "20.5 items", "20.5 items"),
            ("20", "20% of items", "20% of items"),
        ] {
            let mut doc = source();
            doc.blocks[0].text = source_text.into();
            let mut claim = proposal();
            claim.claim = Some(format!("Cedar permits {number} items."));
            claim.evidence[0].quote = quote.into();
            assert!(prepare_claim(&doc, &claim).is_ok());
            let result = prepare_capture(&doc, &claim, "Cedar limit");
            assert!(result.is_err(), "{number} from {quote} in {source_text}");
        }
    }

    #[test]
    fn an_uncited_condition_cannot_pass_on_a_full_source_verdict_alone() {
        let mut claim = proposal();
        claim.claim = Some("Cedar allows 20 items only after a supervisor signs.".into());
        let mut doc = source();
        doc.blocks[1].text = "Only after a supervisor signs.".into();
        let prepared = prepare_capture(&doc, &claim, "Cedar limit").unwrap();
        let capture = CaptureDecision {
            candidate_sha256: prepared.candidate_sha256().into(),
            reviewer: "Full source".into(),
            verdict: CaptureVerdict::Durable,
        };
        let review = ReviewDecision {
            candidate_sha256: prepared.candidate_sha256().into(),
            reviewer: "Entailment".into(),
            verdict: ReviewVerdict::Supported,
        };
        for result in [
            review_capture_only(&prepared, &capture),
            review_capture(&prepared, &review, &capture),
        ] {
            assert_ne!(result, Ok(Disposition::ReviewReady));
        }
    }

    #[test]
    fn review_is_bound_to_exact_source_snapshot_and_candidate() {
        let mut doc = source();
        let mut claim = proposal();
        let prepared = prepare_claim(&doc, &claim).unwrap();
        let review = ReviewDecision {
            candidate_sha256: prepared.candidate_sha256.clone(),
            reviewer: "Independent review".into(),
            verdict: ReviewVerdict::Supported,
        };
        assert_eq!(
            review_claim(&prepared, &review),
            Ok(Disposition::ReviewReady)
        );
        assert_eq!(
            prepared.candidate.evidence[0].quote,
            "Cedar** limit: 20 items."
        );
        doc.blocks[1].text = "Revised later: 10 items.".into();
        assert_eq!(
            review_claim(&prepare_claim(&doc, &claim).unwrap(), &review),
            Err(ClaimError::ReviewMismatch)
        );
        doc = source();
        claim.claim = Some("Cedar's approved limit is 50 items.".into());
        assert_eq!(
            review_claim(&prepare_claim(&doc, &claim).unwrap(), &review),
            Err(ClaimError::ReviewMismatch)
        );
        claim = proposal();
        doc.revision = "2026-12-22".into();
        assert_eq!(
            review_claim(&prepare_claim(&doc, &claim).unwrap(), &review),
            Err(ClaimError::ReviewMismatch)
        );
    }

    #[test]
    fn rejects_missing_duplicate_and_over_budget_evidence() {
        let doc = source();
        let mut claim = proposal();
        claim.evidence.clear();
        assert_eq!(
            prepare_claim(&doc, &claim).unwrap_err(),
            ClaimError::ClaimEvidenceMismatch
        );
        claim = proposal();
        claim.evidence.push(claim.evidence[0].clone());
        assert_eq!(
            prepare_claim(&doc, &claim).unwrap_err(),
            ClaimError::DuplicateEvidence
        );
        claim = proposal();
        claim.claim = Some("word ".repeat(46));
        assert_eq!(
            prepare_claim(&doc, &claim).unwrap_err(),
            ClaimError::ClaimBudget
        );
        claim = proposal();
        claim.evidence[0].quote = "Cedar limit: 21 items.".into();
        assert_eq!(
            prepare_claim(&doc, &claim).unwrap_err(),
            ClaimError::UnanchoredQuote
        );
    }

    #[test]
    fn review_never_promotes_an_abstention_or_rejected_claim() {
        let doc = source();
        let prepared = prepare_claim(&doc, &proposal()).unwrap();
        for verdict in [
            ReviewVerdict::Partial,
            ReviewVerdict::Unsupported,
            ReviewVerdict::CorrectAbstention,
            ReviewVerdict::MissedAnswer,
        ] {
            let review = ReviewDecision {
                candidate_sha256: prepared.candidate_sha256.clone(),
                reviewer: "Reviewer".into(),
                verdict,
            };
            assert_eq!(review_claim(&prepared, &review), Ok(Disposition::Rejected));
        }
        let abstained = prepare_claim(
            &doc,
            &ClaimProposal {
                claim: None,
                evidence: vec![],
            },
        )
        .unwrap();
        let review = ReviewDecision {
            candidate_sha256: abstained.candidate_sha256.clone(),
            reviewer: "Reviewer".into(),
            verdict: ReviewVerdict::CorrectAbstention,
        };
        assert_eq!(
            review_claim(&abstained, &review),
            Ok(Disposition::Abstained)
        );
    }

    #[test]
    fn capture_review_rejects_a_supported_but_non_durable_or_incomplete_claim() {
        let prepared = prepare_capture(&source(), &proposal(), "Cedar's approved limit").unwrap();
        let entailment = ReviewDecision {
            candidate_sha256: prepared.candidate_sha256().into(),
            reviewer: "Entailment reviewer".into(),
            verdict: ReviewVerdict::Supported,
        };
        for verdict in [
            CaptureVerdict::MissingValue,
            CaptureVerdict::Transient,
            CaptureVerdict::IncompleteScope,
            CaptureVerdict::Unsupported,
        ] {
            let capture = CaptureDecision {
                candidate_sha256: prepared.candidate_sha256().into(),
                reviewer: "Capture reviewer".into(),
                verdict,
            };
            assert_eq!(
                review_capture(&prepared, &entailment, &capture),
                Ok(Disposition::Rejected)
            );
        }
    }

    #[test]
    fn capture_review_binds_abstention_to_the_requested_value() {
        let abstention = ClaimProposal {
            claim: None,
            evidence: vec![],
        };
        let prior =
            prepare_capture(&source(), &abstention, "Cedar's approved effective date").unwrap();
        let current =
            prepare_capture(&source(), &abstention, "Cedar's approved item limit").unwrap();
        let entailment = ReviewDecision {
            candidate_sha256: prior.candidate_sha256().into(),
            reviewer: "Entailment reviewer".into(),
            verdict: ReviewVerdict::CorrectAbstention,
        };
        let capture = CaptureDecision {
            candidate_sha256: prior.candidate_sha256().into(),
            reviewer: "Capture reviewer".into(),
            verdict: CaptureVerdict::MissingValue,
        };
        assert_eq!(
            review_capture(&prior, &entailment, &capture),
            Ok(Disposition::Abstained)
        );
        assert_eq!(
            review_capture(&current, &entailment, &capture),
            Err(ClaimError::ReviewMismatch)
        );
    }

    #[test]
    fn targeted_candidates_require_both_bound_reviews() {
        let doc = source();
        let claim = fully_cited_proposal();
        let prepared = reviewed(&doc, &claim);
        let mut entailment = ReviewDecision {
            candidate_sha256: prepared.candidate_sha256().into(),
            reviewer: "Entailment reviewer".into(),
            verdict: ReviewVerdict::Supported,
        };
        let mut capture = CaptureDecision {
            candidate_sha256: prepared.candidate_sha256().into(),
            reviewer: "Capture reviewer".into(),
            verdict: CaptureVerdict::Durable,
        };
        assert_eq!(
            review_capture(&prepared, &entailment, &capture),
            Ok(Disposition::ReviewReady)
        );
        assert_eq!(
            review_claim(&prepared, &entailment),
            Err(ClaimError::CaptureReviewRequired)
        );
        entailment.verdict = ReviewVerdict::Partial;
        assert_eq!(
            review_capture(&prepared, &entailment, &capture),
            Ok(Disposition::Rejected)
        );
        entailment.verdict = ReviewVerdict::Supported;
        capture.reviewer.clear();
        assert_eq!(
            review_capture(&prepared, &entailment, &capture),
            Err(ClaimError::MissingReviewer)
        );
        capture.reviewer = "Capture reviewer".into();
        capture.candidate_sha256 = "different".into();
        assert_eq!(
            review_capture(&prepared, &entailment, &capture),
            Err(ClaimError::ReviewMismatch)
        );
        let unscoped = prepare_claim(&doc, &claim).unwrap();
        assert_eq!(
            review_capture(&unscoped, &entailment, &capture),
            Err(ClaimError::InvalidTarget)
        );
        assert_eq!(
            prepare_capture(&doc, &claim, " ").unwrap_err(),
            ClaimError::InvalidTarget
        );
        assert!(serde_json::to_value(unscoped)
            .unwrap()
            .get("target")
            .is_none());
    }

    #[test]
    fn a_transient_answer_can_be_a_correct_capture_abstention() {
        let prepared = prepare_capture(
            &source(),
            &ClaimProposal {
                claim: None,
                evidence: vec![],
            },
            "Today's progress",
        )
        .unwrap();
        let entailment = ReviewDecision {
            candidate_sha256: prepared.candidate_sha256().into(),
            reviewer: "Entailment reviewer".into(),
            verdict: ReviewVerdict::MissedAnswer,
        };
        let mut capture = CaptureDecision {
            candidate_sha256: prepared.candidate_sha256().into(),
            reviewer: "Capture reviewer".into(),
            verdict: CaptureVerdict::Transient,
        };
        assert_eq!(
            review_capture(&prepared, &entailment, &capture),
            Ok(Disposition::Abstained)
        );
        capture.verdict = CaptureVerdict::MissingValue;
        assert_eq!(
            review_capture(&prepared, &entailment, &capture),
            Ok(Disposition::Rejected)
        );
        capture.verdict = CaptureVerdict::Durable;
        assert_eq!(
            review_capture(&prepared, &entailment, &capture),
            Ok(Disposition::Rejected)
        );
    }

    #[test]
    fn single_capture_review_checks_target_and_exact_decision_binding() {
        let doc = source();
        let claim = fully_cited_proposal();
        let prepared = reviewed(&doc, &claim);
        let mut capture = CaptureDecision {
            candidate_sha256: prepared.candidate_sha256().into(),
            reviewer: "Single capture reviewer".into(),
            verdict: CaptureVerdict::Durable,
        };
        assert_eq!(
            review_capture_only(&prepared, &capture),
            Ok(Disposition::ReviewReady)
        );
        let other = prepare_capture(&doc, &claim, "Cedar's current effective date").unwrap();
        assert_eq!(
            review_capture_only(&other, &capture),
            Err(ClaimError::ReviewMismatch)
        );
        let unscoped = prepare_claim(&doc, &claim).unwrap();
        assert_eq!(
            review_capture_only(&unscoped, &capture),
            Err(ClaimError::InvalidTarget)
        );
        capture.reviewer.clear();
        assert_eq!(
            review_capture_only(&prepared, &capture),
            Err(ClaimError::MissingReviewer)
        );
    }

    #[test]
    fn single_capture_review_rejects_non_durable_claims_and_inconsistent_abstentions() {
        let doc = source();
        let prepared = prepare_capture(&doc, &proposal(), "Cedar's approved item limit").unwrap();
        for verdict in [
            CaptureVerdict::MissingValue,
            CaptureVerdict::Transient,
            CaptureVerdict::IncompleteScope,
            CaptureVerdict::Unsupported,
        ] {
            let capture = CaptureDecision {
                candidate_sha256: prepared.candidate_sha256().into(),
                reviewer: "Single capture reviewer".into(),
                verdict,
            };
            assert_eq!(
                review_capture_only(&prepared, &capture),
                Ok(Disposition::Rejected)
            );
        }
        let prepared = prepare_capture(
            &doc,
            &ClaimProposal {
                claim: None,
                evidence: vec![],
            },
            "Cedar's approved effective date",
        )
        .unwrap();
        let mut capture = CaptureDecision {
            candidate_sha256: prepared.candidate_sha256().into(),
            reviewer: "Single capture reviewer".into(),
            verdict: CaptureVerdict::MissingValue,
        };
        assert_eq!(
            review_capture_only(&prepared, &capture),
            Ok(Disposition::Abstained)
        );
        capture.verdict = CaptureVerdict::Transient;
        assert_eq!(
            review_capture_only(&prepared, &capture),
            Ok(Disposition::Abstained)
        );
        capture.verdict = CaptureVerdict::Durable;
        assert_eq!(
            review_capture_only(&prepared, &capture),
            Ok(Disposition::Rejected)
        );
    }

    #[test]
    fn coverage_is_bound_complete_and_checks_numbers_in_the_assigned_quotes() {
        let mut doc = source();
        doc.blocks[1].text = "Only after 3 days.".into();
        let mut claim = fully_cited_proposal();
        claim.claim = Some("Cedar allows 20 items only after 3 days.".into());
        claim.evidence.push(Quote {
            block: "L2.1".into(),
            quote: doc.blocks[1].text.clone(),
        });
        let prepare = || prepare_capture(&doc, &claim, "Cedar limit").unwrap();
        let decision = CitationDecision {
            candidate_sha256: prepare().candidate_sha256().into(),
            reviewer: "Quote reviewer".into(),
            parts: vec![
                CitedPart {
                    text: "Cedar allows 20 items".into(),
                    evidence_indices: vec![0],
                },
                CitedPart {
                    text: "only after 3 days.".into(),
                    evidence_indices: vec![1],
                },
            ],
        };
        let capture = CaptureDecision {
            candidate_sha256: decision.candidate_sha256.clone(),
            reviewer: "Full source".into(),
            verdict: CaptureVerdict::Durable,
        };
        let assess = |review: &CitationDecision| {
            review_capture_only(&prepare().with_citation_review(review)?, &capture)
        };
        assert_eq!(assess(&decision), Ok(Disposition::ReviewReady));
        let mut bad = decision.clone();
        bad.parts[1].evidence_indices = vec![0];
        assert_eq!(assess(&bad), Err(ClaimError::UncitedNumber));
        for indices in [vec![], vec![2], vec![1, 1], vec![1, 0]] {
            bad.parts[1].evidence_indices = indices;
            assert_eq!(assess(&bad), Err(ClaimError::InvalidCoverage));
        }
        bad.parts.pop();
        assert_eq!(assess(&bad), Err(ClaimError::InvalidCoverage));
        bad.parts.clear();
        assert_eq!(assess(&bad), Ok(Disposition::Rejected));
        let mut bad = decision.clone();
        bad.parts.swap(0, 1);
        assert_eq!(assess(&bad), Err(ClaimError::InvalidCoverage));
        bad.reviewer.clear();
        assert_eq!(assess(&bad), Err(ClaimError::MissingReviewer));
        let changed = prepare_capture(&doc, &claim, "Changed target").unwrap();
        assert_eq!(
            changed.with_citation_review(&decision).unwrap_err(),
            ClaimError::ReviewMismatch
        );
        doc.revision.push('x');
        let changed = prepare_capture(&doc, &claim, "Cedar limit").unwrap();
        assert_eq!(
            changed.with_citation_review(&decision).unwrap_err(),
            ClaimError::ReviewMismatch
        );
    }

    fn fully_cited_proposal() -> ClaimProposal {
        let mut claim = proposal();
        claim.evidence[0].quote = "Approved **Cedar** limit: 20 items.".into();
        claim
    }

    fn reviewed(doc: &ClaimSource, claim: &ClaimProposal) -> PreparedClaim {
        let prepared = prepare_capture(doc, claim, "Cedar's approved item limit").unwrap();
        let decision = CitationDecision {
            candidate_sha256: prepared.candidate_sha256().into(),
            reviewer: "Quote reviewer".into(),
            parts: vec![CitedPart {
                text: claim.claim.clone().unwrap(),
                evidence_indices: vec![0],
            }],
        };
        prepared.with_citation_review(&decision).unwrap()
    }

    fn structured_proposal() -> StructuredProposal {
        let field = |text: &str| ClaimField {
            text: text.into(),
            evidence_index: 0,
        };
        StructuredProposal {
            fact: Some(StructuredFact {
                subject: field("Cedar"),
                property: field("limit"),
                value: field("20 items"),
                qualifiers: vec![field("Approved")],
            }),
            evidence: vec![Quote {
                block: "L1.1".into(),
                quote: "Approved **Cedar** limit: 20 items.".into(),
            }],
            required_subject: Some("Cedar".into()),
        }
    }

    #[test]
    fn structured_fields_require_their_own_cited_evidence() {
        let doc = source();
        let mut proposal = structured_proposal();
        assert!(prepare_structured_capture(&doc, &proposal, "Cedar approved limit").is_ok());
        proposal.fact.as_mut().unwrap().value.text = "50 items".into();
        assert_eq!(
            prepare_structured_capture(&doc, &proposal, "Cedar approved limit").unwrap_err(),
            ClaimError::FieldEvidenceMismatch
        );
        proposal = structured_proposal();
        proposal.fact.as_mut().unwrap().value.evidence_index = 9;
        assert_eq!(
            prepare_structured_capture(&doc, &proposal, "Cedar approved limit").unwrap_err(),
            ClaimError::FieldEvidenceMismatch
        );
    }

    #[test]
    fn structured_subject_is_bound_to_the_requested_entity_and_all_evidence_is_used() {
        let doc = source();
        let mut proposal = structured_proposal();
        proposal.fact.as_mut().unwrap().subject.text = "Approved".into();
        assert_eq!(
            prepare_structured_capture(&doc, &proposal, "Cedar approved limit").unwrap_err(),
            ClaimError::SubjectMismatch
        );
        proposal = structured_proposal();
        proposal.evidence.push(Quote {
            block: "L2.1".into(),
            quote: "Earlier draft: 50 items.".into(),
        });
        assert_eq!(
            prepare_structured_capture(&doc, &proposal, "Cedar approved limit").unwrap_err(),
            ClaimError::UnusedEvidence
        );
    }

    #[test]
    fn structured_target_and_field_assignment_are_part_of_review_identity() {
        let doc = source();
        let mut proposal = structured_proposal();
        let a = prepare_structured_capture(&doc, &proposal, "Cedar approved limit").unwrap();
        proposal.required_subject = None;
        let b = prepare_structured_capture(&doc, &proposal, "Cedar approved limit").unwrap();
        assert_ne!(a.candidate_sha256(), b.candidate_sha256());
        let mut blank = StructuredProposal {
            fact: None,
            evidence: vec![],
            required_subject: Some("Cedar".into()),
        };
        let a = prepare_structured_capture(&doc, &blank, "Approved current value").unwrap();
        blank.required_subject = Some("Oak".into());
        let b = prepare_structured_capture(&doc, &blank, "Approved current value").unwrap();
        assert_ne!(a.candidate_sha256(), b.candidate_sha256());
    }

    #[test]
    fn structured_spans_preserve_exact_field_bytes_and_reject_duplicate_fields() {
        let doc = source();
        let mut proposal = structured_proposal();
        let prepared = prepare_structured_capture(&doc, &proposal, "Cedar approved limit").unwrap();
        let structure = prepared.candidate.structure.as_ref().unwrap();
        for (field, span) in proposal
            .fact
            .as_ref()
            .unwrap()
            .fields()
            .zip(&structure.spans)
        {
            assert_eq!(
                &doc.blocks[0].text[span.start_byte..span.end_byte],
                field.text
            );
        }
        proposal.fact.as_mut().unwrap().property.text = "Cedar limit".into();
        assert_eq!(
            prepare_structured_capture(&doc, &proposal, "Cedar approved limit").unwrap_err(),
            ClaimError::FieldEvidenceMismatch
        );
        proposal = structured_proposal();
        proposal.fact.as_mut().unwrap().property.text = "Cedar".into();
        assert_eq!(
            prepare_structured_capture(&doc, &proposal, "Cedar approved limit").unwrap_err(),
            ClaimError::DuplicateField
        );
    }

    #[test]
    fn assigning_the_same_fields_to_different_source_spans_requires_a_new_review() {
        let mut doc = source();
        doc.blocks[1].text = "Prior record: Cedar limit, pending.".into();
        let mut proposal = structured_proposal();
        proposal.evidence.push(Quote {
            block: "L2.1".into(),
            quote: "Prior record: Cedar limit, pending.".into(),
        });
        proposal.fact.as_mut().unwrap().property.evidence_index = 1;
        let a = prepare_structured_capture(&doc, &proposal, "Cedar approved limit").unwrap();
        proposal.fact.as_mut().unwrap().property.evidence_index = 0;
        proposal.fact.as_mut().unwrap().subject.evidence_index = 1;
        let b = prepare_structured_capture(&doc, &proposal, "Cedar approved limit").unwrap();
        assert_eq!(a.candidate.claim, b.candidate.claim);
        let capture = CaptureDecision {
            candidate_sha256: a.candidate_sha256().into(),
            reviewer: "Integrated reviewer".into(),
            verdict: CaptureVerdict::Durable,
        };
        assert_eq!(
            review_capture_only(&b, &capture),
            Err(ClaimError::ReviewMismatch)
        );
    }
}
