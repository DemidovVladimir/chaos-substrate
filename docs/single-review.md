# Measured single capture review (22 December 2026)

The explicit single-review workflow is a cheaper and more selective candidate for the human-review queue. Capturing a durable value still requires semantic judgment and human approval. The benchmark compared an integrated prompt evaluating entailment, citation completeness and capture disposition against the existing independent entailment and capture prompts. Both use the same source verifier, compactness budget and Haiku 5.5 extraction candidates.

## Frozen benchmark

The [fixture](../tests/fixtures/single-review-heldout.json) defines 24 source questions (nine actual Chaos GitHub PR descriptions, 15 synthetic descriptions), with 14 fresh cases and ten regression cases. The real source identities, revisions and fingerprints are retained with compact labels. The original 14 private Linear cases remain unavailable because the Linear connection was absent. Source bodies for actual PRs were fetched transiently. Each case had a generated scope-aware full-source proposal and a second source-anchored challenge frozen before any model call. There are 15 positive natural targets and nine missing or temporary targets. Three authored challenges are valid facts and 21 should be rejected. The generated response audit classified eight of the 15 positive targets as complete, with seven missing subject or citation coverage. The nine negative targets all generated null proposals. The [compact source and citation audit](single-review-audit.json) was recorded before inspecting reviewer verdicts.

Each review arm saw the same 48 proposals, full source, provider identity, question and randomly labelled candidates. The two current review stages and the stricter integrated review each ran in their own measured process. Neither reviewer saw the frozen labels. Each was the same model family in a fresh tool-free session. The stricter single prompt explicitly requires independently understandable implementation subject, original source entity name, all material cited qualifiers and a separate disposition for missing requested values and temporary status. The comparison measures the complete workflows, including the prompt improvement and number of review calls.

| Observed outcome | Current dual review | Integrated single review |
| --- | ---: | ---: |
| Audited valid candidates marked review-ready | 10/11 | 11/11 |
| Incorrect proposals marked review-ready | 9/28 | 6/28 |
| Incorrect authored challenges marked review-ready | 3/21 | 2/21 |
| Correct explicit abstentions on null negative targets | 3/9 | 5/9 |
| Review requests | 8 | 4 |
| Cloud input tokens including cache | 83,394 | 43,515 |
| Cloud output tokens | 24,836 | 14,648 |
| Review model wall seconds | 113.56 | 65.33 |
| Process user / system CPU seconds | 2.14 / 1.05 | 1.15 / 0.56 |
| Process peak RSS (MB) | 182.12 | 183.78 |
| Reported list cost (USD) | 0.024228 | 0.013084 |

The integrated workflow used 47.8% fewer cloud input tokens, 41.0% fewer output tokens and 42.5% less observed review wall time. Both reviewers used comparable process peak RSS. These local measurements exclude the remote inference host. Scope-aware extraction was shared and took 40.50 seconds on 31,283 input tokens and 9,812 output tokens. No local embedding call was made.

All 48 candidates prepared and every original UTF-8 span, block hash, line and target was verified by the actual Rust example. Five alternating repeats per workflow returned identical disposition payloads, with median review wall time 17.96 ms dual and 17.55 ms single and peak RSS 7.37 MB and 7.36 MB respectively. Changed target, changed source revision, stale review digest, blank reviewer and absent single-review opt-in were rejected. The actual example opened no fact or history store. See [aggregate observations](single-review-results.json).

The six incorrect single-review ready results include generated claims with material uncited details or generic PR-only scope, an authored generic Git-stamp claim, and an absence statement for an undecided framework. The latter is source-grounded but fails the requested value capture. The prior dual workflow also accepted an authored translated Chinese proper name without its source spelling; the stricter integrated reviewer rejected it. The two workflows use the same model family, and the trial includes a modest set of directly audited targets. Use the integrated single-review route for human-review candidates where model review is desired. Automatic generated fact writes remain disabled. Future validation should check complete claim-to-citation coverage and explicit subject binding with fresh source data and the remaining private Linear regressions.
