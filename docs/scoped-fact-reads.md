# Scoped facts and immutable read views

The fact API and database format are unchanged. `kb_read` selects matching stored topic names using the existing case-insensitive hierarchy rule, then retrieves current answer text and earlier versions only for those topics. `kb_things` lists the names directly from the Thing nodes. A named lookup seeks normalized Thing keys, fetches the links that touch those keys, and scans current fact text for the exact domain mention rule. Unknown names also load the names catalogue for similar-name suggestions. Explicit ABOUT facts remain first, text-only mentions second, and canonical topic/age/text ordering and the exact 50-result omission count are preserved. Only the returned facts have their history loaded. All queries for one answer use one read-only published snapshot.

## Release comparison, 22 December 2026

Three real, private Relate vault copies (324, 248 and 32 facts) and two invented graph vaults (714 and 4,998 facts with typed things, links and some text-only mentions). Three identical rounds through the real stdio MCP entry point per arm, including missing names/topics, case variants, multi-name and multi-topic requests, broad capped matches, catalogue listing, and unmodified `kb_topics` controls. CPU and peak RSS measured via `wait4` for each release subprocess on the Mac. All 288 complete response hashes matched across the installed binary, previous source-main release, scoped candidate and bundle-bytes prototype. The unchanged graph-copy hashes were verified. A further 56 real search/check controls matched all installed, baseline and scoped responses.

| Dataset | Baseline read p50 (ms) | Scoped read p50 (ms) | Baseline things p50 (ms) | Scoped things p50 (ms) |
|---|---:|---:|---:|---:|
| Personal, 324 | 8.72 | 4.61 | 10.86 | 6.35 |
| Molecule, 248 | 6.67 | 3.34 | 8.47 | 4.55 |
| Northwell, 32 | 1.11 | 0.72 | 1.27 | 0.99 |
| Invented, 714 | 10.40 | 5.77 | 12.63 | 8.27 |
| Invented, 4,998 | 73.09 | 40.55 | 88.98 | 55.45 |

The 4,998-fact batch including the unmodified topic catalogue control used 5.36 vs 3.33 CPU seconds, with peak RSS 55.62 vs 57.33 MB. A dedicated 60-call scoped batch omitting that full catalogue control measured the scoped memory reduction separately.

| 4,998 facts, scoped workload | Previous | Scoped file open | Scoped bundle bytes |
|---|---:|---:|---:|
| Topic read p50 (ms) | 73.05 | 41.07 | 38.93 |
| Things p50 (ms) | 88.85 | 58.33 | 54.24 |
| Overall p50 (ms) | 86.76 | 51.30 | 49.73 |
| Overall p95 (ms) | 108.12 | 100.90 | 69.06 |
| CPU seconds | 5.12 | 3.25 | 3.00 |
| Peak RSS (decimal MB) | 56.21 | 49.28 | 60.65 |
| Matching complete responses | 60 | 60 | 60 |

`Database::open_bundle_bytes` on the same pinned Relate 1.7.0 snapshots successfully opens a read-only view. It retains the prior contents across atomic replacement and refuses writes. The prototype used slightly less CPU in the largest batch, but raised peak RSS by 11.37 MB over the scoped file open, with higher latency on Molecule, Northwell and the medium invented store. Retain the current file-based read-only open, including its retry on concurrent replacement. The source-scoped change requires no rebuild of existing vaults or schema migration. The new unit tests verify case and Unicode hierarchy, history and ordering, explicit/text-only thing matches, omission counts, and snapshot consistency for both read shapes. On a copied personal vault, actual separate MCP processes performed four successive corrections and 92 coherent scoped file reads or 112 coherent bundle reads. The previous installed reader opened each candidate's written file and the forget cycle restored the original visible facts and thing names in both copies.

The [aggregate release results](scoped-fact-reads-results.json) contain counts, parity and metrics without private text or queries. Timing is a local process measurement with the listed workload. The test suite covers the production write lifecycle, MCP HTTP authorization and documentation checks.
