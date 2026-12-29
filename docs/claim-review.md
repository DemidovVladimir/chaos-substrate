# Source-backed claim review

The offline `domain::claim_review` module validates compact candidate claims before human review. It uses the source UUID, revision and locator supplied by the collector, plus the full normalized source snapshot. The example performs no network requests, opens no Relate store and writes no facts. A provider-specific collector must establish the source identity and authoritative revision before calling this module.

## Evidence and disposition

- A candidate contains one short claim (at most 320 Unicode characters and 45 whitespace-delimited words) and one to four source quotations (each at most 200 characters and 25 words). An abstention has a null claim and an empty evidence list.
- Each quote identifies a numbered source block. Exact unique matching takes precedence. If required, matching may remove literal Markdown `**` markers. Repeated or overlapping matches are ambiguous and rejected. The returned quotation and UTF-8 byte offsets always refer to original normalized source bytes, with a SHA-256 digest of that block.
- The candidate digest binds the claim, verified spans, complete source snapshot including uncited blocks, source identity, revision and locator. A review from a different candidate or source revision fails validation.
- A supported non-null candidate receives `review_ready`. A null candidate with `correct_abstention` receives `abstained`. Partial, unsupported and inconsistent review outcomes receive `rejected`. The caller must independently establish reviewer identity and entailment. The module checks a supplied verdict and digest, and does not authenticate a reviewer or determine semantic entailment.

Structured fields from Git, GitHub and Linear remain directly collected. A generated claim requires human review before durable storage. The verification interface models evidence without imposing a persistence adapter on the domain.

## Run the offline verifier

Build the example with `cargo build --locked --example claim_review`. It reads a JSON array from stdin. An invented example is below.

```json
[
  {
    "id": "synthetic-1",
    "source": {
      "source_id": "synthetic-policy",
      "revision": "2",
      "locator": null,
      "blocks": [
        {"id": "line-1", "line": 1, "text": "Approved: Finch API responses are limited to 200 items per page."}
      ]
    },
    "proposal": {
      "claim": "Finch API responses are limited to 200 items per page.",
      "evidence": [
        {"block": "line-1", "quote": "Finch API responses are limited to 200 items per page."}
      ]
    }
  }
]
```

Run `cargo run --locked --example claim_review < input.json`. The result contains a `prepared` candidate with its `candidate_sha256`, evidence spans and source metadata, or an error. A subsequent request with the same source and proposal may add a `review` object with `candidate_sha256`, `reviewer`, and `verdict` (`supported`, `partial`, `unsupported`, `correct_abstention`, or `missed_answer`). The example recomputes verification against the supplied source and emits the disposition and digest. Keep provider descriptions and temporary model outputs in private, short-lived files.

## Measured held-out comparison (2026-12-21)

A frozen corpus contained 14 previously unused real Linear descriptions and 18 invented controls, including revised proposals, role attribution, time qualifiers, multilingual source, quoted instructions and missing authoritative values. There were 24 answerable questions and eight missing target values. All three arms used the same Haiku 5.5 model and output budgets. The dense and span-only arms selected up to six evidence blocks within 1,800 characters using the existing local EmbeddingGemma model. The span-only arm selected literal quotes. A separate blinded model request reviewed each candidate against the full source, with no expected labels. The synthetic portion is available in [claim-review-heldout.json](../tests/fixtures/claim-review-heldout.json). Aggregate results are in [claim-review-results.json](claim-review-results.json).

| Measured outcome | Full source | Dense selection | Span only |
| --- | ---: | ---: | ---: |
| Normalized source characters | 57,085 | 18,643 | 18,643 |
| Labelled evidence lines present | 63/63 | 49/63 | 49/63 |
| Cloud input tokens (including cache creation/read) | 60,563 | 32,205 | 32,097 |
| Cloud output tokens | 13,994 | 17,096 | 15,560 |
| Extraction wall seconds | 59.54 | 67.86 | 62.60 |
| Mechanically valid candidates | 27/32 | 30/32 | 31/32 |
| Answerable cases rated supported and mechanically valid | 18/24 | 16/24 | 18/24 |
| Missing target cases incorrectly marked review-ready | 2/8 | 3/8 | 4/8 |
| Correct abstentions through both checks | 3/8 | 3/8 | 3/8 |

