---
name: chaos-substrate
description: Use when installing, indexing, updating, or asking feature questions with Chaos Substrate in any Rust, Solidity, TypeScript, JavaScript, Python, or GraphQL repository (contract ABIs, Markdown and .srt/.vtt transcripts included); Relate local code/history stores, real Ollama/OpenAI embedders, source-qualified retrieval, bounded agent follow-ups, CLI, MCP stdio, generated feature websites, and cross-repo correlations.
---

# Chaos Substrate

Chaos Substrate is a Rust-only code knowledge memory. It indexes repositories into a Relate knowledge graph so that after one indexing run an agent answers feature questions from
the index — with code excerpts and exact line ranges — instead of re-reading source files.

Terms used below:

- **Chunk**: one AST unit (function, struct, method, Markdown section) plus a short context
  header, stored with a real embedding vector.
- **Community** (feature): a group of related graph nodes found by deterministic Louvain; each has
  a templated summary whose embedding routes questions to it.
- **Content hash**: the SHA-256 of a piece's own input. A chunk, a file, a feature summary and a
  generated page are each stored under it, so re-runs skip what did not change.

## When to use

- "Index this repo", "update the memory after my edits", "what does feature X do / how does Y
  work", "build the feature website", "how do the repos of this project connect".
- Any question about an INDEXED target repository: answer with chaos tools only. No `rg`, `grep`,
  `ls`, or generated scripts against that repo. A missing capability is a chaos feature request.

## Install and set up

1. Build: `cargo build --release` in the chaos-substrate checkout (binary `target/release/chaos`).
2. Use the configured Relate store and a real embedder: Ollama with `ollama pull embeddinggemma`
   (768 dims, the default) or OpenAI (`OPENAI_API_KEY`). No mock or random vectors exist.
3. Use the installed PATH wrapper and its project route registry where configured. For a new standalone Relate store, copy the example config and set `[storage] backend = "relate"` and a private `path` to its code `.rl` file. Retain the current embedding model and dimensions.
4. Run `chaos doctor`. For a new store, run `chaos migrate`, then index. Existing PostgreSQL deployments are legacy compatibility configurations.
5. MCP: use the existing registered shared project/global service where available. Tools are `chaos_index`, `chaos_reindex`, `chaos_add`, `chaos_feature`, `chaos_compose`, `chaos_correlations`, and `chaos_history`.
6. Multi-repo project: put a `chaos.toml` next to the repos (a file, not a database entity):

```toml
name = "molecule"
[[repos]]
alias = "api"
path = "../api"
[[repos]]
alias = "web"
path = "../web"
```

Global CLI flags: `--config <chaos-substrate.toml>`, `--project <chaos.toml>` (default: nearest
ancestor of the cwd), `--repo <alias|path>` (default: cwd), `-v`/`-vv`. `chaos help` prints the
agent guide with no config or database.

## Workflow

1. `index` once per repository.
2. `add` after every edit, commit, pull or checkout (the git delta since its last run).
3. `feature "<question>"` to answer; read the returned excerpts, not the files.
4. `compose` to write the clickable feature website (`--all-repos`: every repo + the project hub).
5. `correlations` to link features within a repo and across the project's repos.
6. `reindex` only when the index looks stale — the `add` delta plus its dependents; a no-op when
   HEAD is the stamp and nothing is uncommitted. After an extraction-rule upgrade, explicitly reindex the affected repositories: the delta skips unchanged files. A retrieval-only upgrade requires no full reindex.

Prefer MCP tools when available; the CLI subcommands take the same arguments.

## Bounded feature-answer workflow

Use this policy in the active agent task context for source-backed code questions. Make the first `chaos_feature` query with the user's question, repository, normal budget, `persist: false`, and `follow_up_hint: true`. The optional `Source follow-up:` warning names a competitive implementation whose evidence is incomplete. An `Implementation leads:` warning lists up to three indexed source declarations when documentation led the first retrieval. Neither warning makes a second feature request.

