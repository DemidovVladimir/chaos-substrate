# Exact field evidence for compact claim review

The structured capture interface prepares an optional fact as a subject, property, value and ordered qualifiers. Each material field chooses one existing source quote with a zero-based evidence index and supplies a literal substring of that quote. The displayed candidate is the field texts joined with an em dash. This prevents arbitrary generated additions outside the fields and records an exact original UTF-8 byte range for every field.

Use the interface for source facts whose requested subject and material values are explicitly grounded. The caller can supply `required_subject` from a known entity or source target. Its exact spelling must equal the subject field. If the requested subject or value is missing, the proposal can be null with no evidence. A source revision and actual semantic disposition still matter. A phrase about an absent decision, an obsolete value, or an unrelated condition can have exact source spans while failing durable capture.

`prepare_structured_capture` reuses `prepare_capture` and its source verification and compactness limits. The same one-to-four source quotes can support multiple fields. Every supplied quote must be used, every field must have a unique exact literal match inside its verified quote, and duplicate field text is rejected. The field span positions refer to the original source block. Literal Markdown marker recovery remains available to verify the enclosing quote. Individual field text must match actual source bytes. Fields, field-to-quote assignments, source snapshot, required subject and capture target are included in the review fingerprint. Existing free-form prepared candidates retain their JSON representation.

## Offline example

The CLI example reads one of `proposal` or `structured_proposal`, and a structured proposal requires a nonempty capture target. An invented input is below.

```json
[
  {
    "id": "source-1",
    "target": "What is Cedar's approved item limit?",
    "source": {
      "source_id": "policy-1",
      "revision": "2",
      "locator": null,
      "blocks": [
        {"id": "L1", "line": 1, "text": "Approved Cedar limit: 20 items."}
      ]
    },
    "structured_proposal": {
      "required_subject": "Cedar",
      "fact": {
        "subject": {"text": "Cedar", "evidence_index": 0},
        "property": {"text": "limit", "evidence_index": 0},
        "value": {"text": "20 items", "evidence_index": 0},
        "qualifiers": [{"text": "Approved", "evidence_index": 0}]
      },
      "evidence": [{"block": "L1", "quote": "Approved Cedar limit: 20 items."}]
    }
  }
]
```

Run `cargo run --locked --example claim_review < input.json`. The prepared result includes the rendered candidate, verified quote spans, `structure.fact`, ordered `structure.spans`, required subject and `candidate_sha256`. To run the existing single integrated capture disposition, repeat the exact input with `capture_only: true` and a `capture_review` object with the candidate digest, reviewer and verdict. Dual review also accepts prepared structured candidates. All review and prepare operations are offline and leave any durable write to a separately authorized human-reviewed workflow.

Fields enforce literal evidence coverage. Human or model assessment must establish that the relation between fields is supported, that the source represents the requested current or historical state, that the value is complete, and that the subject and qualifiers resolve the intended target. An explicit subject is optional when the caller cannot establish the identity. The semantic review remains responsible for a coherent standalone claim in that case.

## Actual field-extraction comparison (22 December 2026)

The [frozen corpus](../tests/fixtures/field-coverage-heldout.json) contains 32 questions, including 13 actual Chaos GitHub PR descriptions and 19 synthetic sources. Twenty-four are regression cases and eight are fresh. Twenty-one ask for a source-backed fact and 11 ask for a missing or temporary value. The previously connected Linear provider remained unavailable, so its 14 private revisions could not be replayed. Both Haiku 5.5 full-source prompts received identical subject hints where explicitly selected. The structured prompt generated fields and shared quotes, while the current prompt generated compact free-form claims. The [direct scope and citation audit](field-coverage-audit.json) was recorded before the integrated model review. All mechanically admissible records were reviewed with the same prompt. Equivalent null candidates were reviewed once per identical source and target, producing 68 distinct semantic reviews for 105 actual prepared candidates across all arms.

