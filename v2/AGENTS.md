# chaos-kb — rules for changing the code

chaos-kb is a personal knowledge base for agents: one fact per entry in an embedded Relate
database, found by words, with an automatic Markdown copy. What it does and how to use it is in
[README.md](README.md); this file holds only the rules for working on it.

## Rules

- **Layers** (enforced by the `layering` test in `src/lib.rs`): `domain` is pure and depends on
  nothing in the crate; `ports` on `domain`; `application` on `domain` + `ports`; `adapters`
  implement ports and never use `application` or `entry`; `entry` wires adapters into the
  application.
- **Test first.** Write the failing test, run it and see it fail for the right reason, then
  implement until it passes. Unit tests sit next to the code; `tests/e2e.rs` runs the real program
  over MCP.
- **One source per fact.** The clap definitions in `src/entry/cli.rs` are the only definition of
  the tools, their arguments and descriptions. MCP schemas and the README tool block are
  generated from them, and `cargo test` fails when the README block drifts (the failure prints the
  expected block). Agents get nothing but these texts, so they decide how well facts are stored and
  found: test a change to them with an agent that has not seen the code.
- **The ontology is one table**, `src/domain/ontology.rs`: kinds and relations, with the kinds each
  relation joins. Help texts, checks and database labels come from it. `graph::verify` checks every
  change inside `Facts::change`, so no writer can go around it. Removing or renaming a kind or a
  relation makes older databases unreadable: add, or convert them in the same change.
- **The database is the original**, the Markdown pages are a copy. Every write goes through
  `Facts::change` (lock, write a new file with every fact, swap, then the Markdown copy). Never
  change `facts.rl` in place: Relate 1.7.0 keeps removed texts in unused pages, and a process
  killed while it closes a file can leave one that does not open.
- **Relate is pinned** to one exact version. After raising it, run the kill test in `tests/e2e.rs`
  and open a database written by the version before.
- No `unsafe` (forbidden in `Cargo.toml`). Rust only. Never print, log or commit secrets.

## When behaviour changes

Update README.md in the same commit.

## Validate

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Illustrated manual

Open `site/index.html` locally. When behaviour changes, use `site/sources.toml` to
find affected chapters. Update those pages and their check dates in the same commit.
Keep `site/assets/nav.js` in reading order. Run the examples with invented data in
a temporary directory. The coverage and link checks in `tests/site.rs` run with
`cargo test`.