- If the code establishes the requested source and value, answer with exact source citations.
- If different plausible source entities have distinct values and the request leaves the identity open, report each scoped value and ask which applies. Do not infer intent from retrieval rank or translated common nouns. A file name, identifier or error message alone cannot establish business meaning.
- If the warning names a competing path and you would choose a single value from another source while excluding it, inspect the warned exact path once for the missing use or condition before deciding, unless the user identified the exact source or clearly distinguished the entity. If both relevant values are already grounded, clarify scope directly.
- If relevant evidence covers the wrong operation or lacks the requested implementation, make one focused follow-up on the missing property, action, or symbol. Prefer precise source identifiers and a repository-relative path when known. If a qualified long body is truncated before a necessary return or condition, use at most twice the initial budget (bounded by 16000) for that exact-path lookup. Use the initial budget for smaller lookups. Leave `follow_up_hint` false on a follow-up.
- If `Implementation leads:` identifies relevant declarations and the question requires executable behavior, begin the one permitted follow-up question with those exact symbol names, then ask about the missing condition, return or rule. Keep the lead names before public operations and other identifiers so they fit the four-declaration anchor limit. Use twice the initial budget when several implementations need verification. Documentation can answer a documented-policy question directly.
- A warning that the explicitly requested source is absent is sufficient to abstain. Stop after at most two feature calls. Cite precise snippets and paths, including the qualification or missing implementation where material.

### Authorization and source-range citations (optional)

For authorization questions with an unspecified resource or operation type, identify each plausible type described in the first result. Documentation and schema can name additional operations; executable guards, calls or denials establish implementation behavior. If one or more types lack implementation evidence, use the permitted single follow-up for all incomplete types, with precise operation identifiers and known repository paths. Use up to twice the initial budget, capped at 16000, when two implementations are missing. Set `repo` only, omit `repos` and `all_repos`, and keep `persist: false`.

For source references, cite the exact returned `excerpts[].path` and `excerpts[].lines`. Copy the range as returned. Prefer the actual executable decision excerpt and identify any documented-only claims. If the user asks for a verbatim quotation, use the existing exact quote policy. An explicit missing path ends the lookup; cite its exact warning. This optional source-range mode gave 0 invalid citations out of 38 versus 2 out of 61 for the quotation workflow on 13 actual cases, with 11 versus 10 full answers. It carries the measured agent token and latency costs and does not validate verbatim quotes. See `docs/agent-citation-authority.md`.

The measured workflow is an explicit agent-task policy. MCP server instructions alone were less consistent in the agent comparison. See `docs/agent-followup.md` and `docs/implementation-leads.md` for the evidence audits and measured limits.


## Tools

Argument tables are copied from `src/application/tools.rs` (the single source of truth).
`repo` everywhere: repository alias (from chaos.toml) or path; defaults to the current directory.

### index — `chaos index [--dry-run]` / `chaos_index`

Fully index a repository: tree-sitter structural extraction -> project-wide import/call resolution
-> contextual chunks -> real embeddings -> feature communities (L1) -> feature summaries (L2),
each embedded only when its text changed. Run once per repo; afterwards use `add`.

| arg | type | notes |
|---|---|---|
| `repo` | string | optional |

CLI-only `--dry-run`: extract, resolve and chunk; write nothing. Returns files, nodes, edges,
chunks, `chunks_embedded`, `chunks_reused`, communities, `summaries_recomputed`,
`call_resolution`, warnings, provenance, `skipped`.

### reindex — `chaos reindex [--force]` / `chaos_reindex`

Bring the index up to HEAD: the same git delta as `add` plus the unchanged files one hop upstream
of each change, so their edges reach new symbols. No-op when HEAD is the stamped commit, the
worktree is clean and nothing was uncommitted at the last run. Without a usable stamp, or with
`force`, it runs the full index. Unchanged chunks keep their embeddings (content-hash reuse).

| arg | type | notes |
|---|---|---|
| `repo` | string | optional |
| `force` | boolean | default `false` |

### add — `chaos add [--since <ref>]` / `chaos_add`

Incrementally index the git delta since the last stamped run: files changed between the stamped
commit and HEAD, files uncommitted now and files uncommitted at the stamp. Content-equal files
are skipped; the rest are re-extracted against the persisted graph; deleted, renamed-away and
no-longer-listed files are purged; only new chunks are embedded; communities are rebuilt and a
summary embedded again only where its text changed. Without a usable stamp (none yet, a failed
run, other indexing rules, commit not in this clone) it reconciles every file by content hash
once; `delta.fallback` says why. Use after every edit, commit, pull or checkout.