Dense selection took another 10.98 seconds for 584 local embedding inputs and 31,657 tokens. It reduced source characters by 67.3% and cloud input tokens by 46.8%, with four extraction requests compared with five full-source requests. The shared full-source review of all 96 candidates took 123.21 seconds, 80,552 input and 27,808 output tokens. The review used the same model family in fresh tool-free calls, so it can reproduce extraction errors. The benchmark process maximum RSS was 180.8 MB; this measurement excludes the local model server and remote inference memory. The exact offline verifier prepared 88 candidates in 0.56 seconds, reviewed those 88 in 0.04 seconds, and rejected a stale review after an uncited source line changed. Seven proposals exceeded the claim budget and one invalid span was excluded before verification. The verifier's measured peak RSS was 7.82 MB for preparation and 7.49 MB for review.

The supported counts are an upper bound on durable facts. Some accepted excerpts lack a standalone subject or condition. In invented case S05, the span saying a 14-day period applies from February needs the invoice and project scope. S16 asks for account identity equivalence without an identity mapping, and S17 asks for a current approved threshold after the previous policy was withdrawn. A statement that the selected value is missing can be source-grounded while still failing the intended null response. Several such statements were accepted by the reviewer.

Keep the offline verifier and human review. All three arms failed the gate for unattended writes. A follow-up comparison needs scope-complete standalone claims and a separate capture-decision check for absent values, while preserving the frozen corpus and testing fresh unseen cases. The experiment stored zero generated claims in any fact or history store.

## Target-bound capture review

**Contract change, 28 December 2026.** A positive free-form capture now requires
a separate quote-only assessment before either full-source workflow can return
`review_ready`. Clients that omit it receive `citation_review_required`.
The comparison tables below describe earlier versions.

### Check the citations

1. Prepare the source, target and proposal as before. For targeted captures,
   `uncited_number` means a numeric literal lacks a whole match in the quotes,
   or a quote cuts through a number in its source block. Preserve spelling,
   signs, dates, decimals, group separators and attached percent signs. The
   check includes digits in identifiers, with the narrow exception for
   verified issue headings below. Equivalent formats can require re-extraction.
2. Assess authority, completeness and durability against the full source.
   For a positive free-form candidate, give a separate reviewer only its
   proposed text and the ordered, verified quote strings. Withhold the rest
   of the source, the question, metadata and earlier verdict. Treat the
   strings as data. Check each condition, exception, quantity, comparison,
   unit, actor and outcome. If any lacks support, return an empty parts list.
3. Otherwise copy the claim in order, one contiguous part per assertion.
   Split only on whitespace. Give each part a nonempty sorted list of distinct
   zero-based quote indices. Each number must occur in that part's own quotes.
   Bind the assessment to the prepared digest with a named reviewer. Call
   `prepared.with_citation_review(&decision)?` before the regular review
   function. The example accepts the following additional top-level field
   on the review request, with the actual digest substituted.

```json
{
  "citation_review": {
    "candidate_sha256": "<digest from preparation>",
    "reviewer": "Quote reviewer",
    "parts": [
      {"text": "Cedar permits 20 items", "evidence_indices": [0]},
      {"text": "only after approval.", "evidence_indices": [1]}
    ]
  }
}
```

An empty list rejects the candidate. Gaps, reordered text, split words and
invalid indices fail with `invalid_coverage`. Structured captures keep their
field-specific mapping. Abstentions need no quote assessment. Untargeted
question answering is unchanged. Rust verifies the submitted mapping and
numeric spellings. The reviewer must establish meaning, including written-out
quantities and whether a number applies to the correct role or unit. The
host controls isolation and retains responsibility for human approval.

### Optional context for an incomplete quote

When a quote cuts off a trigger or unit, call
`prepare_with_quote_context(source, proposal, target, source_title)` or set
`"quote_context": true` in the offline example on both preparation and review.
This experimental option is off by default. Use it only on a targeted,
free-form proposal. The example rejects combining it with `operation_context`.

