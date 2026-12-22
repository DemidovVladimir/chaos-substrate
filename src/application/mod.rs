//! Use-cases. Depend on `domain` + `ports` only — never on adapters.
pub mod add;
pub mod analyze;
pub mod chunk;
pub mod compose;
pub mod contract_abi;
pub mod correlations;
pub mod delta;
pub mod entry_points;
pub mod feature;
pub mod graphql_entry;
pub mod history;
mod implementation_leads;
pub mod index;
pub mod project_compose;
pub mod project_feature;
pub mod tools;
