//! Held-out acceptance trial for a derived native vector index. The normal test
//! has no model dependency. The ignored trial only reads invented scratch data.
use anyhow::{Context, Result, ensure};
use chaos_kb::adapters::store::Store;
use chaos_kb::application::{Kb, remember::New};
use chaos_kb::domain::fact::{Fact, Past};
use chaos_kb::domain::topic::Topic;
use chaos_kb::ports::Facts;
use relate::{Database, OpenMode, OpenOptions, Value};
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Deserialize)]
struct Fixture {
    facts: Vec<FixtureFact>,
    questions: Vec<Question>,
}

#[derive(Deserialize)]
struct FixtureFact {
    id: String,
    topic: String,
    text: String,
    words: String,
    #[serde(default)]
    previous: Vec<String>,
}

#[derive(Deserialize)]
struct Question {
    id: String,
    question: String,
    #[serde(default)]
    context: String,
    target: Option<String>,
    answer: Option<String>,
}

#[derive(Deserialize)]
struct Rewrites {
    queries: Vec<Rewrite>,
}

#[derive(Deserialize)]
struct Rewrite {
    id: String,
    keywords: String,
}

fn fixture() -> Result<Fixture> {
    Ok(serde_json::from_str(include_str!(
        "fixtures/native-recall.json"
    ))?)
}

fn prepare(vault: &Path, fixture: &Fixture) -> Result<Store> {
    let store = Store::new(vault)?;
    let kb = Kb { facts: &store };
    let facts = fixture
        .facts
        .iter()
        .map(|f| {
            let mut fact = Fact::new(Topic::parse(&f.topic)?, &f.text, &f.words)?;
            fact.replaced = f
                .previous
                .iter()
                .map(|text| Past {
                    text: text.clone(),
                    until: None,
                })
                .collect();
            Ok(fact)
        })
        .collect::<Result<Vec<_>>>()?;
    assert_eq!(kb.import(&facts)?.added, facts.len());
    Ok(store)
}

fn rewrites() -> Result<BTreeMap<String, String>> {
    let r: Rewrites = serde_json::from_str(include_str!("fixtures/native-recall-rewrites.json"))?;
    Ok(r.queries.into_iter().map(|q| (q.id, q.keywords)).collect())
}

#[test]
fn context_dependent_query_reaches_current_fact() -> Result<()> {
    let fixture = fixture()?;
    let rewrites = rewrites()?;
    let vault = tempfile::tempdir()?;
    let store = prepare(vault.path(), &fixture)?;
    let kb = Kb { facts: &store };
    let questions = fixture.questions.iter().filter(|q| q.target.is_some());
    let mut raw_hits = 0;
    let mut retry_hits = 0;
    for q in questions {
        let target = fixture
            .facts
            .iter()
            .find(|f| Some(&f.id) == q.target.as_ref())
            .unwrap();
        let raw = kb.search(&q.question)?;
        raw_hits += usize::from(raw.facts.iter().any(|f| f.text == target.text));
        let retry = kb.search(&rewrites[&q.id])?;
        retry_hits += usize::from(retry.facts.iter().any(|f| f.text == target.text));
        assert_eq!(
            retry.facts.first().map(|f| f.text.as_str()),
            Some(target.text.as_str()),
            "{}",
            q.id
        );
    }
    assert!(raw_hits >= 15, "verbatim retrieval regressed");
    assert_eq!(retry_hits, 17);
    Ok(())
}

#[test]
fn recorded_answer_scores_recompute_from_the_supplied_evidence() -> Result<()> {
    let fixture = fixture()?;
    let measured: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/native-recall-results.json"))?;
    let arms = measured["arms"].as_array().context("missing arms")?;
    assert_eq!(arms.len(), 6);
    for arm in arms {
        let cases = arm["cases"].as_array().context("missing cases")?;
        let mut supported = 0;
        let mut abstained = 0;
        assert_eq!(cases.len(), fixture.questions.len());
        for (record, question) in cases.iter().zip(&fixture.questions) {
            assert_eq!(record["id"], question.id);
            let evidence = record["evidence_id"].as_str();
            let quote = record["quote"].as_str();
            let score = match (&question.target, &question.answer) {
                (Some(target), Some(answer)) => {
                    let fact = fixture.facts.iter().find(|f| f.id == *target).unwrap();
                    let valid = evidence == Some(target.as_str())
                        && record["candidates"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|id| id == target)
                        && quote.is_some_and(|q| {
                            fact.text.contains(q)
                                && q.to_lowercase().contains(&answer.to_lowercase())
                        });
                    supported += usize::from(valid);
                    valid
                }
                (None, None) => {
                    let valid = evidence.is_none() && quote.is_none();
                    abstained += usize::from(valid);
                    valid
                }
                _ => anyhow::bail!("incomplete ground truth for {}", question.id),
            };
            assert_eq!(record["supported_or_abstained"], score, "{}", question.id);
        }
        assert_eq!(supported, if arm["arm"] == "raw" { 15 } else { 17 });
        assert_eq!(abstained, 10);
    }
    Ok(())
}

