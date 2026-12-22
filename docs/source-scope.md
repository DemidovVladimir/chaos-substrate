# Source-qualified feature retrieval

Use `chaos_feature` to retrieve the current indexed implementation. Specify the
repository alias and a literal repository-relative path when the question
concerns a particular source file. For example:

```text
What does resolveLimit return in src/live/Policy.ts?
Compare resolveLimit in src/live/Policy.ts and src/archive/Policy.ts.
```

A path is matched case-sensitively against the indexed repository's file
identity. An indexed basename selects matching paths in that repository. Use
backticks for paths containing spaces. Absolute paths under the selected repo,
leading `./`, and a terminal `:line` location are also recognized. An explicitly
named path or backticked filename with no match returns a warning and no code
from that source. A missing unquoted basename may be an ordinary technology
term, such as Node.js, so ordinary retrieval remains available in that case.

If a basename matches multiple files, the response reports the ambiguity and
lists up to eight matching paths. A question about several literal paths can
retrieve evidence from each. Use the returned paths and code excerpts to
identify alternatives, or ask which path is intended before giving a single
value. If the user's conceptual question leaves its target entity unresolved,
apply the same rule. Retrieval ranking cannot determine the user's intent.

## Retrieval and allocation

The application resolves source identities through `SearchStore::repo_file_paths`
and passes the selected file IDs to the existing semantic, keyword, literal
and exact declaration channels. Exact declarations still lead ordinary
symbol questions. A GraphQL field anchor or explicit `entry` retains the
existing GraphQL expansion semantics. The Relate and compatibility PostgreSQL
adapters implement the same source scope port.

For named-source requests, the excerpt allocator prioritizes up to three
retrieved implementation chunks per file, distributing their priority across
selected files. For natural descriptions of a file, the existing complete
multiword stem recognition also enables this allocation. Containment edges
identify interface signatures, which keep their ordinary evidence priority.
When a prioritized chunk is a part of a larger implementation, the allocator
can include its preceding part from the same indexed node and file. This
preserves nearby guards and setup within the existing token budget. It uses
the existing graph and chunk lookups and the original query embedding.

Scoped community context contains only matching file paths and leaves the
summary budget available to code. Dependency graph links may identify linked
entities, while returned source excerpts remain confined to the selected
files. The response records source-scope provenance and warnings. Pages are
hash-gated with the selected source scope in the page identity. The published
index and embedding schema are unchanged. No full reindex is required.

## Validation

The regression suite includes a Relate integration test for competing
source declarations, duplicate basenames and absent paths, plus a unit test
for an interface signature and a partitioned implementation guard. The
measured comparison uses fixed budgets and identical indexed snapshots on
both sides. See [source scope results](source-scope-results.json) for the
compact benchmark, including synthetic and production-snapshot measurements
and blind evidence-only agent checks.

On a frozen nine-repository Molecule index containing 29,523 code vectors,
three MCP clients repeated 17 questions. The installed optimized baseline and
candidate used 34 query embeddings and 860 input tokens each. All 16 supported
questions had their target excerpts in the candidate, compared with 12 in the
baseline. Median retrieval time was 173.60 ms and 146.61 ms respectively;
peak combined host/client RSS was 1,204 MB and 1,122 MB. CPU time fell from
7.27 s to 6.48 s. Both rounds reproduced the same payloads, and both graph
file hashes remained identical. The 30-question synthetic regression retained
all 21 supported targets, isolated exact paths, and returned zero excerpts
for three missing explicit sources.

A 23-question tool-free Haiku 5.5 comparison of actual returned evidence
found 12/15 and 15/15 supported answers citing every expected source marker.
The direct answer audit scored 17 full, four partial and two incorrect in the
baseline and 17 full, five partial and one incorrect in the candidate.
The two folder questions gained grounded permission checks; the case-sensitive
missing path gained a correct abstention. Two Bond answers gave correct scoped
values but requested clarification about the truncated variable's use. One
listing answer omitted the per-result null fallback. Both arms still answered
the unqualified French deposit question with one contract's value. Four
independent repetitions using identical evidence (two per prompt) confirmed
that ambiguity instructions alone did not recover the missing alternative.
Unqualified entity discovery remains open; explicitly qualifying the file
retrieves the intended evidence in this study.

The [underspecified-question evidence allocator](entity-discovery.md) handles close-ranked partitioned implementations when the user has not supplied a source identity.
