# Implementation discovery after documentation-led retrieval

Enable `follow_up_hint: true` on the first feature call when using the bounded agent workflow. The existing source follow-up warning still identifies competitive truncated evidence. For documentation-led retrieval, the optional `Implementation leads:` warning can identify up to three actual indexed function or method declarations whose names match identifiers in returned documentation or source file comments. A lead gives the exact indexed name and path. Executable claims require the corresponding guard, call, return or decision body in a returned excerpt.

The candidate runs only for a documentation-led response with no explicit source scope, entry anchor or matched declaration anchor. It considers up to twelve returned excerpts and 64 code-shaped terms. Existing retrieved source paths and returned import neighbours supply up to six candidate files. One scoped declaration lookup finds names in those files. Ranking favours directly retrieved source files and stronger whole-word identifier suffix matches. If none matches, at most three exact declaration lookups are attempted using documentation identifiers. Test paths, unrelated repositories and already visible complete declarations are excluded. The warning is bounded to 640 bytes and leaves the existing code excerpts and their allocation intact. There is no extra embedding request, schema change or storage change.

When executable evidence is missing, begin the one permitted follow-up with the relevant exact lead names, followed by the missing behavior. The existing declaration anchor supports up to four identifiers, so putting public operation names first can crowd out the implementation names. Use up to twice the original budget, capped at 16000, for multiple missing implementations or a truncated qualified body. Cite exact returned source ranges after the lookup. Documentation can answer a documented-policy question directly. The flag defaults to false.

## Actual evidence, 22 December 2026

The frozen retrieval set contained 37 questions (15 previous synthetic and 22 actual project questions, including nine new actual controls with independently checked markers). Two actual queries asking about file/folder member-list write authority received a lead. Both hints named the indexed file decision and folder handler. The other 20 actual and fifteen synthetic questions produced no new lead. Across two rounds, all 74 opt-in responses retained the same code excerpts and token allocation as before. All 65 separate default feature responses matched complete payload hashes.

Both targeted follow-ups using the warning's exact declarations recovered the two executable guard markers on the original and fresh write-role questions. The previously used public operation names alone missed a guard. The same model prompt and genuine MCP tools were used in a fresh 26-actual-agent comparison (22 original cases plus two extra repeats of each write question), on the same read-only copies, four concurrent sessions per arm. Each actual implementation lead was produced by the Rust candidate, with no injected hints.

| Measure | Previous workflow | Implementation leads |
|---|---:|---:|
| Both write-role guards cited | 0/6 | 5/6 |
| Write-role target markers retrieved and cited | 1/12 | 11/12 |
| Other cases with all expected markers cited (incl. correct absence) | 18/20 | 20/20 |
| Total target markers retrieved and cited | 36 | 51 |
| Invalid citations | 2 | 0 |
| Tool calls | 34 | 35 |
| Batch wall seconds | 70.43 | 67.69 |
| Median case seconds | 9.72 | 10.24 |
| Host peak RSS (decimal MB) | 1093.81 | 1176.45 |
| Host CPU seconds | 7.81 | 7.90 |
| Local embedding input tokens | 795 | 887 |
| Agent input tokens including caches | 1112271 | 1169671 |
| Agent output tokens | 44709 | 43786 |

All six target first calls enabled the hint and received the three indexed names. Five follow-ups retrieved both guards and the answers identified the distinct file-manager and folder-owner authority. In the one partial result, the agent put public operation names before the implementation leads and retrieved only the folder guard. The guide now puts the exact declaration names first. The target-line marker audit measures literal retrieval and referenced excerpts, and semantic review checks whether these support the requested behavior. Range citations do not establish a verbatim quotation.

The two-round actual first-call replay used 44 embeddings and 1000 local input tokens in both releases. Median 141.99→132.79 ms, CPU 6.65 s in both, sampled host/client RSS 1100.50→1207.80 MB. The synthetic replay used 30 embeddings and 436 input tokens in both. The optional flag incurs extra graph work for relevant documentation-first responses and agent context can grow. Default replay output is identical, so the source leads remain opt-in.

The final binary updates the flag description to identify the optional graph lookup. With explicit lead-first task guidance, six fresh repeated write-role trials cited both executable guard excerpts (6/6). Their range citations included 42 valid source references and one invalid supplemental documentation range. All target roles were distinguished and the one limitation in the preceding trial was corrected. These are repeated cases selected after the earlier controlled comparison, so the result measures the refined policy on the known gap. The final replay matched all 65 complete default payloads again. In three rounds on the two targeted first questions, median 104.18→112.92 ms, CPU 3.94→3.91 s and sampled RSS 1154.71→1123.84 MB with identical six embedding requests and 129 input tokens. Memory observations varied with workload. The larger 44-query replay and agent batch observed higher peak RSS.

The [aggregate results](implementation-leads-results.json) contain metrics and case audits without raw source or answer text. The final Rust suite passed 484 tests, one ignored. Strict Clippy and formatting passed. No graph-copy digest changed.
