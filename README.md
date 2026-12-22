# Chaos Substrate

Knowledge-graph memory for multi-repository projects. Index a repo once, then let an agent ask
feature questions and get back code excerpts from the index instead of re-reading source files.

Six code tools and historical provenance lookup. Rust only. Relate or PostgreSQL + pgvector storage. Real embeddings only (Ollama or OpenAI).

## Why

An agent working on a large project burns most of its tokens re-discovering the same code:
grepping, opening files, reading whole modules to answer "how does X work?". Chaos Substrate
does that discovery once, persists it, and answers later questions from the persisted index with
a token-bounded payload (feature summaries + exact code excerpts + a one-hop call/import graph).
After every edit, commit or checkout, `add` re-reads only the git delta since its last run (committed
and uncommitted), so the memory stays current cheaply.

## Quick start

```sh
docker compose up -d                 # Postgres 16 + pgvector on localhost:54329
ollama pull embeddinggemma           # local 768-dim embedder (Ollama must be running)
cargo build --release
cp chaos-substrate.example.toml chaos-substrate.toml
target/release/chaos migrate         # creates the 8-table schema
target/release/chaos doctor          # config, Postgres, pgvector, schema, embedder, git
target/release/chaos index --repo /absolute/path/to/repo
target/release/chaos feature --repo /absolute/path/to/repo "how are embeddings reused on reindex"
```

`chaos help` prints the agent guide (tools + workflow) and needs no database or config.

The optional `bin/chaos` wrapper uses the existing `target/release/chaos`
binary across source updates. It builds automatically only when the default
binary is missing. Set `CHAOS_FORCE_BUILD=1` when deliberately upgrading that
release, or set `CHAOS_BIN=/absolute/path/to/chaos` to use an existing pinned
release. A custom binary must already exist.

`bin/chaos doctor` checks the configured backend. Relate requires no Docker
service, and PostgreSQL's Docker startup can be disabled using
`CHAOS_NO_DOCKER=1`. The wrapper checks the installed Ollama model and pulls it
when absent. Use `bin/chaos ollama-setup` to explicitly pull or update the
model, and `bin/chaos bootstrap` or `chaos migrate` for database initialization.
Doctor does not apply migrations.

Supported languages: Rust, TypeScript, JavaScript, Python, Solidity, contract ABIs, GraphQL
(schemas, operations, and `gql` documents embedded in TS/JS/Python), plus Markdown and
`.srt`/`.vtt` transcripts (cut into timestamped segments).

- Solidity: contracts, functions, modifiers, events, custom errors, state variables and
  file-level constants, with selectors computed from source and `emits` / `reverts` edges.
  Imports resolve through Foundry remappings (`remappings.txt`, `foundry.toml`); the Foundry
  dependency directories (`libs`, default `lib/`) are not indexed.
- Contract ABIs are found by path only: `*.abi`, `*.abi.json`, and `.json` files under a
  directory named `abi` or `abis`. ABI constants in TS/JS count too, and a viem/wagmi contract
  call is linked to the ABI it names (`uses_abi`).
- GraphQL: a `case "<field>":` of a `switch (fieldName)` in TS/JS (an AppSync resolver Lambda)
  is a `resolver` node that `resolves` its SDL field; a `{typeName, fieldName}` registration
  `binds` it.

Entry points, per content type: GraphQL root fields (with their resolvers), public contract
functions and getters (with selectors and the code that calls them), MCP tools, HTTP routes
(Next.js route handlers included), React data hooks, and for text the document plan and
transcript timestamps. `compose` lists them on every site index and on the project hub.


### Embedded Relate index

Set the storage section of a separate runtime configuration to:

```toml
[storage]
backend = "relate"
path = "data/code.rl"
```

Retain the embedding and indexing settings from the example configuration. Relative graph paths resolve beside the runtime configuration. Relate needs no running database server. Use a distinct private graph per project and run `chaos --config <config> migrate`, then `index` for each configured repository. The model revision, dimensions and strict embedding inputs continue to determine cache identity.

A successful index, add or reindex publishes a completed graph generation atomically. A reader sees one published generation for its entire tool call. Competing writers serialize using a file lock beside the graph. An interrupted write leaves the previous generation readable and the next writer clears its abandoned staging file. Back up the published `.rl` file as a complete file. The `.chaos-writer.lock`, `.chaos-pending.rl` and temporary `.chaos-compact` directory are runtime artifacts.