For example, a citation of `Café retries after 15` can expand in place to
`If the link fails, Café retries after 15 seconds.` Each quote stays in its
original block and slot. The verifier tries the trimmed block first. If it
exceeds 25 words or 200 characters, it tries the enclosing text delimited
by a period, question mark or exclamation mark followed by whitespace.
These punctuation rules can split abbreviations. They cannot recover a
prerequisite in another block or prove which unit belongs to a value.

Expansion requires a unique, in-budget span containing the original bytes
and adding letters or digits. Multiple citations of one block stay separate
and unchanged. The original and expanded proposals must both pass validation.
Obtain new full-source and quote-only reviews whenever the digest changes.
Do not use this to reprocess already accepted candidates.

In a paired check with four occupied slots, expanding quotes moved 11 of 12
valid synthetic rules into human review versus zero originally. Both versions
rejected all 12 altered rules. Across 14 real questions only one proposal
changed. Fresh full-source review rejected it, reducing referrals from two
to one. Both versions abstained twice. Keep the default workflow and human
approval while assessing missing evidence.

### Optional operation and state evidence

For targeted free-form proposals, call
`prepare_with_operation_context(source, proposal, target, source_title)`
or set `"operation_context": true` in the offline example on both preparation
and review. The default is off. The verifier first checks the original
proposal, including its numbers. It can then append one exact heading such
as `startJob at JOB_READY:` without changing the assertion or earlier quotes.

The assertion must name the lower camel case operation and upper snake case
state exactly. The heading must start a block, optionally after a list marker,
and join them with `at`, `in` or `during`. A citation must come from that
block or, for a standalone heading, from the immediately following block
on the next line and repeat an identifier there. Ambiguous headings, complete
citations, abstentions and proposals using all four quotes are left alone.

An added heading changes the fingerprint. Obtain fresh full-source and
quote-only decisions. A heading alone cannot establish whether a change is
implemented or whether a prerequisite holds.

In a blinded trial, adding headings increased valid referrals from 2 to 11
of 12 synthetic rules. Both versions rejected all 12 altered rules. On 14
real issues, both forwarded the same two proposals and abstained twice.
The only expanded real proposal still lacked a prerequisite. Keep human review.

### Verified Linear issue headings

For a free-form targeted claim, use `IP-123: Cedar permits 20 items.` or
`[IP-123] Cedar permits 20 items.` when you need an issue label. The key
must exactly match the issue segment of the trusted provider locator,
for example `https://linear.app/forest/issue/IP-123/cedar`. An issue key
appearing elsewhere in the URL does not qualify.

To use a work label such as `SKY-2b: `, call
`prepare_capture_with_title(source, proposal, target, source_title)`.
The offline example accepts the optional top-level string `source_title`.
Supply the verified provider title from the same revision on both requests.
After leading bracketed team tags it must start with that exact label and
a colon followed by a space, as in `[Ops] SKY-2b: Cedar limits`.
Use an uppercase alphabetic prefix of at least two letters, a hyphen,
digits and at most one lowercase suffix letter. Never use model output as
source metadata. As with the source body, the caller authenticates metadata.

The returned `prepared.attribution.prefix` preserves the exact heading.
Use `prepared.claim` for the quote-only check. It contains just the assertion.
The original proposal still counts toward the length budget. The digest binds
the prefix and, for a title label, the title hash. Resubmit the original
proposal with the same metadata for review. Removing the prefix or changing
the title used to recognize it invalidates the review.

Only one explicit heading can be separated. Leave inline identifiers in the
assertion and cite them directly. Neither the heading nor digits in a quoted
ticket can supply an unrelated signed value. All dates, conditions, versions,
limits and quantities in the body still require support. Keep the human gate.

