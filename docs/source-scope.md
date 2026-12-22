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
