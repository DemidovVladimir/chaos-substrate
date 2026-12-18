//! Compact Git/GitHub collection and separately published Relate provenance.

mod collector;
pub use collector::GitHubHistorySource;
mod store;
pub use store::RelateHistoryStore;
