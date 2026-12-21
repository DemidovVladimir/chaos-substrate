# Project history provenance

The history library collects compact Git and GitHub metadata into a separate
Relate single-file project history store. Use the current code index to
locate a source excerpt, then match its repository and path to actual
historical changes. Path-level changes establish file provenance. Exact
symbol or line origin requires additional evidence at the referenced
revision.

## Interfaces

`application::history::sync` identifies a repository through its GitHub
origin, reads the history checkpoint, collects the delta and publishes one
repo's compact metadata. A full provider scan reconciles records missing
from the provider's visible set. `application::history::search` returns up
to twenty typed hits.

`HistorySource` and `HistoryStore` are independent ports. The production
source is `GitHubHistorySource`, using read-only Git commands and authenticated
GitHub CLI GraphQL queries. `RelateHistoryStore::open(path)` supplies the
persistent adapter for the project history file. Its `apply` method also
accepts a normalized, serde-serializable `HistoryBatch` from a trusted
collector. That makes offline replays and authoritative external issue
metadata imports possible without a provider request during application.

Query types cover exact repository/PR number, issue number, commit SHA,
historical file path, explicit or inferred reference, authoritative external
issue identity, and full-text title. Results carry compact record metadata
and typed match evidence. Git commit reachability is relative to the
observed checkout ancestry. GitHub presence reflects the provider
collection. A false presence value means a successful full collection did
not see a previously observed record, and leaves the historical record
available.

## Source boundaries and collection

The source collects Git subjects, hashes, parents, author and committer
names, and authored/committed timestamps. Git author and committer names have
their own semantics and remain distinct from GitHub actor logins. GitHub
PR metadata includes opener, merge actor, creation/updated/closed/merge
times, title, state, branch names, URL and actual merge SHA. GitHub issues
include the opener, title, state, dates, labels and URL. Conventional title
prefixes provide declared classification where present.

The collector scans the current Git ancestry. If the previous non-shallow
HEAD remains reachable, Git log excludes its already observed history.
Otherwise it backfills the current ancestry and retains old observations
with updated reachability. First-parent tree comparisons are limited to
observed reachable merge SHAs. Each comparison supplies the actual first
parent in the Git diff-tree stdin record; merge diffs against other parents
are excluded. Shallow-boundary commits wait until their parent history is
available. A root commit compares against the empty tree. Renames appear as
observed removal and addition paths, avoiding an unsupported identity
assertion. Duplicate identical path statuses are collapsed.

GitHub GraphQL collection follows descending updated-time pagination with
a one-minute overlap around the last observed provider watermark. Full
collection checks the reported record count and rejects incomplete or
duplicate pages. Nested issue labels and closing references follow their
own cursors. A successful provider full scan may mark older records absent;
an unavailable issue list or a failed request cannot reconcile them. The
source checks that the checkout has stayed at the identified HEAD and
branch before handing off its compact batch.

PR descriptions are transient inputs to an explicit-link parser. Only
observed source links are saved. An identifier token or repo-qualified PR
token in a title is separate reference evidence; it gives no original
proposal author or issue authority. An explicit Linear issue link is backed
by its observed URL stripped of query/fragment. GitHub closing-issue links
come from the provider's structured relationship. A separately imported
authoritative external issue has its own reporter and dates, and can resolve
the reference identity. Full PR/issue bodies, patches, discussions and
email address fields never enter the graph.

Provider-confirmed previous issue identifiers remain queryable through the
canonical authoritative issue record. When the connected provider returns a
current identifier for a requested historical link, the compact import carries
that alias, the source issue UUID and the reporter's source UUID. A subsequent
rename with the same source UUID retains the previously confirmed aliases and
state observations. Conflicting source IDs or ambiguous alias assignments
are rejected before publication. Existing records without source UUIDs remain
readable and can acquire a source-confirmed identity on import. Older PR links
retain their original URLs and resolve to the single authoritative issue
record when its identity is known.

## Snapshot publication and recovery

Each project history file holds typed repositories, changes, source paths,
actor roles, observed states, and source-reference relationships. Its
compact normalized records reconstruct exact tool-boundary metadata; native
indexes cover stable identity and titles. The source checkpoint includes
observed merge SHAs, provider watermarks, the current ancestry digest and a
repository generation.

An explicit history schema version distinguishes history files from code and
fact stores. Every snapshot open verifies its marker and rejects foreign
or unsupported files without adding nodes or rewriting the file.

A writer takes an OS file lock, checks the generation, and compares
overlapping provider records against stored compact metadata. Unchanged
items and a true no-op refresh skip publication. A repeated identical batch
returns the prior import report. A stale competing batch needs fresh
collection. This keeps provider checkpoints and observations consistent
with the published snapshot.

Changed batches mutate a private adjacent staged file. After closing the
Relate writer, the native clone operation publishes a compact complete
graph with a fresh WAL into the staging directory. The compact file is
synced and atomically renamed to the history path. The directory is synced
for durable publication. The previous snapshot remains available to readers
during collection and staging. A new writer clears known interrupted-stage
files under its lock. A failed stage leaves the previous published snapshot
readable. History file permissions are owner-only on Unix.

This history store has no embedding dependency. Code indexing and the
separate fact KB have independent lifecycles.

## Validation

Tests use invented metadata, a real scratch Git merge, and actual Relate
snapshots. They validate distinct actor roles, exact and explicit-reference
retrieval, state changes, authority resolution, full provider absence,
first-parent diffs, incomplete pagination, unchanged-batch retries,
checkpoint races, checkout reachability, and recovery from rejected
publication. GitHub page parsing and cursor behavior are tested with
synthetic responses. The new collector's live GitHub transport was kept
outside the validation run.

To measure a normalized compact collection in a disposable file:

```sh
cargo test --locked adapters::history::
cargo run --release --locked --example history_measure -- batches.json scratch-history.rl
```

The optional third positional argument is a local sample JSON object
containing `repository`, `number`, `path`, `title_query`,
`reference_workspace` and `reference_identifier`. It selects exact
PR, path, explicit reference, title and commit checks against the supplied
collection. The example reports per-repository import duration, read-only
query medians, snapshot bytes, and a no-op delta. No real collection appears
in the checked-in examples.

The native clone comparison can verify full logical node and relationship
properties and identical typed query results for a source and compact copy.

```sh
cargo run --release --locked --example history_compact -- clone scratch-history.rl compact.rl
cargo run --release --locked --example history_compact -- verify scratch-history.rl compact.rl sample.json
cargo run --release --locked --example history_compact -- query compact.rl sample.json
```

Use an isolated directory for these measurements and `/usr/bin/time -l`
(macOS) or `/usr/bin/time -v` (Linux) to record process CPU and peak RSS.

## Review of extracted claims

For model-generated claims from long source descriptions, use the offline
[source-backed claim verifier](claim-review.md). The collected history fields
continue to come from the source adapters. A supported compact claim is ready
for human review, and automatic fact capture remains disabled.