| arg | type | notes |
|---|---|---|
| `repo` | string | optional |
| `since` | string | optional git ref: also re-check every file changed between it and HEAD (e.g. `HEAD~3`), on top of the stamp delta; must name a commit |

Returns `changed`, `purged`, nodes, chunks, `chunks_embedded`, `communities_changed`,
`summaries_recomputed`, warnings, provenance.

### feature — `chaos feature "<question>" [--budget N] [--no-persist] [--json] [--repos a b | --all-repos] [--entry <field>] [--follow-up-hint]` / `chaos_feature`

Answer ONE feature question from the index without reading source: routes to the matching feature
communities, retrieves the relevant chunks (literal identifiers named in the question over the
whole repo, then semantic + keyword over the routed files plus the literal hits' files), expands
one hop over call/import edges, and returns a token-bounded payload. Persists the answer as a page
with a visual feature map (`docs/features_memory/<slug>.html`, hash-gated).

With `repos` or `all_repos` the same question is answered in each selected repo of the project
(chaos.toml) and joined by cross-repo links — an excerpt's symbol name (identifier-shaped, ≥ 6
chars) found as a whole word in another repo's excerpt — on ONE page under
`<project dir>/docs/features_memory/`. Use it for features that span repos (contract → indexer →
UI → docs). Name the key identifiers in the question: they pull their files into scope.

To follow a GraphQL field, name it: `Mutation.createLab` in the question always anchors, a bare
root field (`createLab`) anchors next to a word such as query, mutation, subscription, resolver,
graphql or field, and `entry` anchors on its own. The answer then leads with `entry`: the SDL,
the registration (AppSync `getResolvers()` entry and the Lambda it deploys), the resolver (a
`switch (fieldName)` case), its calls up to 3 hops, and the operations and hooks that call the
field (tests left out), trimmed to a quarter of the budget. A field registered only when the
CDK app runs shows no resolver; it is never guessed.

| arg | type | notes |
|---|---|---|
| `question` | string | required, e.g. "how are embeddings reused on reindex" |
| `repo` | string | optional |
| `repos` | string[] | answer across these project repos (CLI `--repos`) |
| `all_repos` | boolean | answer across every project repo (CLI `--all-repos`) |
| `project` | string | chaos.toml for `repos`/`all_repos` (CLI global `--project`) |
| `budget_tokens` | integer | default 6000, min 1000, max 16000; across repos, split evenly (≥ 1000 each) (CLI `--budget`) |
| `persist` | boolean | default `true` (CLI `--no-persist`) |
| `follow_up_hint` | boolean | default `false`; surface incomplete competitive paths or indexed declaration leads from documentation (CLI `--follow-up-hint`) |
| `entry` | string | GraphQL field to start from: `Mutation.createLab` or `createLab` (CLI `--entry`) |

Return fields: `features[]` (`id`, `label`, `score`, `summary`, `files`), `excerpts[]` (`path`,
`lines [start, end]`, `symbol`, `kind`, `score`, `why` = entry/semantic/keyword/literal/graph,
`code`, `code_truncated`), `graph[]` (`from`, `kind`, `to`, `from_path`, `to_path`), `surfaces[]`
(env vars, HTTP routes, MCP tools), `entry` when anchored (`coordinates`, `sdl[]`, `bindings[]`,
`resolvers[]`, `trace[]`, `callers[]`), `page`, `page_cached`, `content_hash`, `tokens_used`,
`warnings`, `provenance`. Across repos: `question`, `project`, `repos[]` (`alias` + the fields
above), `links[]` (`from_repo`, `from`, `from_path`, `to_repo`, `to`, `to_path`, `term`), `entry`
(the members' anchors joined, rows tagged with `repo`) and `entry_links[]` (a calling operation
in one repo → the resolver in another), `page` (absolute), `page_cached`, `content_hash`,
`tokens_used`. The CLI prints Markdown by default; `--json` prints the payload.

### compose — `chaos compose [--out <dir>] [--limit N] [--repos a b | --all-repos]` / `chaos_compose`

