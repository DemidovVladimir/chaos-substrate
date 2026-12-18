//! Held-out native recall acceptance test. Run the external model trial explicitly.
use anyhow::Result;
use chaos_kb::adapters::store::Store;
use chaos_kb::application::Kb;
use chaos_kb::domain::fact::Fact;
use chaos_kb::domain::topic::Topic;
use serde::Deserialize;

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
}

#[derive(Deserialize)]
struct Question {
    id: String,
    question: String,
    target: Option<String>,
}

#[test]
#[ignore = "native recall acceptance trial"]
fn context_dependent_query_reaches_current_fact() -> Result<()> {
    let fixture: Fixture = serde_json::from_str(include_str!("fixtures/native-recall.json"))?;
    let vault = tempfile::tempdir()?;
    let store = Store::new(vault.path())?;
    let kb = Kb { facts: &store };
    let facts = fixture
        .facts
        .iter()
        .map(|f| Fact::new(Topic::parse(&f.topic)?, &f.text, &f.words))
        .collect::<Result<Vec<_>>>()?;
    assert_eq!(kb.import(&facts)?.added, facts.len());
    let question = fixture.questions.iter().find(|q| q.id == "q08").unwrap();
    let target = fixture
        .facts
        .iter()
        .find(|f| Some(&f.id) == question.target.as_ref())
        .unwrap();
    let results = kb.search(&question.question)?;
    assert!(
        results.facts.iter().any(|f| f.text == target.text),
        "context-dependent lookup failed to return the supported fact"
    );
    Ok(())
}