In the 29 December comparison, the old and new verifiers forwarded two
and nine of nine valid controls respectively. Both blocked all 19 invalid
controls. With the same 14 Linear proposals, both forwarded five of six
audited valid claims. With issue keys deliberately added as headings to
non-null proposals, counts changed from zero to five. Both preserved two
abstentions. A separate replay with six source-title headings changed from
zero to three valid referrals. No incorrect referrals appeared in these
samples. The added headings are controlled variants of the original claims.

### Validation on 28 December

Two fresh extractions used the same 14 questions and normalized source texts.
Each comparison reused identical proposals and full-source verdicts in both
verifiers. On the original prompt, incorrect referrals fell from four to zero
and both verifiers forwarded one of two audited valid proposals. The numeric
check blocked all four incorrect referrals, including two with ticket codes.
On an evidence-first prompt both had zero incorrect referrals, but the new
checks forwarded two of six valid proposals versus four previously. One valid
proposal lost support because the ticket code contained uncited digits.
The other failed the quote-only assessment. Both runs preserved two correct
abstentions. These small samples informed the prompt and are not independent
confirmation of general accuracy. Six supported and six unsupported synthetic
controls, including missing conditions and reversed permissions, passed.

### Full-source assessment

A question answer can be source-grounded while the requested value remains absent, or while the only answer is temporary progress. A durable claim also needs its subject, scope, conditions, units, actor roles and decision state to be understandable independently of the question. Keep a model-generated statement only after explicit capture review and human approval.

Use `prepare_capture(source, proposal, target)` when extracting a requested durable fact. The existing source and evidence verifier is reused. Its digest also includes the exact nonempty capture target. Reviewers must receive the same target, complete source, compact claim and verified spans. The verifier requires both the existing evidence-entailment `ReviewDecision` and a `CaptureDecision` with its own reviewer and one of the following verdicts.

| Capture verdict | Meaning |
| --- | --- |
| `durable` | A supported, standalone fact answers the target with material scope and qualifiers. An explicitly requested historical decision, proposal or measured event can qualify with its actual state. |
| `missing_value` | The requested authoritative value is absent, including an undecided proposal or withdrawn rule with no replacement. |
| `transient` | Only a temporary status or one-off instruction is present. |
| `incomplete_scope` | Essential source context or a durable answer is missing from the candidate. |
| `unsupported` | The candidate invents or contradicts source evidence. |

Only `supported` plus `durable` with a non-null claim yields `review_ready`. A null claim with `correct_abstention` plus `missing_value` yields `abstained`. A null claim about transient information may also abstain when the entailment reviewer considered the literal source answer present (`missed_answer`). All incompatible combinations are rejected. Both digests must match the target-bound prepared candidate. Unscoped callers of `prepare_claim` and `review_claim` retain their existing JSON shape and behavior.

The offline example accepts optional `target` and `capture_review` fields. First provide `target` with the same source and proposal as above, without reviews. On a subsequent request, include both `review` and `capture_review` objects, with their respective verdicts, reviewer names and the exact returned `candidate_sha256`. Changing the target, source or claim invalidates both reviews. A single review on a target-bound candidate reports `capture_review_required`. The example verifies the input contract and never opens a database. Semantic judgments, reviewer independence and human approval remain the host's responsibility.

The new [20-case frozen fixture](../tests/fixtures/capture-scope-heldout.json) contains 12 invented controls and eight actual Chaos GitHub PR description identities, revisions, questions, compact labels and normalized source hashes. The real descriptions remain at their source. Regression cases come from the prior invented fixture.

### Measured scope and capture comparison (21 December 2026)

The new trial used 18 prior invented regression cases and 20 newly frozen cases (12 invented, eight actual Chaos GitHub PR bodies). The original 14 private Linear regressions could not be replayed because the previously available Linear connection was absent. The total was 23 labelled positive targets and 15 missing or temporary values. Each of three extraction arms used Haiku 5.5, the existing compactness limits and source-anchor verifier. Separate blinded calls judged entailment and capture. An additional eight-source review supplied the real PR identity to fix an attribution gap in the original blinding. The corrected verdicts are used below, while all original timings and verdict counts are preserved in [aggregate results](capture-scope-results.json).

