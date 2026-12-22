# Source references for authorization questions

For source-backed authorization questions using the bounded feature workflow, identify each plausible resource or operation type in the first result when the user leaves the type open. Documentation and schema can identify operation names and lead to the executable guard, delegation, or denial for each type. If any implementation is missing, use the one allowed follow-up for all incomplete types. Name the exact operation identifiers and known repository paths. Use up to twice the original budget, capped at 16000, if two implementations are needed. Select a single repository with `repo`, leave `repos` and `all_repos` unset, and keep `persist: false`.

When the user needs source references, cite the exact `excerpts[].path` and `excerpts[].lines` returned by the tool. The range identifies the source excerpt. Use the reported location precisely. Prefer the excerpt containing the actual executable check over headers and documentation. In the answer, distinguish documented claims and unresolved implementation gaps. For questions requiring a literal quotation, the existing quote workflow and strict audit still apply. If an explicitly requested source is absent, stop and cite the exact missing-source warning.

## Measured decision (22 December 2026)

The initial 28-case comparison used fifteen synthetic and thirteen real project cases, including seven fresh source-authority controls. The original read-role question was upgraded to require the executable Contributor gate. Fresh Claude Haiku agents used the same installed Rust MCP executable, identical read-only Relate graph copies, and four concurrent sessions. The original broad authority prompt lost the ambiguous-value case and qualified return evidence. The minimal and authorization-scoped variants retrieved more implementation targets, but the quote-based results did not consistently reduce invalid citations.

| 28-case trial | Previous | Broad authority | Minimal authority | Authorization-scoped |
|---|---:|---:|---:|---:|
| Invalid exact quotations | 2 | 1 | 3 | 3 |
| Retrieved target markers | 41 | 42 | 44 | 44 |
| Markers cited on target line | 39 | 38 | 39 | 41 |
| Tool calls | 32 | 38 | 35 | 34 |
| Batch wall seconds | 62.10 | 72.53 | 70.33 | 59.85 |

A fresh comparison on the same thirteen actual cases tested the deployed quotation workflow, a code-only quotation variant, and the scoped authorization policy with returned source-range references. The latter is the recommended optional mode when answering authorization questions where a reference suffices.

| 13 real cases | Deployed quotation | Code-only quotation | Source-range reference |
|---|---:|---:|---:|
| Invalid citations / citations emitted | 2/61 | 4/52 | 0/38 |
| Retrieved target markers | 21 | 21 | 22 |
| Target-containing excerpts cited | 21 | 21 | 22 |
| Valid path/range references | 0 | 0 | 37 |
| Tool calls | 14 | 15 | 15 |
| Batch wall seconds | 33.29 | 33.49 | 36.17 |
| Median case seconds | 7.13 | 9.03 | 8.95 |
| Peak host RSS (decimal MB) | 1160.66 | 1097.73 | 1177.14 |
| Host CPU seconds | 5.13 | 5.63 | 5.67 |
| Local embedding input tokens | 338 | 371 | 360 |
| Agent input tokens including caches | 419231 | 454798 | 512541 |
| Agent output tokens | 17567 | 19168 | 18578 |

All 37 normal references matched a returned path and range, and the remaining citation was a valid missing-source warning. Median referenced span was 17 lines, maximum 71. A manual semantic and evidence review scored 10 full, 3 partial, 0 incorrect for the deployed quotation arm and 11 full, 2 partial, 0 incorrect for the range arm. The read-role answer correctly identified both scopes and referenced both executable guards. The write-role answer distinguished file and folder authority but still relied on documentation for the file manager. The active-grant answer omitted the separate granter condition requested by the fixture. Those two cases remain partial. No explicit missing-source retries or invalid scope calls occurred in this thirteen-case comparison. Both graph-copy digests were unchanged.

The source-range mode reduces citation text and avoids model-reconstructed quotations. It adds one lookup in the measured batch and increases agent input tokens and median latency. Range citations establish the returned source excerpt. Verbatim quotation accuracy and semantic completeness require separate checks. The audit reports exact quote and target-line coverage separately; range references receive excerpt coverage only. The model experiments are a small controlled comparison with stochastic sessions. The runtime, data model and default feature response are unchanged. The optional authorization policy lives in the existing agent skill.

The [aggregate results](agent-citation-results.json) contain the per-case audits and performance measurements, without code excerpts or raw answers. `cargo run --example agent_followup_audit -- <fixture.json> <trace.json>` checks exact returned path/range references, literal quotations, target-line coverage, exact missing path warnings and bounded calls. Structured citation references use `path`, `lines` copied from the excerpt, and an empty `quote`. Omit `lines` for the existing literal quote format. An exact absence-warning citation can use `[0,0]` for its range.
