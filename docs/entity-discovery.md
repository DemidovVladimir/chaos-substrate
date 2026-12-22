# Evidence allocation for underspecified code questions

The feature tool embeds the question once and retrieves semantic, keyword
and literal evidence through the current code index. A broad question can
match a short implementation in one source and several close-scoring
partitioned implementations in another. The original sequential excerpt
packer could fill its entire budget with the first long part, even when a
later part contained the actual value.

For an unqualified question without an exact declaration, GraphQL anchor,
explicit source path or named-file implementation priority, the allocator
checks the leading fused candidates for competing sources and similarly
ranked long code parts. A group must start within the first five candidates;
lookahead is limited to ten. It selects at most three non-overlapping parts
of one file. Their scores must be at least 85% of the group's leading score,
and another file must also have a competitive hit. The allocation applies
when the group would exceed the ordinary excerpt budget. Strongly
line-overlapping parent and child parts are deferred in the existing order.
The selected bodies share a bounded portion of the existing budget, with
room for other ranked evidence.

For a body requiring clipping, the allocator chooses a contiguous window
of original source lines. Distinct identifiers, query words and assignments
starting with a literal guide the window; frequently repeated identifiers
receive less weight. The source text is copied exactly and the excerpt's
line range identifies the selected window. `code_truncated` indicates the
omitted surrounding implementation. This logic is confined to code parts
with a consistent source line span. GraphQL, qualified source/declaration
queries and the named-file guard path keep their established allocation.

The feature response records when balanced allocation was applied. The page
content hash includes the selected parts and their caps. The change uses
existing candidates and metadata, requires no new index, embeddings,
external model calls or service, and leaves the response budget unchanged.
It gives the agent more source evidence for deciding whether a question
requires an exact source. When the identity remains uncertain, ask which
source the user intends or identify the supported alternatives with their
paths. Retrieval rank alone cannot resolve intent.

## Evaluation

See [measured comparison](entity-discovery-results.json) for fixed-budget
synthetic and actual project retrieval, independent agent answer grades and
resource measurements. The evaluation compares the same indexed snapshots
and the actual installed release. Agent questions are isolated to avoid
answers borrowing evidence from a different question.

On 22 December 2026 the 48-case synthetic fixture preserved every supported
marker and improved complete supported cases from 29/30 to 30/30. Both
markers were found for all nine ambiguous questions, versus three previously
(including 1/7 to 7/7 explicitly unqualified questions). The final candidate
verified all 52 selected truncated part ranges against the exact synthetic
source text. The initial two allocator candidates were rejected after
ordinary markers were lost or the original Bond definition was hidden;
trailing semantic-boundary whitespace and distinctive literal assignments
received dedicated failing regressions and fixes.

The optimized 96-call synthetic trial used 96 query embeddings and 1,332
input tokens in each arm. Median baseline trials were 75.84–78.30 ms;
the final candidate was 84.43 ms. Peak host/client RSS was 65.4 MB and
66.0 MB; CPU 0.31–0.34 s and 0.45 s. The actual 34-call Molecule replay
returned all 17 identical payloads and preserved all 16 supported marks, with
34 embeddings and 860 tokens. Its candidate median 155.55 ms falls within
the baseline 152.70–173.25 ms measurements; wall 5.17 s versus 5.03–5.05 s,
peak RSS 1,188 MB versus 1,183–1,207 MB. Both graph file hashes were unchanged.

Six independent fresh unqualified ambiguity cases gave complete cited
alternatives versus one previously. Across 16 independent evidence-only
Haiku 5.5 questions the full/partial/incorrect audit changed from 9/6/1 to
14/1/1. The candidate's unchanged actual listing evidence yielded a
stochastically incomplete explanation of its null fallback. For the
original unqualified deposit question, both target values were retrieved,
but the agent still chose Deposit without citing Bond. A stronger scope
instruction produced one correct ambiguity response in three repetitions on
identical candidate evidence (zero in three with the existing instruction).
The scope instruction remained an evaluation arm because its full audit
showed no consistent improvement. The retrieval change is accepted for
its measured evidence coverage and fresh agent answers; reliable agent
clarification for the original ambiguous entity remains a follow-up.