Write the feature website of a repository: an index page listing every feature community and the
repository's entry points, plus one drill-down page per feature (members, files, relations to other
features, summary). Content-hash gated per page.

With `repos` or `all_repos`: every selected project repo's site, the `correlations` report, and ONE
project hub at `<project dir>/docs/features_memory/index.html` — what was indexed per repo
(commit, files, symbols, edges, chunks, features, languages), a feature graph across the repos
(features as nodes coloured by dominant language; call/import weight between features of one repo
and the cross-repo links as edges; click a node for its summary, entry points and connections),
the entry points of the whole project, every feature, the cross-repo links with evidence, and the
project feature (question) pages already in that directory. Use it to show a whole project; run
`feature --all-repos` first for the flows you want listed as questions.

ENTRY POINTS — where someone comes in from outside, per content type (one filter over all of them):

| Category | What is listed | Detected from |
|---|---|---|
| GraphQL API | every root field once, in the repo that owns the schema (most root fields), with its one-line header (arguments, auth directives), the resolver that implements it and where it is registered, and every operation in the project that calls it (tests left out) | SDL fields + operations' `root_fields` + `resolves` / `binds` edges |
| Smart contracts | every public/external function and public getter per contract and interface: read/write (`mutability`), `modifiers`, `selector`, header, NatSpec notice, the events it emits and errors it reverts with, and its callers in the project with their tier (named/overlap/unique/inherited); per contract its events, custom errors, event listeners and ABI users | Solidity metadata, `emits` / `reverts` edges, `contract_calls` through `uses_abi`; deploy scripts (`*.s.sol`, `script/`), tests, libraries excluded |
| MCP tools | tool name, title/description, file:line, registering function | TS `server.registerTool(NAME, {title, description})`, `server.tool(NAME, "desc", …)`, `server.addTool({name})` (`NAME` a string or a same-file `const`); Python `@x.tool(...)` (name from `name=` or the function, detail from the docstring) and `Tool(name=…)`; Rust rmcp `#[tool(…)]` |
| HTTP routes | method + path, file:line | express/fastify/hono/NestJS/Flask/FastAPI/axum/actix (existing surfaces) and Next.js route handlers: `export function GET` in `app/**/route.ts` → `GET /path` (route groups and slots dropped), default export in `pages/api/**` → `ANY /api/…` |
| Client hooks | React `use*` functions wrapping a data hook: reads/writes/listens, which hooks, the GraphQL fields their calls reach (≤ 3 resolved call hops; a call through an SDK object such as `sdk.labs.update()` is not followed) and the contract calls (`{abi}.{member}`) they make or reach | `useQuery`, `useMutation`, `useSuspenseQuery`, `useInfiniteQuery`, Apollo/urql, SWR, wagmi `useReadContract`/`useWriteContract`, tRPC `x.useQuery` → `metadata.hook` |
| Document plan | each document's title and chapters, in file order | repos whose files are mostly Markdown (hidden folders such as `.github/` left out): the one H1 is the title (else the front matter's `title:`, else the file name) and the next level down are chapters; several H1s are chapters |
| Timeline | transcript timestamps with their first words | `.srt`/`.vtt` files (language `transcript`); Markdown sections that are mostly `[12:30] text` lines; headings that open with a timestamp (`## 12:30 Setup`) |

Transcripts are cut into time segments (a new one every 2 minutes or 2,400 bytes); each segment is
a `Section` named by its start time, so `feature` answers point at a moment. Features holding an
API field, contract function, MCP tool or route are always drawn on the hub (dotted ring; hooks
ring too). Body-level checks (`require`) are not modifiers and are not shown. Test, fixture and
mock files are left out.

| arg | type | notes |
|---|---|---|
| `repo` | string | optional |
| `out` | string | output directory (one repository only); default `<repo>/docs/features_memory/site` |
| `limit` | integer | max feature pages per repository, largest communities first |
| `repos` | string[] | compose these project repos and the hub (CLI `--repos`) |
| `all_repos` | boolean | compose every project repo and the hub (CLI `--all-repos`) |
| `project` | string | chaos.toml for `repos`/`all_repos` (CLI global `--project`) |

