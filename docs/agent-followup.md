# Bounded agent source follow-up

Use this policy in the active agent task context when answering a code question. Start with the user's question, the selected repository, the normal feature budget, `persist: false`, and `follow_up_hint: true`. The optional hint names a competitive implementation with truncated evidence. It adds one warning without changing the returned excerpts, code token allocation, retrieval calls, or storage. The default is `false`. No database migration or reindex is required by this retrieval change.

```json
{"question":"<user question>","repo":"<alias>","budget_tokens":2000,"persist":false,"follow_up_hint":true}
```

1. If the evidence establishes the requested value and scope, cite the exact source path and quoted code. If different plausible entities have distinct values and the question leaves identity open, report each grounded value and ask which applies. Retrieval rank, translated common nouns, and error labels alone cannot establish intent.
2. If a hint names an incomplete competitive source and the answer would exclude it in favor of a single value from another source, make one focused lookup using that exact path and the missing condition or use. If both relevant values are grounded already, clarify scope directly. If the first response covers the wrong operation, focus the follow-up on the missing property, action or symbol.
3. Use the initial budget for small follow-ups and at most twice that budget, capped at 16000, when a necessary return or condition is outside a truncated source window. Leave the hint disabled on the follow-up. Stop after two feature calls. An explicit missing-source warning is sufficient to abstain. Explain any remaining evidence gap.

The CLI equivalents are `chaos --repo <alias> feature "<question>" --budget 2000 --no-persist --follow-up-hint --json` and `chaos --repo <alias> feature "In <literal path>, what value does <symbol> return and how is it used?" --budget 4000 --no-persist --json`. The two-call limit is an agent policy. The feature tool itself performs one bounded retrieval per invocation.

## Measured comparison (22 December 2026)

Frozen set of 21 questions (15 synthetic and six actual project questions), including ambiguous entities, qualified long bodies, incorrect or absent source paths, and real permission conditions. Each case used a fresh Claude Haiku session with the actual Rust MCP tool through a scoped proxy, four concurrent sessions, read-only graph copies, and no source-file access. The baseline used the previous release. The final candidate used the compiled opt-in flag and the task-level policy. The copy digests were unchanged. A separate default-mode replay matched complete payload hashes for all 48 synthetic and 17 actual requests, with identical embedding counts and input tokens in each dataset.

| Measure | Previous workflow | Actual opt-in workflow |
|---|---:|---:|
| Fully supported answers (manual grade) | 15/21 | 19/21 |
| Partial answers | 5 | 2 |
| Incorrect answers | 1 | 0 |
| Tool calls | 26 | 26 |
| Calls after explicit missing-source warning | 2 | 0 |
| Retrieved target markers | 24 | 28 |
| Target markers cited via excerpts | 23 | 27 |
| Invalid exact path/quote citations | 1 | 5 |
| Wall time for the full batch (s) | 39.39 | 46.84 |
| Median case time (s) | 6.74 | 7.67 |
| Peak host RSS (decimal MB) | 1120.03 | 1116.47 |
| Host CPU time (s) | 5.20 | 5.34 |
| Embedding requests | 26 | 26 |
| Local embedding input tokens | 452 | 485 |
| Summed embedding time (ms) | 2770 | 2721 |
| Agent model input tokens incl. cached tokens | 505654 | 656190 |
| Agent model output tokens | 21106 | 26609 |

All 21 candidate first calls opted in; ten received a hint. Five cases used one follow-up; two needed a condition or use even though the target value was already visible in the first response. The original ambiguous question now reported both candidate values with source and usage evidence and requested clarification. Two qualified questions recovered previously missing return statements. The two remaining partial answers concern real implementation authority and quotation precision. The candidate had five invalid exact citations, concentrated in those two cases, so the agent-level reliability improvement is qualified by a citation regression. No scope violations were observed.

The policy delivered through MCP server instructions alone did not consistently solve the original ambiguity. An experimental task-level adaptive policy with an injected hint used 24 calls and retrieved 26 target markers; the guide without a hint still missed the original ambiguity. The final candidate used the real flag instead of an injected warning. Its higher agent token use and latency are a measurable cost of the extra guidance, scope clarification and evidence verification. Keep the workflow opt-in and use it for source-backed questions that need this level of evidence. Existing default responses remain identical in the replay.

The [aggregate results and per-case audits](agent-followup-results.json) contain no source excerpts or raw model answers. `cargo run --example agent_followup_audit -- <fixture.json> <trace.json>` evaluates path/quote evidence, target markers, repeated missing paths and scope/budget violations. Manual grading also checks semantic completeness and implementation authority. The audit does not infer whether a quotation supports a business conclusion. This is one controlled model run per case and does not establish general latency characteristics or guarantee identical agent behavior across models.

For authorization questions where a source reference suffices, the [source-range citation comparison](agent-citation-authority.md) measures an optional specialized policy and distinguishes exact quote evidence from returned range references.

The [documentation-led declaration comparison](implementation-leads.md) extends the same opt-in flag with indexed implementation leads. A lead is a source declaration for a focused lookup. Begin the follow-up with relevant exact lead names before other identifiers.
