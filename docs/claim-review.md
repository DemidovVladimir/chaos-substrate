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