Returns `out`, `pages_written`, `pages_cached`, `communities`, `omitted`, `entry_points` (count
per category, non-empty only: `graphql_fields`, `graphql_fields_resolved`, `contract_functions`,
`contract_callers`, `mcp_tools`, `http_routes`, `client_hooks`, `documents`, `timeline_entries`),
provenance. Across repos: `page`, `page_written`, `content_hash`, `repos[]` (`alias`, `site`,
`pages_written`, `pages_cached`, `features`), `features`, `graph_nodes`, `cross_links`,
`entry_points`, `correlations_page`, provenance. Re-index (`reindex --force`) every repo indexed before 1.4.0 to fill what the entry
points read (Solidity getters, errors, `selector`, `natspec`, `bases`, `emits`/`reverts` edges;
`abi` nodes, `contract_calls` and `uses_abi` edges; `resolver` nodes, `binds`/`resolves` edges);
only chunks whose text changed are embedded.

### correlations — `chaos correlations [--repos a b] [--min-confidence 0.5]` / `chaos_correlations`

Feature correlations. Intra-repo: pairs of features sharing files or symbols. Cross-repo (project
from chaos.toml): consumer -> provider links by `package_dep` (one repo imports a package another
publishes), `http_route` (a client call path matches a route another repo registers),
`graphql_field` (a GraphQL operation outside tests calls a root field such as
`Mutation.createLab`; the provider is the field's schema owner — the repo, among those defining
it, that defines the most root fields — so a client's schema copy never inverts the link; the
link lands on the resolver's feature when the owner has one, and the evidence names it) and
`contract_abi` (a viem/wagmi contract call, or a Solidity interface one repo keeps of another
repo's contract, reaches a public function, getter or event of a Solidity contract in another
repo: named 0.85, overlap 0.7, unique 0.6, inherited from an unindexed base such as OpenZeppelin
`ERC721` 0.6 unless another indexed contract declares the member; signatures must agree; tests
left out). Writes
`correlations.html` under `docs/features_memory` of the project directory (or of the single repo).

| arg | type | notes |
|---|---|---|
| `project` | string | path to chaos.toml; default nearest ancestor of the cwd (CLI `--project`) |
| `repos` | string[] | restrict to these aliases/paths (CLI `--repos`, or one `--repo`) |
| `min_confidence` | number | default 0.5; drops cross-repo links below it |

Returns `intra[]` (`repo`, `a`, `b`, `shared_files`, `shared_symbols`, `score`), `cross[]`
(`consumer_repo`, `consumer_feature`, `provider_repo`, `provider_feature`, `kind`, `evidence`,
`confidence`), `page` (`path`, `written`, `content_hash`), provenance. Every listed repo must be
indexed first.

## Token discipline

- Read `excerpts[].code` from the `feature` return instead of opening files. Each excerpt carries
  the exact `path` and `lines`. When a necessary body or use is missing, make one exact-path
  follow-up with at most twice the initial budget, capped at 16000. State remaining evidence gaps.
- `page_cached: true` on `feature`, and `pages_cached` on `compose`, mean the page already holds
  this content. Do not re-open or re-ingest cached pages; the return payload is the answer.
- Ask one focused question per `feature` call rather than one broad question with a large budget.
- Run `add` before asking about code you just changed; otherwise the answer describes the old code.
- If the configured code store or embedder is unavailable, indexing fails loudly. Report the `doctor` failure; never
  substitute fake vectors or a script over the target repo.

## Development rules (working on Chaos itself)

- Hexagonal layers, enforced by the `layering` test in `src/main.rs`: `domain` (pure, no I/O) ->
  `ports` (traits) -> `application` (use cases) ; `adapters` implement ports; `entry` (cli, mcp,
  doctor) wires them. Never import `crate::adapters` from domain, ports, or application.
- Tool descriptions and schemas live only in `src/application/tools.rs`; CLI help, MCP
  `tools/list`, and the roster test all derive from it.
- Keep MCP on stdio, newline-delimited JSON-RPC 2.0. Use the configured Relate code store through its ports; the legacy Postgres adapter is retained
  for compatibility. Keep tree-sitter extraction in Rust.
- Validate: `cargo fmt --check`, `cargo test`, `cargo clippy --all-targets -- -D warnings`.
- Legacy 0.24 code exists only at git tag `archive/v0.24-legacy`; do not reintroduce it.
