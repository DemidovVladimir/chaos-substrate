//! Compact history records. Source text beyond titles stays outside the graph.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryRepository {
    /// Canonical GitHub owner/repository. The key does not depend on a clone path.
    pub key: String,
    pub alias: String,
    pub head: String,
    pub branch: String,
    pub shallow: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryCommit {
    pub sha: String,
    pub parents: Vec<String>,
    pub author_name: String,
    pub committer_name: String,
    pub authored_at: DateTime<Utc>,
    pub committed_at: DateTime<Utc>,
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PullState {
    Open,
    Closed,
    Merged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueState {
    Open,
    Closed,
}

/// Conventional title prefix supplied by the source author. Other titles
/// remain unclassified; no model-generated intent is asserted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeclaredKind {
    Feat,
    Fix,
    Bug,
    Docs,
    Chore,
    Refactor,
    Test,
    Perf,
    Security,
    Proposal,
    Revert,
}

pub fn declared_kind(title: &str) -> Option<DeclaredKind> {
    let prefix = title.split_once(':')?.0.trim_end_matches('!');
    let kind = if let Some((kind, scope)) = prefix.split_once('(') {
        if !scope.ends_with(')') {
            return None;
        }
        kind
    } else {
        prefix
    };
    match kind.to_ascii_lowercase().as_str() {
        "feat" => Some(DeclaredKind::Feat),
        "fix" => Some(DeclaredKind::Fix),
        "bug" => Some(DeclaredKind::Bug),
        "docs" => Some(DeclaredKind::Docs),
        "chore" => Some(DeclaredKind::Chore),
        "refactor" => Some(DeclaredKind::Refactor),
        "test" => Some(DeclaredKind::Test),
        "perf" => Some(DeclaredKind::Perf),
        "security" => Some(DeclaredKind::Security),
        "proposal" => Some(DeclaredKind::Proposal),
        "revert" => Some(DeclaredKind::Revert),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryPullRequest {
    pub number: u64,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_kind: Option<DeclaredKind>,
    pub state: PullState,
    pub is_draft: bool,
    /// GitHub login of the opener. This is not an issue proposal author claim.
    pub opener: Option<String>,
    pub merger: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub closed_at: Option<DateTime<Utc>>,
    pub merged_at: Option<DateTime<Utc>>,
    pub base: String,
    pub head: String,
    pub merge_sha: Option<String>,
    pub url: String,
    pub references: Vec<HistoryReference>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryIssue {
    pub number: u64,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_kind: Option<DeclaredKind>,
    pub state: IssueState,
    pub opener: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub closed_at: Option<DateTime<Utc>>,
    pub labels: Vec<String>,
    pub url: String,
    pub references: Vec<HistoryReference>,
}

/// An authoritative issue can be supplied by a separate, connected provider.
/// A link in another record is only evidence of mention, never this metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalIssue {
    pub workspace: String,
    pub identifier: String,
    pub title: String,
    pub reporter: Option<String>,
    /// Provider-stable identities keep the source and reporter distinct.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reporter_id: Option<String>,
    /// Previous identifiers returned by the authoritative provider for this issue.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub state: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HistoryReference {
    /// Identifier-shaped token seen in a title. Provider and identity unknown.
    TitleIdentifier { identifier: String },
    /// A repository-qualified PR token in the title. No inference of authorship.
    TitlePullRequest { repository: String, number: u64 },
    /// An explicit Linear issue URL in the source record.
    LinearLink {
        workspace: String,
        identifier: String,
        url: String,
    },
    /// GitHub's structured closing-issue reference.
    ClosingIssue {
        repository: String,
        number: u64,
        url: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeStatus {
    Added,
    Modified,
    Deleted,
    TypeChanged,
    Unmerged,
    Unknown,
    BrokenPair,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoricalFileChange {
    pub path: String,
    pub status: FileChangeStatus,
}

/// Observed first-parent tree comparison at an actual locally reachable merge
/// SHA. An empty change list is meaningful and prevents redundant backfill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeChanges {
    pub sha: String,
    pub changes: Vec<HistoricalFileChange>,
}

/// A checkpoint is tied to one observed repository generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryCheckpoint {
    pub generation: u64,
    pub repository: HistoryRepository,
    pub pull_updated_at: Option<DateTime<Utc>>,
    pub issue_updated_at: Option<DateTime<Utc>>,
    pub github_issues_enabled: bool,
    /// Digest of the complete, ordered current ancestry for cheap no-op detection.
    pub reachable_digest: String,
    /// Previously collected merged PR SHAs, including those out of scope at
    /// the earlier checkout, so a branch switch can backfill their file paths.
    pub merge_shas: Vec<String>,
    pub observed_merges: Vec<String>,
}

/// Deterministic compact interchange format for one repo and one collection.
/// The provider watermarks advance only when this entire batch is published.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryBatch {
    pub repository: HistoryRepository,
    pub base_generation: Option<u64>,
    pub collected_at: DateTime<Utc>,
    pub full_pulls: bool,
    pub full_issues: bool,
    pub github_issues_enabled: bool,
    pub reachable_commits: Vec<String>,
    pub commits: Vec<HistoryCommit>,
    pub pull_requests: Vec<HistoryPullRequest>,
    pub issues: Vec<HistoryIssue>,
    pub merge_changes: Vec<MergeChanges>,
    /// Authoritative external issue records, when the source connector supplied
    /// them. Blank for the Git/GitHub collector.
    #[serde(default)]
    pub external_issues: Vec<ExternalIssue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryImportReport {
    pub repository: String,
    pub generation: u64,
    pub commits: usize,
    pub pull_requests: usize,
    pub issues: usize,
    pub observed_merge_changes: usize,
    pub observed_files: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HistoryQuery {
    File {
        repository: String,
        path: String,
    },
    PullRequest {
        repository: String,
        number: u64,
    },
    Issue {
        repository: String,
        number: u64,
    },
    Commit {
        repository: String,
        sha: String,
    },
    Reference {
        identifier: String,
        workspace: Option<String>,
        explicit_only: bool,
    },
    Title {
        query: String,
        repository: Option<String>,
    },
    ExternalIssue {
        workspace: String,
        identifier: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HistoricalRecord {
    Commit(HistoryCommit),
    PullRequest(HistoryPullRequest),
    Issue(HistoryIssue),
    ExternalIssue(ExternalIssue),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum HistoryEvidence {
    ExactIdentity,
    FirstParentFileChange {
        merge_sha: String,
        path: String,
        status: FileChangeStatus,
    },
    Reference {
        reference: HistoryReference,
    },
    TitleSearch,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateObservation {
    pub state: String,
    pub updated_at: DateTime<Utc>,
    pub collected_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryHit {
    pub repository: Option<String>,
    pub record: HistoricalRecord,
    /// True only when the observed commit is in the current checkout ancestry.
    pub reachable: Option<bool>,
    /// A full provider rescan may mark a formerly observed provider item absent.
    pub present: Option<bool>,
    pub evidence: HistoryEvidence,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub state_observations: Vec<StateObservation>,
}
