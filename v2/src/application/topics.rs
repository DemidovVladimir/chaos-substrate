//! `topics`: the table of contents.

use super::Kb;
use crate::domain::topic::Topic;
use anyhow::Result;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TopicsReport {
    /// Facts in all.
    pub facts: usize,
    /// Every topic that holds facts, sorted.
    pub topics: Vec<TopicRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TopicRow {
    pub topic: Topic,
    pub facts: usize,
    /// Facts stored without search words (imported ones): remember them again
    /// with words, and they are found more often.
    #[serde(skip_serializing_if = "is_zero")]
    pub without_words: usize,
    /// Facts that do not say what they are about.
    #[serde(skip_serializing_if = "is_zero")]
    pub without_things: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Kb<'_> {
    pub fn topics(&self) -> Result<TopicsReport> {
        let facts = self.facts.all()?;
        let groups = facts.chunk_by(|a, b| a.topic == b.topic);
        let topics = groups.map(|group| TopicRow {
            topic: group[0].topic.clone(),
            facts: group.len(),
            without_words: group.iter().filter(|f| f.words.is_empty()).count(),
            without_things: group.iter().filter(|f| f.about.is_empty()).count(),
        });
        Ok(TopicsReport {
            topics: topics.collect(),
            facts: facts.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::remember::New;
    use super::super::testing::Memory;
    use serde_json::json;

    #[test]
    fn every_topic_is_listed_with_its_facts() {
        let memory = Memory::sample();
        memory
            .kb()
            .remember(&New {
                text: "Fuel: E10.",
                words: "petrol",
                about: &["car".into()],
                ..New::default()
            })
            .unwrap();
        let report = serde_json::to_value(memory.kb().topics().unwrap()).unwrap();
        assert_eq!(
            report,
            json!({"facts": 4, "topics": [
                {"topic": "Car", "facts": 1, "without_words": 1, "without_things": 1},
                {"topic": "Car > Oil", "facts": 1},
                {"topic": "Health", "facts": 1},
                {"topic": "Inbox", "facts": 1},
            ]})
        );
    }
}
