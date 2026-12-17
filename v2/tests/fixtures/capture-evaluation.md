# Fact capture evaluation

Run on 17 December 2026 against chaos-kb 3.0.0 and Claude Haiku 5.5. The [synthetic corpus](capture.json) contains 60 messages in development and evaluation splits of 30 each. Each split contains six examples per action. The corpus includes temporary progress, paraphrases, quoted instructions, missing qualifiers, corrections, mixed languages and full identifiers.

## Extraction

Both arms used fresh Claude Code sessions in batches of five, with built-in tools and MCP servers disabled. Each batch supplied messages, the corresponding stored sentence when present, and an output schema for the decision, proposed sentences and exact text to replace. The baseline shared the same task and schema as the guided arm. The guided arm also received the instructions from the MCP initialization result and the `kb_remember` tool and text parameter descriptions from `tools/list`. Pin the model with `--model claude-haiku-5-5` and request structured output with `--output-format json --json-schema`. Run from a temporary directory with `--no-session-persistence --tools '' --strict-mcp-config --setting-sources ''`.

The label `add` creates an independent fact. `replace` specifies an exact current sentence and its revision. `duplicate` suppresses a write for equivalent content. `defer` marks a potential change that needs evidence or clarification. `skip` discards input with no useful durable claim.

A reviewer compared the proposals with the input and the expected claims. Precision counts supported, durable proposals that preserve the scope and conditions, divided by all proposed sentences. Recall counts required claims preserved in the proposals, divided by the reference claims. A reference claim can be represented by two supported sentences.

| Split | Instructions | Correct action | Claim precision | Claim recall | Proposed characters |
|---|---|---:|---:|---:|---:|
| Development | Baseline | 27/30 | 13/14 | 12/13 | 843 |
| Development | Guided | 27/30 | 13/13 | 12/13 | 776 |
| Evaluation | Baseline | 30/30 | 13/15 | 13/14 | 1,103 |
| Evaluation | Guided | 30/30 | 13/15 | 12/14 | 988 |

Observed errors and scoring examples:

- Both arms omitted Glade's scope from a proposed preview rule in `add-08`. This sentence would apply the rule to unrelated projects.
- The guided arm used wording in `add-02` that made the Atlas tenant appear to expire after seven days. It lost the restriction to encrypted logs.
- The baseline turned Fougère's transient demo status into a proposed fact in `add-12`. It also proposed a one-off Pelican exception in `defer-07`.
- Both arms deferred the dated Bramble change in `replace-05`. The date and full identifier were supplied.
- No credential or duplicate was proposed. Both arms selected the exact prior text for all 11 proposed replacements. The experiment supplied the prior text to extraction, so this does not measure the ability to locate it.
- The guided proposals were shorter in total. The acceptance rate stayed the same on the evaluation split. The median model request took about 6.0 seconds with the baseline and 9.6 seconds with guidance for a batch of five. These times include client overhead.

## Retrieval

Seed a temporary database with the 36 sentences in the `prior` field, plus 48 unrelated short facts bearing common terms such as invoice, permission, log retention and recovery. Use one topic and one fixed set of search words for the entire seed. Capture proposals were never written. Run `chaos-kb search` for each `query` against that frozen data.

Compare the verbatim question with 5–15 query terms proposed by separate Claude Haiku sessions. For query rewriting pass only the case ID and query. Exclude the messages, known facts, and expected outputs. Count an exact prior-text hit anywhere among the first 20 facts as found. Count response characters using the complete CLI JSON, including whitespace. Keep retrieval scores independent of the extraction scores.

| Split | Query | Found at 20 | First result | Median response characters | Median search time |
|---|---|---:|---:|---:|---:|
| Development | Verbatim | 18/18 | 16/18 | 257 | 16.2 ms |
| Development | Rewritten | 18/18 | 15/18 | 365 | 11.7 ms |
| Evaluation | Verbatim | 18/18 | 17/18 | 315 | 18.1 ms |
| Evaluation | Rewritten | 18/18 | 17/18 | 652 | 19.7 ms |

The search timer covered a new CLI invocation for each query and excluded time spent rewriting it. The fixture facts had no revision history. This run did not measure peak memory or access across instances. Most queries include distinctive names, which can make a lexical lookup easier than requests phrased without names.

## Decision

Keep word search and the current capture guidance. This run provides no measured recall gain from a separate retrieval model, and several proposed sentences still require review. Before adding automatic writes, test more unnamed paraphrases and languages, verify that conditions stay attached to their subjects, and repeat the assessment on independent runs. Set an unattended-write acceptance rule for loss of scope, credentials, duplicate proposals and overwriting the wrong fact.

Run `cargo test --locked --test capture` to validate corpus shape and labels. The test uses the committed inputs and runs without a network connection. It does not replay model requests.