Relate bundles can retain obsolete pages after a checkpoint. A changed publication establishes a compact baseline when no trusted size history exists and the staged file reaches 32 MiB. Subsequent compaction runs only after growth of at least 16 MiB and 2.5 times that baseline. This allows a normally compacted graph to allocate a second live snapshot and reuse its free pages after small updates. The writer clones the closed staging graph into a private temporary directory, verifies the copy opens, and publishes the smaller complete file. The writer lock stores only an advisory size record. An old or missing record has no effect on graph correctness, and the published `.rl` file alone is sufficient for backup or restore. See [logical restore verification](docs/restore-verification.md) for checking archived and repacked graph contents.

Existing PostgreSQL configuration files remain supported for migration comparison and rollback. PostgreSQL vectors from versions that allowed silent truncation must be regenerated with the strict current embedder. Compare source-evidence retrieval, graph contents and memory usage on the same Git commits before switching agents to a new graph.

## The six code tools

See [source-qualified feature retrieval](docs/source-scope.md) for exact source paths,
ambiguous filenames, and implementation evidence under a fixed token budget.

Every tool is a CLI subcommand (`chaos <name>`) and an MCP tool (`chaos_<name>`) with the same
arguments. `--repo` takes an alias from `chaos.toml` or a path; it defaults to the current
directory.

| Tool | What it does | Key arguments |
| --- | --- | --- |
| `index` | Full index: extraction → import/call resolution → contextual chunks → embeddings → feature communities → summaries. Run once per repo. | `repo`, `--dry-run` (CLI only) |
| `reindex` | Bring the index up to HEAD: the same git delta as `add` plus the files that import or reference a changed file. No-op when HEAD is the stamped commit and nothing is uncommitted. `force` runs a full index. Unchanged embedding inputs keep their vectors, including line-only moves. A changed model revision refreshes missing embeddings even at the same HEAD. | `repo`, `force` |
| `add` | Incremental index of the git delta since the last stamped run: the diff from the stamped commit to HEAD, files uncommitted now, and files uncommitted at the stamp (`--since REF` adds REF..HEAD). Content-equal files are skipped, removed ones purged, only new chunks embedded. Use after every edit, commit, pull or checkout. | `repo`, `since` |
| `feature` | Answer one feature question from the index, without reading source. Returns feature summaries, code excerpts with line ranges, a 1-hop graph, env vars / HTTP routes / MCP tools involved. Persists the answer as a page with a visual feature map. With `repos`/`all_repos`, answers across the project's repos on one page with cross-repo links. A question naming a GraphQL field (`Mutation.createLab`), or the `entry` argument, starts the answer at that field: SDL, registration, resolver, the calls behind it, and its callers. | `question`, `repo`, `repos`, `all_repos`, `project`, `budget_tokens` (1000–16000, default 6000; across repos, split evenly between them), `persist`, `entry` |
| `compose` | Write the feature website of a repo: an index page plus one page per feature community. Hash-gated per page. | `repo`, `out`, `limit` |
| `correlations` | Feature correlations. Intra-repo: features sharing files or symbols. Cross-repo (from `chaos.toml`): `package_dep`, `http_route`, `graphql_field` and `contract_abi` links, consumer → provider, with evidence and confidence. | `project`, `repos`, `min_confidence` (default 0.5) |

CLI-only plumbing: `migrate [--reset]`, `doctor`, `mcp`, `mcp-shared --socket <path>`, `mcp-proxy --socket <path>` (Unix), `help`.

For a feature question containing a standalone identifier such as
`initializeAccount`, `_validateUserOp` or `replace_repo`, both storage backends
look up case-sensitive graph declarations across the repository. Up to four
distinct identifiers are considered, with up to three matching declarations
per identifier. The earliest code chunk of each selected declaration leads
the excerpts with `why: ["declaration", ...]`. Matching source files also
enter the hybrid retrieval scope. Distinct declarations with the same name
remain separate, and source paths precede test and fixture paths among the
bounded candidates. An existing GraphQL entry keeps its separate trace
behavior. Declaration excerpts use the ordinary response token budget.

Terms used throughout: a **chunk** is one unit of code (usually one function/type) stored with a
context header and an embedding; a **community** (also called a *feature*) is a cluster of
symbols that call and import each other more than they touch the rest of the graph; a
**content hash** is the SHA-256 of a piece's own input. A chunk, a file, a feature summary and a
generated page are each stored under the hash of exactly what they are made from, so an
unchanged piece is recognised and its embedding (or page) is reused. Exact source headers and excerpts keep their location and content hash. The embedding input retains contextual fields and source text while dropping the generated line range. The cache key includes the input fingerprint, provider, input-format version, effective model identity and vector dimensions. Ollama resolves the installed model digest. OpenAI uses the configured model ID and optional explicit `revision` (`CHAOS_EMBED_REVISION`) because it supplies no equivalent model digest. Set or bump that revision when changing an aliased OpenAI model.

