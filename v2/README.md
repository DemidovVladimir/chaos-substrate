# chaos-kb

A personal knowledge base for agents: short facts about you, such as how you like to
communicate, your medication, your licences or the rules of a project. Any agent that speaks MCP
can look them up before it works, and store what you tell it.

Version 3 keeps the facts in [Relate](https://relatedb.ai), an
embedded graph database, instead of Markdown notes with an embedding index. It needs no Ollama, no
embedding model and no server of its own.

```text
 agent ── MCP ──▶ chaos-kb ──▶ .chaos-kb/facts.rl      the original: facts, search words,
                     │                                 things, links, earlier versions,
                     │                                 full-text index
                     └───────▶ Car.md, Health.md, …    a Markdown copy, written after
                                                       every change
```

[Illustrated manual](site/index.html) · Open the local HTML file in a browser for ten worked examples.

## How it works

- **Fact**: one entry, a full sentence that is clear on its own, under a topic such as `Health` or
  `Car > Oil`.
- **Search words**: 5 to 15 more words stored with a fact, for what someone would look for when
  it matters. "Allergic to penicillin." gets `antibiotic medicine drug doctor prescription`. The
  agent that stores the fact writes them.
- **Things and links**: each fact names the things it is about, such as `Agreement: Gym` and
  `Account: Nordbank account`, and the links it states between them, such as
  `Gym PAID_FROM Nordbank account`. `things` gives an agent every link and fact of a thing, so it
  can go from one to the next. Things and links live only in facts: they go when the last fact that
  names them goes.
- **The ontology** is the list of 10 kinds of things and 19 relations, with the kinds each relation
  may join. What does not fit is refused with an error that says what does: a membership cannot be
  `PAID_FROM` a company, one name cannot be an account in one fact and a company in another, and
  one agreement is not paid from two accounts. `RELATED_TO` joins anything, so no fact is kept out.
  The list is in `src/domain/ontology.rs`; `remember` describes all of it to the agent.
- **Search** compares words, not meanings. The agent turns your question into words the fact may
  contain, and Relate ranks the facts that hold any of them, in their text, topic, search words or
  earlier versions. English word forms match each other (`changing` finds `change`); `word*`
  matches any ending. So the language knowledge sits in the agent you already use, not in a second
  model on your machine.
- **Earlier versions**: when a fact changes, the new text replaces the old one, and the old one is
  kept with the date it ended. A search that hits the old text returns the current fact.
  Each current fact uses one result slot and ranks by its best match across its versions.
- **Same words, one fact**: two texts are the same fact when their words are (a BLAKE3 hash of the
  text without case, spacing, quotes, brackets and sentence punctuation). `Blood type: A+` and
  `Blood type: A-` stay different.

## Decide what to keep

Before calling `remember`, identify one confirmed statement that affects a future
decision. For example, “Well, I think we might move the build. Anyway, for the
Kite project, never deploy on Fridays unless the incident lead approves.”
Keep **Kite deployments on Fridays require the incident lead's approval.**
Drop the proposed move. A question or a guess alone produces no fact.

1. Choose the right instance. Search for the subject and the old value. Use
   `check` for the exact current text and its metadata. Equivalent wording
   usually needs no write.
2. Keep the actor, condition, exceptions, time, units and exact identifiers.
   Split independently changeable statements. Never shorten by cutting off a sentence.
   Keep credentials and raw conversations out of the database.
3. Reuse names and a topic. Add only useful search terms and links the source
   supports. For a correction, pass the old text as `replaces` and restate all
   current things and links. Inspect `dropped_links` and any warning.
4. Verify with a question phrased differently. If two sources conflict and the
   newer statement is ambiguous, leave both the current fact and its history intact.

These are instructions for the agent. The database checks structure and exact
duplicates. It cannot establish truth or remove filler. `import` copies blocks
of Markdown, including long tables. Use it only for reviewed notes.

## Install and use

You need Rust 1.99.

```sh
cargo install --path .                # installs the `chaos-kb` binary, over a 2.x one
mkdir -p ~/Facts                     # start with an empty folder
export CHAOS_KB_VAULT=~/Facts
chaos-kb import ~/Notes               # optional: take in a folder of Markdown notes
chaos-kb remember "I change the engine oil every 10 000 km." \
  --words "service garage maintenance motor interval" --about "Object: Car" --topic "Car > Oil"
chaos-kb search "car service oil garage"
chaos-kb things Car                   # its links and every fact about it
chaos-kb dashboard                    # the web page: http://127.0.0.1:7341
```

The commands that work on facts print JSON. After a correction, `search` can return

```json
{
  "facts": [
    {
      "topic": "Car > Oil",
      "text": "I change the engine oil every 15 000 km.",
      "replaced": ["I change the engine oil every 10 000 km."]
    }
  ]
}
```

### From an agent (MCP)

`chaos-kb mcp` serves the tools over MCP (stdio, newline-delimited JSON-RPC 2.0). For Claude Code:

```sh
claude mcp add chaos-kb -- chaos-kb --vault ~/Facts mcp
```

Other clients take the same command and arguments in their MCP config. When it starts, the server
tells the agent when to search, how to choose the words and how to store a correction.

### Several knowledge bases

Name each one with `--vault NAME=PATH`, as often as you need:

```sh
claude mcp add chaos-kb -- chaos-kb --vault personal=~/Facts --vault work=~/work/facts mcp
```

The first is the default; `--instance NAME` (or `CHAOS_KB_INSTANCE`) makes another one the
default. Every tool but `instances` takes `instance` for one call, and with several knowledge
bases every report names the one that answered. A name holds only ASCII letters, digits, `_` and
`-`; when the text before the first `=` is not a name, the whole value is a path. A path may start
with `~/` after `NAME=` too. `CHAOS_KB_VAULT` takes one value, in either form.

### MCP over local HTTP

Clients that need Streamable HTTP can use `mcp-http`. It serves the same nine tools
from one vault named `personal`, binds to IPv4 loopback, and answers JSON RPC at
`/mcp`. The supported [MCP transports][http-spec] are 2025-11-25 and 2025-06-18.
Use `POST` with `Content-Type: application/json` and
`Accept: application/json, text/event-stream`. After initialization send the selected
`MCP-Protocol-Version` with every request. The server responds with JSON and accepts
notifications with HTTP 202. It returns 405 to an authenticated SSE GET.

Make a different 32-byte random token for each connector. For example, generate a
64-character secret using `openssl rand -hex 32`. Set the connector's
`Authorization` request header to `Bearer <secret>`. Hash the exact 64 characters
with BLAKE3. For example, pass them without a trailing newline to `b3sum --no-names`.
Put only the hashes, one per line, in a private file outside the vault.

```sh
chaos-kb --vault "personal=$HOME/Facts" mcp-http --tokens "$HOME/.chaos-kb-http-tokens"
```

The local URL is `http://127.0.0.1:7342/mcp`. Replace the hash file atomically to
add a connector or revoke its token. The server checks that file for every request.
Only the local authority is accepted in `Host`. When using a separate HTTPS tunnel,
configure it to send the local authority, such as `127.0.0.1:7342`. Validate the
connector against an isolated test vault before using live data. See the
[Claude connector setup][claude-connector].

[http-spec]: https://modelcontextprotocol.io/specification/2025-11-25/basic/transports
[claude-connector]: https://claude.com/docs/connectors/custom/add-unlisted

## Dashboard

`chaos-kb dashboard` serves one web page on this machine only, at `http://127.0.0.1:7341`
(`--port` picks another port). It shows every fact by topic with its search words, things, links,
date and earlier versions, all things by kind, and how many facts lack words or things. You can add, change and remove
facts and try a search as an agent would. Changes made by agents show up within four seconds.

The page calls the same tools as an agent, with `POST /api/tools/kb_<tool>`. The server answers
only requests addressed to `127.0.0.1:<port>` or `localhost:<port>`, and its tools refuse posts
from any other web page, so a site open in the same browser can neither read nor change your
facts. The page loads nothing from the internet.

### Back up the databases

Create a private destination directory, then run:

```sh
mkdir -m 700 ~/kb-backups
chaos-kb --vault personal=~/Facts --vault work=~/WorkFacts backup ~/kb-backups
```

The command copies the original database file of each configured instance and
verifies that it opens. A complete snapshot appears as `snapshot-<UTC epoch seconds>-<suffix>`.
The JSON report gives its path and verified fact counts. A missing or unreadable
database fails the backup and preserves previous snapshots. Each file is copied
independently, so writes arriving between copies can appear in different snapshots
across instances. Use a scheduler to run this command daily.

To verify a restore, copy the named instance folder from that snapshot to a new
folder, point `--vault` at the copy, run `topics` and check a known fact. The snapshot
contains the database and its history. Generated Markdown pages can be recreated
by a subsequent write. Use a separate device for protection against disk failure.

### Taking in Markdown notes

`chaos-kb import FOLDER` reads a folder of notes and never writes to it. Each top-level list item,
paragraph, table, quote or code block becomes one fact, under the topic its file and headings name:
`Car.md`, heading `Oil`, gives `Car > Oil`. An ordered list stays one fact, and so does a paragraph
that ends with `:` together with the list after it. Hidden files, links and HTML comments are left
out; files whose path cannot be a topic are listed as `skipped_files`.

The same folder can be imported again to take in what was added to it. What is stored already stays
as it is, and a text that a newer version replaced does not come back. A text that you removed with
`forget` does: nothing of it is kept, so chaos-kb cannot know it.

A folder of chaos-kb 2 (it holds `.chaos-kb/index.redb`) is taken in the same way, into a new
folder. As a knowledge base of its own it is refused, so an app with old settings gets an error and
not an empty knowledge base.

Imported facts have no search words and no things, so plain searches miss more of them. `topics`
shows how many there are. Ask your agent to `read` each topic and `remember` its facts again with
words, things and links: the fact stays, and gains them. Then have it look through `things` and
join what was stored under two names with `rename`.

## Tools

This reference is generated from the command-line definition. `cargo test` fails when it is out
of date.

<!-- tools:start -->
### `kb_search` · `chaos-kb search`

Find facts by words, best match first, at most 20: each with its topic, its text and, when it changed, what it said before. Any of the words may match, in the fact, its topic, its search words or an earlier version. The fact that matters is often not among the first ten: read them all

| arg | type | description |
|---|---|---|
| `words` (required) | string | Words the fact may contain, not the question: for "Who covers the car if I crash?" pass `car vehicle insurance insurer insured policy accident cover`. `word*` matches any ending |
| `instance` | string | Knowledge base to use, by name; without it, the default. `instances` lists the names and marks the default |

### `kb_remember` · `chaos-kb remember`

Store one confirmed, durable fact per call. Skip guesses, possible plans, progress reports and chatter even in a mixed message. If nothing qualifies, do not call this tool. The same words are stored once (case, spacing and punctuation aside): `stored` is then false, and the stored fact gains the search words, things and links it lacked. `new_things` are the ones no fact named before: when `similar` shows the same thing under another name, make the two one with rename. `dropped_links` are links of the replaced version that the new one does not state: when one still holds, store the same text again with it. An error means nothing was changed

| arg | type | description |
|---|---|---|
| `about` (required) | list of strings | What the fact is about: each thing as `Kind: Name`, such as `Agreement: Gym` or `Account: Nordbank account`, or by its name alone when it is stored already. Give every person, company, contract, device, project or place in the fact, under the name the facts use. `Person: I` is the user: enough alone when the fact names nothing else. The kinds are `Person` (a human, a pet or an AI persona), `Organization` (a company, authority, school, bank or team), `Project` (work with a goal: a product, a repository, a move, a trip), `Object` (a physical thing: a car, a phone, a server, a medicine), `Account` (a bank account, card, login or wallet), `Agreement` (what binds two sides or is paid regularly: a contract, insurance, subscription, membership, loan, fee or tax), `Service` (software or a website: an app, API, tool, operating system, programming language or domain), `Place` (a country, city, address or room), `Document` (a file, letter, certificate, licence or page), `Concept` (anything else: a skill, illness, habit, rule or topic) |
| `text` (required) | string | One short, standalone fact. Preserve scope, exceptions, negation, dates, units and exact identifiers. Omit filler, speculation, secrets, transcripts and logs |
| `words` (required) | string | 5 to 15 words that are not in the text but that someone would search for when the fact matters: synonyms, the general term, and the tasks it should change (for "Allergic to penicillin.": `antibiotic medicine drug doctor prescription infection allergy`). In English, and also in the language of the fact |
| `instance` | string | Knowledge base to use, by name; without it, the default. `instances` lists the names and marks the default |
| `links` | list of strings | How the fact says its things relate, each as `Name RELATION Name`, such as `Gym PAID_FROM Nordbank account`. Only what this fact says and what holds now. The relations, with the kinds they join, are `FAMILY_OF` (Person → Person), `WORKS_AT` (Person → Organization/Project, now), `WAS_AT` (Person → Organization/Project, a past job or a school), `PROVIDED_BY` (Object/Account/Agreement/Service/Document → Person/Organization), `PAID_FROM` (Agreement → Account), `PAID_INTO` (Agreement → Account), `RUNS_ON` (Project/Service → Object/Service), `CONNECTED_TO` (Object/Account/Service → Object/Account/Service), `OWNS` (Person/Organization → Object/Account/Organization/Project/Service/Place/Person, a Person only when it is a pet), `HAS` (Person/Organization/Project/Object/Place → Agreement/Document/Concept), `USES` (Person/Organization/Project/Service/Object → Project/Object/Account/Service/Document/Concept), `RESPONSIBLE_FOR` (Person/Organization → anything), `COVERS` (Agreement → anything), `APPLIES_TO` (Agreement/Document/Concept → anything), `LOCATED_IN` (anything → Place/Object/Service), `PART_OF` (anything → anything), `DEPENDS_ON` (anything → anything), `REPLACES` (anything → anything), `RELATED_TO` (anything → anything, when no other fits) |
| `replaces` | string | The stored text that this fact makes wrong, in its stored words. It is kept as an earlier version. Given the fact's own text, this sets its topic, things and links anew, for example to take a wrong link back; `check` shows the ones it has. Its search words stay when `words` is empty |
| `topic` | string | Where it belongs, as `Topic` or `Topic > Section`, such as `Health` or `Car > Oil`. Use one that `topics` lists when it fits. Without it: the replaced fact's topic, else `Inbox` |

### `kb_forget` · `chaos-kb forget`

Remove a fact for good, with its earlier versions, or one earlier version of a fact. Only a text with the same words goes (case, spacing and punctuation aside); `removed` is empty when there is none. To correct a fact, use remember with `replaces` instead

| arg | type | description |
|---|---|---|
| `text` (required) | string | The fact in its stored words, as `search` or `read` return it |
| `instance` | string | Knowledge base to use, by name; without it, the default. `instances` lists the names and marks the default |

### `kb_check` · `chaos-kb check`

Is this very fact stored? `known` is true only for the same words (case, spacing and punctuation aside), and `fact` is then all that is stored with it, also its things and links. Otherwise `facts` holds the stored facts that share the most words: read them, one may say the same, or the opposite

| arg | type | description |
|---|---|---|
| `text` (required) | string | The fact |
| `instance` | string | Knowledge base to use, by name; without it, the default. `instances` lists the names and marks the default |

### `kb_things` · `chaos-kb things`

Follow how things relate. With names: each thing's links to other things, such as `Gym PAID_FROM Nordbank account`, and every fact about it or that names it. Use it when a task needs everything about a person, contract, device or project, or what depends on it, and call it again with the names in the links. Without names: the names of all things, by kind

| arg | type | description |
|---|---|---|
| `instance` | string | Knowledge base to use, by name; without it, the default. `instances` lists the names and marks the default |
| `names`, or `name` | list of strings | Names of things, like `Nordbank account`. Pass several at once |

### `kb_rename` · `chaos-kb rename`

Give a thing another name or kind, in every fact about it; the texts of the facts stay. When another thing has that name already, the two become one (`merged`). An error means nothing was changed

| arg | type | description |
|---|---|---|
| `name` (required) | string | The thing's stored name |
| `to` (required) | string | Its new name, or `Kind: Name` to change the kind too |
| `instance` | string | Knowledge base to use, by name; without it, the default. `instances` lists the names and marks the default |

### `kb_topics` · `chaos-kb topics`

The table of contents: every topic with its number of facts, and how many of those were stored without search words or without things

| arg | type | description |
|---|---|---|
| `instance` | string | Knowledge base to use, by name; without it, the default. `instances` lists the names and marks the default |

### `kb_read` · `chaos-kb read`

Every fact of the topics given and of the topics below them, with what it said before. For a task that touches a whole topic; to find single facts, use search

| arg | type | description |
|---|---|---|
| `topics` (required), or `topic` | list of strings | Topics as `topics` lists them, like `Car` or `Car > Oil` |
| `instance` | string | Knowledge base to use, by name; without it, the default. `instances` lists the names and marks the default |

### `kb_instances` · `chaos-kb instances`

The configured knowledge bases: each one's name and folder, with `"default": true` on the one a call uses when it names no `instance`. Opens nothing

### Settings

| flag | env var | default | description |
|---|---|---|---|
| `--vault` | `CHAOS_KB_VAULT` |  | Folder of the knowledge base, as PATH or NAME=PATH. It holds the database, in `.chaos-kb`, and its Markdown copy. Repeat it to serve several knowledge bases. A bare PATH gets the name `default`. Calls use the first one unless `--instance` names another |
| `--instance` | `CHAOS_KB_INSTANCE` |  | Knowledge base to use, by name; without it, the default. `instances` lists the names and marks the default |
<!-- tools:end -->

## Your data

- **The database is the original**: `<folder>/.chaos-kb/facts.rl`, one file. Everything stays on
  your machine; chaos-kb opens no connection to anywhere.
- **The Markdown copy** is written after every change, next to the database: one page per topic,
  readable in Obsidian or any editor, with each fact's search words, things and links in comments.
  Changes made in these pages are overwritten. The copy holds the current facts, not dates and
  earlier versions. chaos-kb only rewrites or deletes pages that start with its own mark, so a
  note of yours in the same folder is safe; when a topic needs its place, the report carries a
  `warning`.
  Case variants of a topic share one generated page. Its filename can retain its earlier case.
- **A lost or broken database** is made again from the copy: move `facts.rl` away, then run
  `chaos-kb import <folder>` on the knowledge base's own folder. While the database is missing and
  its copy is there, every other command refuses to work, so that nothing overwrites the copy.
- **A change is made whole or not at all.** Each one writes a new database file, which then takes
  the old one's place in one step. So nothing of a forgotten fact stays in the folder. An error
  means nothing was changed. When only the Markdown copy could not be written, the report says so
  as `warning`, and the next change writes it again.
- **Many sessions at once** share one knowledge base without a server: each call opens the file
  and closes it. Writers take turns through `.chaos-kb/lock`; readers never wait for them.
  Topic reads select the requested hierarchy before loading its earlier versions. Thing reads
  seek known names, load their links and scan current texts for exact mentions. Earlier versions
  are loaded only for the returned facts. A missing name also consults the names catalogue for
  suggestions. Each answer uses one published snapshot. The [scoped read measurements](../docs/scoped-fact-reads.md) compare complete MCP responses, latency, CPU and memory.

## How well it finds

Measured on 714 invented facts with search words, 34 questions that have an answer, words chosen by
an agent (Claude Sonnet) that had seen neither the facts nor the answers:

| facts returned | questions whose facts are all among them |
|---|---|
| 5 | 28 of 34 |
| 10 | 29 of 34 |
| 20, what `search` returns | 33 of 34 |

The number is fixed. When agents could choose it, they asked for 5 to 10 facts and missed ones that
stood further down.

The table is for one search per question. An agent searches again when it finds nothing: a second agent, with
only the help text, answered 52 of 52 questions on this base, 8 of them with "not stored".

Twenty facts are about 2,500 characters. The set is small and invented, so a difference of one or
two questions means nothing. On it, these changes were tried and did not help: merging in a second
ranking by word pieces, weighting rare words more than Relate does, and adding facts that share a
name with the first hits.

With real notes (314 facts) and one Claude Code session per request, 2.2.0 scored 96 and this
version scored 98 out of 102 needed points.


On a separate held-out fixture of 32 invented facts, word search with agent-generated contextual
keywords and four native Relate vector variants each supported all 17 answerable questions and
correctly abstained on all 10 missing answers. Contextual word search uses the existing local
snapshot. The vector trial required extra storage and a running model. The
[recall evaluation](tests/fixtures/native-recall.md) records the results and the reproduction steps.

Things and links were measured on the same facts, with 14 questions that need several linked facts,
asked twice: 118 of 120 points with them and 119 without, 69 and 67 calls, 395,174 and 415,956
characters to read. These results show no clear gain in answer quality.
The rules also affect writes. In a test with six messages about invented facts, the rules
stopped wrong kinds and wrong links, and agents (Claude Sonnet and Haiku) corrected them from the
error text. Both then answered "what must I move if I close the account" and "what stops when the
NAS is off" right, the second over two links. Haiku left one wrong link: the rules see only whether
a link is allowed, not whether it is true.

## Speed

The release build on an Apple M4, medians over MCP, with invented facts that have things and links:

| | 714 facts | 4,998 facts |
|---|---|---|
| `search` | 11 ms | 65 ms |
| `things` with names | 14 ms | 98 ms |
| `remember`, with the Markdown copy | 96 ms | 402 ms |
| size of the database | 1.1 MB | 7.4 MB |

The `check` tool seeks the indexed normalized fingerprint and reads the matching fact’s metadata.
A miss searches for lexical alternatives in the same snapshot, so a concurrent write cannot split
the exact result and its suggested alternatives across versions.

The program is 22 MB. The time to write grows with the number of facts, because each change writes
the whole file.

## Development

Rules for changing the code, and the commands that validate it, are in [AGENTS.md](AGENTS.md).