| Observed measure | Existing full | Scope-aware full | Scope-aware dense |
| --- | ---: | ---: | ---: |
| Source characters | 24,127 | 24,127 | 17,516 |
| Gold evidence lines present | 46/46 | 46/46 | 45/46 |
| Cloud input tokens | 40,477 | 41,532 | 37,270 |
| Cloud output tokens | 14,829 | 11,661 | 12,481 |
| Extraction seconds | 63.16 | 49.53 | 53.19 |
| Total claim characters | 4,420 | 3,414 | 3,713 |
| Positive targets with standalone scope on direct audit | 13/23 | 20/23 | 19/23 |
| Missing or transient targets proposed as a non-null claim | 9/15 | 0/15 | 0/15 |
| Existing entailment-only gate positive ready | 20/23 | 21/23 | 19/23 |
| Existing gate false ready on missing/temporary targets | 6/15 | 0/15 | 0/15 |
| Target-bound dual gate positive ready | 16/23 | 20/23 | 19/23 |
| Dual gate positive ready and direct scope audit passed | 11/23 | 18/23 | 16/23 |
| Dual gate false ready on missing/temporary targets | 0/15 | 0/15 | 0/15 |
| Dual gate explicit correct abstentions | 6/15 | 8/15 | 8/15 |

Dense selection added 7.89 seconds, 288 transient embedding inputs and 10,322 local model tokens. It omitted the requested wall-time evidence in PR #36. Full scope-aware extraction had the shortest observed extraction time, the smallest total claim text, and the highest scope-complete dual-gated acceptance. The original shared entailment and capture reviews took 122.92 and 110.10 seconds respectively. The provider-identity correction added 20.71 and 22.86 seconds. Review measurements cover all three arms together. Combined benchmark maximum RSS was 184.2 MB and the correction run peaked at 271.3 MB, excluding Ollama and remote inference memory. The actual Rust example prepared and reviewed 228/228 requests across legacy and targeted paths. For batches of 114, legacy and target-bound preparation took 25.78 and 27.98 ms, with 7.95 and 8.01 MB maximum RSS. Separate review calls took 24.41 and 26.24 ms. Changed target, changed source, stale capture review and missing capture review were all rejected. No fact or history store was opened.

The original S03 positive label asks about Oriole, which the source does not identify. Its frozen label is retained and a scope-aware abstention is reasonable. Direct inspection also found that both reviewers accepted two scope-aware full-source claims that omitted the code-index or named-file candidate subject (PRs #33 and #34). The capture-only verdict simulation accepted 21 positive full-source candidates, of which 19 passed the direct scope audit, with zero false ready and 15 negative abstentions. It uses the same observed capture-review outputs and remains an evaluation of the simpler composition. A fresh comparison must measure this design before changing the recommended review workflow.

Adopt the scope-aware full-source prompt for reviewed long-source experiments. Direct provider metadata remains the preferred path for structured fields. Keep automatic generated-claim writes disabled. Repeat the 14 unavailable private regressions when the connection returns and test a lower-cost review workflow on fresh sources before promoting unattended capture.

## Single integrated capture review

Use `review_capture_only(prepared, capture)` to combine entailment and standalone scope in one full-source assessment. Both this and the dual workflow require the citation checks above for positive free-form claims. A supported complete claim with `durable` and verified coverage receives `review_ready`. A null claim with `missing_value` or `transient` receives `abstained`. The dual workflow also checks the separate entailment verdict.

To evaluate the single review in the offline example, first prepare a target-bound candidate. Send the same source, proposal and target together with `"capture_only": true` and a `capture_review` object containing the returned digest, reviewer and verdict. If the request supplies both reviews, the dual assessment applies. A target-bound request with only a capture review and no explicit opt-in produces `capture_review_required`. No database is opened by the offline example. See [measured review simplification](single-review.md) for the chosen reviewed workflow and its limits.

## Field-bound candidates

Where the source supports compact literal fields, use the optional [exact field evidence interface](field-evidence.md). Each subject, property, value and qualifier identifies its own literal span inside a verified quote. The exact caller-provided subject and field assignments are bound to the review fingerprint.