## Multi-repo projects: `chaos.toml`

A project is a plain file next to the repositories, not a database entity. Chaos finds the
nearest `chaos.toml` above the current directory (or takes `--project <path>`).

```toml
name = "molecule"

[[repos]]
alias = "api"
path = "../api"        # absolute, or relative to this file

[[repos]]
alias = "web"
path = "../web"
```

Then `chaos index --repo api`, `chaos index --repo web`, `chaos correlations`.

## Register as an MCP server

Chaos speaks MCP over stdio (newline-delimited JSON-RPC). Point your agent at the release binary
directly; never `cargo run`. A project-scoped `.mcp.json` for Claude Code:

```json
{
  "mcpServers": {
    "chaos-substrate": {
      "type": "stdio",
      "command": "/absolute/path/to/chaos-substrate/target/release/chaos",
      "args": ["--config", "/absolute/path/to/chaos-substrate/chaos-substrate.toml", "mcp"],
      "env": { "DATABASE_URL": "postgres://chaos:chaos@localhost:54329/chaos_substrate" }
    }
  }
}
```

A copy with env-var placeholders lives in `docs/claude_code_mcp.example.json`. One-liners for
other agents (replace `<abs>` and `<cfg>` with absolute paths):

- Claude Code: `claude mcp add chaos-substrate -- <abs>/target/release/chaos --config <cfg> mcp`
- Codex: `codex mcp add chaos-substrate -- <abs>/target/release/chaos --config <cfg> mcp`
- Windsurf (`~/.codeium/windsurf/mcp_config.json`) and OpenCode (`~/.config/opencode/config.json`)
  take the same `command` + `args` shape; see RUNBOOK.md.

### Optional shared local MCP runtime (Unix)

When several agents query the same Relate code database, start one shared
service per configuration and project. Use a short socket path in a private
directory owned by your user (mode `0700`).

```sh
mkdir -p "$HOME/.chaos-mcp"
chmod 700 "$HOME/.chaos-mcp"
chaos --config /absolute/path/chaos-substrate.toml mcp-shared --socket "$HOME/.chaos-mcp/code.sock"
```

Keep that command running. Register the same release binary with each agent,
using arguments `["mcp-proxy", "--socket", "/absolute/path/.chaos-mcp/code.sock"]`.
For Claude Code, the wrapper can register that proxy explicitly:
`CHAOS_BIN=/absolute/path/to/chaos CHAOS_MCP_SOCKET=/absolute/path/.chaos-mcp/code.sock bin/chaos claude-code-add project`.
The shared service determines the backend and project. For direct Relate
registration, set `CHAOS_CONFIG` to the Relate configuration and omit
`CHAOS_MCP_SOCKET`.
The proxy exchanges the usual stdio MCP messages through the owner-only
local socket and exits if its shared service stops. The shared host owns the configuration and environment. Each proxy sends its
own working directory for omitted repository and relative path arguments.
Explicit repository paths and project aliases are supported.

The shared service opens a single read-only code generation lazily and
reuses it across clients. On atomic database publication, subsequent
requests open the new generation while active reads finish against their
existing one. Before staging a write, the service releases its idle
generation. The daemon retains the read generation while idle between
queries. A restarted service recovers its stale socket after acquiring
its own socket lock. An existing ordinary MCP registration continues to
use the `mcp` command.

The shared service can also route requests across distinct project graphs
with one private socket. Declare each Relate configuration and its project
manifest in a registry (paths relative to the registry file):

```toml
[[scopes]]
config = "molecule-preview.toml"
project = "/absolute/path/molecule/chaos.toml"

[[scopes]]
config = "another-project.toml"
project = "/absolute/path/another/chaos.toml"
```

```sh
chaos --routes /absolute/path/routes.toml mcp-shared --socket "$HOME/.chaos-mcp/code.sock"
```

The same registry works for the CLI and direct stdio MCP. The wrapper uses
`~/.config/chaos-substrate/routes.toml` if it exists and no `CHAOS_CONFIG`
is specified; `--config` continues to select a particular store. When the
default registry has a running owner-only socket at
`~/.local/share/chaos-substrate/global/mcp.sock`, the wrapper uses the existing
shared host for `mcp` and Claude Code registration. An explicit
repository path can select any registered project, and repeated aliases are
resolved within the client's project. A multi-repository call selects one
project graph, so requests spanning distinct graphs need separate calls.
Exact repository history requests use the identified source scope; wider
history queries return bounded results from the registered graphs. Add new
repositories to the appropriate project manifest and restart the shared host
to refresh its registry. The existing `--config` option can create a new
project independently.