const MODEL: &str = "embeddinggemma:latest";
const OLLAMA: &str = "http://127.0.0.1:11434/api/embed";

fn model_digest() -> Result<String> {
    let response: serde_json::Value = ureq::get("http://127.0.0.1:11434/api/tags")
        .call()?
        .body_mut()
        .read_json()?;
    response["models"]
        .as_array()
        .context("missing model list")?
        .iter()
        .find(|m| m["name"] == MODEL)
        .and_then(|m| m["digest"].as_str())
        .map(str::to_owned)
        .context("embedding model digest not found")
}

#[derive(Deserialize)]
struct Embedded {
    embeddings: Vec<Vec<f64>>,
    #[serde(default)]
    prompt_eval_count: usize,
}

fn embeddings(endpoint: &str, inputs: &[String]) -> Result<(Vec<Vec<f64>>, usize)> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .build()
        .into();
    let mut vectors = Vec::new();
    let mut tokens = 0;
    for chunk in inputs.chunks(16) {
        let result: Embedded = agent
            .post(endpoint)
            .send_json(json!({
                "model": MODEL, "truncate": false, "input": chunk,
            }))?
            .body_mut()
            .read_json()?;
        ensure!(result.embeddings.len() == chunk.len(), "wrong vector count");
        for vector in result.embeddings {
            ensure!(vector.len() == 768, "wrong vector dimensions");
            vectors.push(normalized(&vector, 768)?);
        }
        tokens += result.prompt_eval_count;
    }
    Ok((vectors, tokens))
}

fn normalized(vector: &[f64], dimensions: usize) -> Result<Vec<f64>> {
    let vector = vector.get(..dimensions).context("vector too short")?;
    let norm = vector.iter().map(|x| x * x).sum::<f64>().sqrt();
    ensure!(norm.is_finite() && norm > 0., "invalid vector norm");
    Ok(vector.iter().map(|x| x / norm).collect())
}

