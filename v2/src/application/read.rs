//! `read`: every fact of the topics asked for, as `search` shows it. Also all
//! of it at once with words and dates, for the dashboard.

use super::Kb;
use crate::domain::fact::{Fact, Row};
use crate::domain::topic::Topic;
use anyhow::Result;
use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReadReport {
    pub facts: Vec<Row>,
    /// Topics that hold no fact.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<Topic>,
}

impl Kb<'_> {
    /// The facts in `topics` and below them, by topic, then by age.
    pub fn read(&self, topics: &[Topic]) -> Result<ReadReport> {
        let all = self.facts.all()?;
        let empty = |topic: &&Topic| !all.iter().any(|f| f.topic.is_in(topic));
        let missing = topics.iter().filter(empty).cloned().collect();
        let wanted = |f: &Fact| topics.iter().any(|topic| f.topic.is_in(topic));
        Ok(ReadReport {
            missing,
            facts: all.into_iter().filter(wanted).map(Row::from).collect(),
        })
    }

    /// Every fact, whole.
    pub fn overview(&self) -> Result<Vec<Fact>> {
        self.facts.all()
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::Memory;
    use super::*;

    #[test]
    fn a_topic_is_read_with_everything_below_it() {
        let memory = Memory::sample();
        let topics = ["car", "Boat"].map(|t| Topic::parse(t).unwrap());
        let report = memory.kb().read(&topics).unwrap();
        let read: Vec<&str> = report.facts.iter().map(|f| f.topic.as_str()).collect();
        assert_eq!(read, ["Car", "Car > Oil"]);
        assert_eq!(report.missing, topics[1..]);
        // Agents read whole topics, so nothing they do not need is sent.
        let sent = serde_json::to_value(&report.facts[1]).unwrap();
        assert!(sent.get("words").is_none() && sent.get("added").is_none());
        let whole = memory.kb().overview().unwrap();
        assert_eq!(whole.len(), 3);
        assert!(whole.iter().any(|f| f.words == "engine"));
    }
}
