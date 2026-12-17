//! Validates the synthetic fact-capture benchmark labels.

use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
struct Case {
    id: String,
    split: String,
    message: String,
    action: String,
    expected: Vec<String>,
    prior: Option<String>,
    query: Option<String>,
}

#[test]
fn frozen_capture_cases_cover_both_splits_and_all_actions() {
    let cases: Vec<Case> = serde_json::from_str(include_str!("fixtures/capture.json")).unwrap();
    let mut ids = BTreeSet::new();
    let mut messages = BTreeSet::new();
    let mut splits: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for case in &cases {
        assert!(ids.insert(&case.id), "duplicate id {}", case.id);
        assert!(
            case.message.chars().count() > 1 && messages.insert(&case.message),
            "{} has a truncated or repeated message",
            case.id
        );
        let propose = match case.action.as_str() {
            "add" | "replace" => true,
            "duplicate" | "defer" | "skip" => false,
            action => panic!("{} has unknown action {action}", case.id),
        };
        assert_eq!(
            propose,
            !case.expected.is_empty(),
            "{} claim labels",
            case.id
        );
        assert_eq!(
            case.prior.is_some(),
            case.query.is_some(),
            "{} prior and query must be paired",
            case.id
        );
        for field in [&case.prior, &case.query].into_iter().flatten() {
            assert!(
                !field.trim().is_empty(),
                "{} has an empty retrieval label",
                case.id
            );
        }
        if case.action == "skip" {
            assert!(
                case.prior.is_none(),
                "{} skip case has unrelated prior context",
                case.id
            );
        }
        if matches!(case.action.as_str(), "replace" | "duplicate") {
            assert!(case.prior.is_some(), "{} needs an exact prior", case.id);
        }
        splits.entry(&case.split).or_default().push(&case.action);
    }
    for split in ["development", "evaluation"] {
        let actions = splits.get(split).expect("missing benchmark split");
        assert!(actions.len() >= 30, "{split} has fewer than 30 cases");
        for action in ["add", "replace", "duplicate", "defer", "skip"] {
            assert!(actions.contains(&action), "{split} is missing {action}");
        }
    }
    assert_eq!(splits.len(), 2, "unexpected benchmark split");
}