fn params(values: impl IntoIterator<Item = (&'static str, Value)>) -> BTreeMap<String, Value> {
    values
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
}

fn value_vector(vector: Vec<f64>) -> Value {
    Value::List(Arc::new(vector.into_iter().map(Value::Float).collect()))
}

struct Document {
    fingerprint: String,
    previous: Option<String>,
    input: String,
}

fn documents(facts: &[Fact], rich: bool) -> Vec<Document> {
    let mut documents = Vec::new();
    for f in facts {
        let title = if rich { f.topic.as_str() } else { "none" };
        let current = format!("title: {title} | text: {}", f.text);
        documents.push(Document {
            fingerprint: f.fingerprint(),
            previous: None,
            input: if rich {
                format!("{current}\n{}", f.words)
            } else {
                current
            },
        });
        for old in &f.replaced {
            documents.push(Document {
                fingerprint: f.fingerprint(),
                previous: Some(old.text.clone()),
                input: format!("title: {title} | text: {}", old.text),
            });
        }
    }
    documents
}

/// The trial binds one disposable copy to the exact source snapshot. This
/// deliberately does not put cached vectors in a vault or alter runtime code.
struct TrialIndex {
    source: PathBuf,
    digest: blake3::Hash,
    path: PathBuf,
    dimensions: usize,
    model_digest: String,
}

impl TrialIndex {
    fn build(
        source: &Path,
        path: PathBuf,
        documents: &[Document],
        vectors: &[Vec<f64>],
        dimensions: usize,
        model_digest: &str,
    ) -> Result<Self> {
        let bytes = fs::read(source)?;
        let digest = blake3::hash(&bytes);
        fs::write(&path, bytes)?;
        let db = Database::open_with(
            path.to_str().context("path is not UTF-8")?,
            OpenOptions {
                checkpoint_interval: Some(Duration::ZERO),
                ..OpenOptions::with_mode(OpenMode::Writable)
            },
        )?;
        let mut c = db.connect()?;
        c.query(&format!("CREATE VECTOR INDEX recall FOR (n:Fact|Past) ON (n.embedding) OPTIONS {{indexConfig: {{`vector.dimensions`: {dimensions}, `vector.similarity_function`: 'cosine'}}}}"))?;
        ensure!(documents.len() == vectors.len(), "wrong vector count");
        for (document, vector) in documents.iter().zip(vectors) {
            let mut parameters = params([
                ("print", Value::String(document.fingerprint.clone().into())),
                ("vector", value_vector(normalized(vector, dimensions)?)),
                ("dims", Value::Int(dimensions as i64)),
            ]);
            let statement = if let Some(previous) = &document.previous {
                parameters.insert("old".into(), Value::String(previous.clone().into()));
                "MATCH (f:Fact {print:$print})-[:REPLACED]->(p:Past {text:$old}) SET p.embedding=vector($vector,$dims,FLOAT32) RETURN count(p)"
            } else {
                "MATCH (f:Fact {print:$print}) SET f.embedding=vector($vector,$dims,FLOAT32) RETURN count(f)"
            };
            let rows = c.query_with_params(statement, parameters)?.rows;
            ensure!(
                matches!(rows.as_slice(), [row] if matches!(row.as_slice(), [Value::Int(1)])),
                "document did not map to exactly one source fact"
            );
        }
        Ok(Self {
            source: fs::canonicalize(source)?,
            digest,
            path,
            dimensions,
            model_digest: model_digest.to_owned(),
        })
    }

    fn search(
        &self,
        source: &Path,
        model_digest: &str,
        query: &[f64],
    ) -> Result<Option<Vec<String>>> {
        if model_digest != self.model_digest
            || fs::canonicalize(source)? != self.source
            || blake3::hash(&fs::read(source)?) != self.digest
        {
            return Ok(None);
        }
        let db = Database::open_read_only(self.path.to_str().context("path is not UTF-8")?)?;
        let mut c = db.connect()?;
        let query = value_vector(normalized(query, self.dimensions)?);
        let mut window = 41i64;
        loop {
            let rows = c.query_with_params(
                "MATCH (n:Fact|Past) SEARCH n IN (VECTOR INDEX recall FOR $q LIMIT $hits) SCORE AS s OPTIONAL MATCH (f:Fact)-[:REPLACED]->(n) WITH coalesce(f,n) AS current,max(s) AS best,count(*) AS matches RETURN current.text,best,matches ORDER BY best DESC,current.text",
                params([("q", query.clone()), ("hits", Value::Int(window))]),
            )?.rows;
            let mut seen = 0;
            let mut texts = Vec::new();
            for row in rows {
                let [Value::String(text), _, Value::Int(count)] = row.as_slice() else {
                    anyhow::bail!("unexpected vector search row")
                };
                texts.push(text.to_string());
                seen += count;
            }
            if texts.len() >= 20 || seen < window {
                texts.truncate(20);
                // Refuse the view if the source changed while searching.
                return Ok((blake3::hash(&fs::read(source)?) == self.digest).then_some(texts));
            }
            window = window.checked_mul(2).context("search window overflow")?;
        }
    }
}

#[test]
#[ignore = "requires local Ollama embeddinggemma; invented data only"]
fn native_recall_trial() -> Result<()> {
    let fixture = fixture()?;
    let vault = tempfile::tempdir()?;
    let derived = tempfile::tempdir()?;
    let store = prepare(vault.path(), &fixture)?;
    let kb = Kb { facts: &store };
    let source = Store::file(vault.path());
    let facts = store.all()?;
    let model = model_digest()?;
    eprintln!("embedding model digest: {model}");
    let input = fixture
        .questions
        .iter()
        .map(|q| {
            let text = format!("{} {}", q.context, q.question);
            format!("task: search result | query: {}", text.trim())
        })
        .collect::<Vec<_>>();
    let start = Instant::now();
    let (queries, query_tokens) = embeddings(OLLAMA, &input)?;
    eprintln!(
        "query embedding batch: {:?}, {query_tokens} tokens",
        start.elapsed()
    );
    let mut reports = Vec::new();
    let mut history_index = None;
    for rich in [false, true] {
        let docs = documents(&facts, rich);
        let input = docs.iter().map(|d| d.input.clone()).collect::<Vec<_>>();
        let start = Instant::now();
        let (vectors, tokens) = embeddings(OLLAMA, &input)?;
        let embed_ms = start.elapsed().as_secs_f64() * 1000.;
        for dimensions in [768, 128] {
            let label = format!("{}-{dimensions}", if rich { "rich" } else { "compact" });
            let path = derived.path().join(format!("{label}.rl"));
            let start = Instant::now();
            let index = TrialIndex::build(&source, path, &docs, &vectors, dimensions, &model)?;
            let index_ms = start.elapsed().as_secs_f64() * 1000.;
            let mut results = Vec::new();
            let mut times = Vec::new();
            for (q, query) in fixture.questions.iter().zip(&queries) {
                let start = Instant::now();
                let texts = index
                    .search(&source, &model, query)?
                    .context("fresh snapshot became stale")?;
                times.push(start.elapsed().as_secs_f64() * 1000.);
                assert_eq!(texts.len(), texts.iter().collect::<HashSet<_>>().len());
                let ids = texts
                    .iter()
                    .map(|text| {
                        fixture
                            .facts
                            .iter()
                            .find(|f| &f.text == text)
                            .unwrap()
                            .id
                            .as_str()
                    })
                    .collect::<Vec<_>>();
                if let Some(target) = &q.target {
                    assert!(ids.contains(&target.as_str()), "{label} missed {}", q.id);
                }
                results.push(json!({"id":q.id,"candidates":ids}));
            }
            times.sort_by(f64::total_cmp);
            reports.push(json!({"arm":label,"index_ms":index_ms,"embed_ms":embed_ms,"document_tokens":tokens,"bytes":fs::metadata(&index.path)?.len(),"median_query_ms":times[times.len()/2],"results":results}));
            if !rich && dimensions == 128 {
                history_index = Some(index);
            }
        }
    }
    println!("{}", serde_json::to_string_pretty(&reports)?);

    let index = history_index.context("missing trial index")?;
    let other = tempfile::tempdir()?;
    let other_store = prepare(other.path(), &fixture)?;
    assert!(
        index
            .search(&Store::file(other.path()), &model, &queries[0])?
            .is_none()
    );
    assert_eq!(other_store.all()?.len(), facts.len());
    assert!(
        index
            .search(&source, "different digest", &queries[0])?
            .is_none()
    );

    // Old wording returns the current correction once; modifying the live
    // scratch snapshot invalidates the derived index before it can be read.
    let correction = "The Copper theater stores the lead actor's spare boots in cabinet C-18.";
    kb.remember(&New {
        text: correction,
        replaces: Some("The Copper theater stores the lead actor's spare boots in cabinet C-14."),
        ..New::default()
    })?;
    assert!(index.search(&source, &model, &queries[0])?.is_none());
    assert_eq!(
        kb.search("cabinet C-09")?.facts.first().unwrap().text,
        correction
    );
    let corrected_docs = documents(&store.all()?, false);
    let corrected_inputs = corrected_docs
        .iter()
        .map(|d| d.input.clone())
        .collect::<Vec<_>>();
    let (corrected_vectors, _) = embeddings(OLLAMA, &corrected_inputs)?;
    let corrected_index = TrialIndex::build(
        &source,
        derived.path().join("corrected.rl"),
        &corrected_docs,
        &corrected_vectors,
        128,
        &model,
    )?;
    let history_query = fixture
        .questions
        .iter()
        .position(|q| q.id == "q11")
        .unwrap();
    let history_results = corrected_index
        .search(&source, &model, &queries[history_query])?
        .unwrap();
    assert_eq!(
        history_results
            .iter()
            .filter(|text| text.as_str() == correction)
            .count(),
        1
    );
    kb.forget(correction)?;
    assert!(
        corrected_index
            .search(&source, &model, &queries[history_query])?
            .is_none()
    );
    assert!(
        kb.search("cabinet C-14")?
            .facts
            .iter()
            .all(|f| f.text != correction)
    );

    // Force a connection failure on a newly released loopback port.
    // No model calls or external side effects are required to recover lexical.
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let endpoint = format!("http://{}/api/embed", listener.local_addr()?);
    drop(listener);
    assert!(embeddings(&endpoint, &input[..1]).is_err());
    assert!(!kb.search("Plover pressure relief valves")?.facts.is_empty());

    // The provider must reject rather than silently truncate a long input.
    let oversized = vec![format!("{} tail", "0,".repeat(3000))];
    let rejection = embeddings(OLLAMA, &oversized).expect_err("oversized input must fail");
    assert!(
        matches!(
            rejection.downcast_ref::<ureq::Error>(),
            Some(ureq::Error::StatusCode(400))
        ),
        "{rejection:#}"
    );
    assert_eq!(
        model_digest()?,
        model,
        "embedding model changed during trial"
    );
    Ok(())
}