| Observed measure | Existing free-form | Exact field extraction |
| --- | ---: | ---: |
| Mechanically prepared | 32/32 | 31/32 |
| Positive targets passing direct scope and citation audit | 13/21 | 13/21 |
| Audited valid positives marked review-ready | 12/21 | 11/21 |
| Incorrect positives marked review-ready | 2/21 | 3/21 |
| Correct missing/temporary abstentions | 11/11 | 11/11 |
| Rendered candidate characters | 3,441 | 2,394 |
| Cloud input tokens | 41,919 | 43,923 |
| Cloud output tokens including thinking | 13,013 | 36,474 |
| Extraction wall seconds | 52.16 | 139.28 |
| Reported list cost (USD) | 0.012660 | 0.024551 |
| Local extraction process peak RSS (MB) | 190.45 | 185.86 |

The structured route yielded 85 independently verified field spans across its 31 prepared inputs. Its rendered text was shorter, but some records lost a requested comparison, role or qualifier. The shared semantic review took 152.78 s, 66,603 input tokens and 35,031 output tokens. The extraction measurements are observed stage durations. Local encoder inference overlapped a portion of the remote structured extraction stage, and cloud inference host resource usage is unobserved. The actual Rust process prepared 105/115 submitted inputs (including both local model attempts and seven controls), with ten additional local upstream rejects. Preparation and review took 0.657 s and 0.037 s, peak RSS 8.22 MB and 7.83 MB. All exact source and field byte ranges matched independently.

The [seven prior-failure controls](../tests/fixtures/field-coverage-controls.json) tested five mechanical failures, one absence statement and one intended positive record. Three field-to-quote mismatches and two subject mismatches were refused before model review. The integrated reviewer rejected the source-grounded but nondurable S13 absence statement. It also found that the positive D02 control omitted explicit approval state. A supplementary control adding the exact `Approved` qualifier received `durable` and `review_ready`. Two structured natural records also omitted that state; the reviewer caught both. The frozen direct audit counts are preserved. A separate actual check rejected changing the required subject, changing the target, changing a field to an unsupported value, a stale digest and missing single-review opt-in.

The existing free-form extraction with integrated review remains the measured default for reviewed long text. Exact field validation is available when a caller can supply explicit source-bound fields. It mechanically removes several prior failure patterns, while semantic scope and role judgment still require review. No automatic generated-fact writes occurred.

### Lightweight local model

A separate isolated Python 3.13 environment used `gliner2` 2.2.0 and Torch 2.16.0, four CPU threads, fixed `fastino/gliner2.5-small-v1` checkpoint revision `b5d42bf7dc7d01c40304ae4ed43c2f13c325a75b`, confidence threshold 0.5. The developer describes this English checkpoint as 74 million parameters. Tests ran offline after downloading the public model. [GLiNER2 model catalogue](https://github.com/fastino-ai/GLiNER2).

Both schema variants ran all 27 English cases (16 positive, 11 missing/temporary). The four-field schema used long-document extraction and proposed two non-null records, both refused by exact subject binding. A simpler three-field schema used direct extraction for short inputs and long-document extraction for longer ones. It yielded three non-null proposals; two failed subject binding and one passed mechanically but wrongly treated a temporary 19-job snapshot as permanent. Review rejected that remaining proposal. Neither variant produced a single mechanically admissible positive value. The original schema took 7.27 s total, 2.59 s for warm model load and 2.53 s for inference. The simpler schema took 5.93 s total, 2.41 s load and 1.80 s inference. Peak local RSS was about 1.16 GB in both runs. Many outputs were null, multi-record or crossed source-block boundaries. The public model download occupied 304 MB in the isolated cache and the environment occupied 819 MB. The experiment excluded non-English cases because the checkpoint is English. No local extraction dependency is added to the runtime. The detailed [aggregate results](field-coverage-results.json) preserve checkpoint, timings, rejection counts and resource observations.