The server exposes `chaos_index`, `chaos_reindex`, `chaos_add`, `chaos_feature`,
`chaos_compose`, `chaos_correlations`, and `chaos_history`, and returns the agent
guide in its `initialize` response.

## Contextual chunking

Every symbol tree-sitter extracts becomes one chunk: a short `//` context header (path, language,
line range, enclosing container, module, kind, name, what it uses and calls, the first line of its
doc comment) followed by the symbol body. The header is what makes a chunk retrievable on its own
and is part of its content hash. A unit larger than 6000 UTF-8 bytes is split along its AST child
statements into segments of at least 400 bytes; adjacent segments are embedded with the
configured encoder and merged while their cosine similarity is at least 0.82 and the merge stays
under 4500 bytes, so parts follow meaning rather than a fixed line count. If the embedder
fails, the unit falls back to a plain line split. Each file also gets one `file_head` chunk for
imports and top-level statements no symbol owns; a head over 1500 bytes becomes `part i/n`
chunks (a test file keeps only the first).

`CHAOS_CHUNK_POLICY=ast` is an optional deterministic policy for oversized symbols. It packs
adjacent complete AST segments within the same source-byte target and skips the extra boundary
embedding calls. The usual chunk embeddings and full contextual headers still participate in
feature retrieval. The default remains the semantic merge, including the existing
`CHAOS_SPLIT_COS` threshold override. The threshold applies only to the semantic strategy.
Set `CHAOS_CHUNK_POLICY=semantic` or remove the option to
return to that strategy. A policy change reprocesses unchanged sources once through `add` or
`reindex`; unchanged chunks can reuse their cached embeddings.

The byte caps guide chunk construction. The embedding provider enforces its own token budget:
Ollama requests use `truncate: false`. A context-rejected batch is narrowed to the offending
input. Its source is split at UTF-8 and nearby source-line boundaries, retaining the context
header and precise line ranges, and the smaller chunks and complete vectors replace that chunk
in one database transaction. Joined file heads record fragment positions for this purpose.
A provider failure or an indivisible oversized input leaves the indexing run incomplete for
retry, without accepting a truncated vector.

After upgrading from an earlier Ollama index, run `chaos migrate` and `chaos reindex` for each
indexed repository. The strict embedding model key is versioned separately from the model name
sent to Ollama. Migration marks affected stamps incomplete so earlier truncating vectors cannot
be reused by the new code. A legacy joined file head without fragment positions can be recreated
with `chaos reindex --force` if it exceeds the provider context limit.

## Generated pages

- `docs/features_memory/<slug>.html`: one page per `feature` answer.
- `docs/features_memory/site/`: the `compose` website (`index.html` + `features/<slug>.html`).
- `docs/features_memory/correlations.html`: the `correlations` report (next to `chaos.toml` for a
  project, inside the repo otherwise).

Every page embeds its manifest as JSON (`id="chaos-manifest"`) and is content-hash gated: an
unchanged index re-writes nothing.

## Validation

```sh
cargo fmt --check
cargo test
cargo clippy --all-targets --all-features -- -D warnings
```

See ARCHITECTURE.md for the layering and the pipeline, RUNBOOK.md for operations and
troubleshooting. Licensed under Apache-2.0.


### Historical provenance

The compact history store can accompany either code backend. Set `storage.history_path = "data/history.rl"` in the runtime configuration. The Relate code backend defaults to an adjacent `<code-file>.history.rl` file. Git and the authenticated GitHub CLI collect commit ancestry, PR and issue metadata, source titles and observed links. Full descriptions and comments are processed transiently for explicit references. History requires no embeddings.

```sh
chaos --config project-runtime.toml --project chaos.toml history-sync --all-repos
chaos --config project-runtime.toml history-query '{"kind":"file","repository":"owner/repo","path":"src/api.ts"}'
chaos --config project-runtime.toml history-query '{"kind":"reference","workspace":"workspace","identifier":"EX-42","explicit_only":true}'
```

Use `history-sync --full` to reconcile the full visible source set. The default refresh is incremental. `history-import <batch.json>` accepts an array of normalized source-backed batches with generation checks; each repository batch publishes independently, so an interrupted multi-repo import can be retried. Use `chaos_history` in MCP with the same typed `query` object and an optional result limit of 20. [History provenance model](docs/history-provenance.md).
