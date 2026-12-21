//! Separate project history graph. Each update is prepared in an adjacent
//! file, then synced and published atomically. Readers use a complete snapshot.

use crate::domain::hash::sha256_hex;
use crate::domain::history::*;
use crate::ports::history::HistoryStore;
use anyhow::{bail, ensure, Context, Result};
use relate::{CloneOptions, Connection, Database, OpenMode, OpenOptions, Value};
use serde::de::DeserializeOwned;
use serde_json::{json, Value as Json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions as FileOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const MAX_RESULTS: usize = 20;
const SCHEMA_VERSION: i64 = 1;

#[derive(Debug, Clone)]
pub struct RelateHistoryStore {
    path: PathBuf,
}

impl RelateHistoryStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        ensure!(
            path.extension().is_some_and(|e| e == "rl"),
            "history store must be an .rl file"
        );
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        fs::create_dir_all(parent)?;
        let store = Self {
            path: parent
                .canonicalize()?
                .join(path.file_name().context("missing history database file")?),
        };
        store.read(|_| Ok(()))?;
        Ok(store)
    }

    fn read<T>(&self, query: impl Fn(&mut Connection) -> Result<T>) -> Result<Option<T>> {
        loop {
            let Some(before) = file_identity(&self.path)? else {
                return Ok(None);
            };
            let answer = Database::open_read_only(path_text(&self.path)?)
                .map_err(anyhow::Error::from)
                .and_then(|db| {
                    let mut c = db.connect()?;
                    verify_schema(&mut c)?;
                    query(&mut c)
                });
            if answer.is_ok() || file_identity(&self.path)?.as_ref() == Some(&before) {
                return answer.map(Some);
            }
        }
    }
}

// Atomic replacement may keep the same timestamp on a coarse filesystem.
// Include inode identity when available and refuse publication if another
// kind of store appeared while the history writer was staging.
#[derive(Debug, PartialEq, Eq)]
struct FileIdentity {
    modified: std::time::SystemTime,
    len: u64,
    #[cfg(unix)]
    inode: (u64, u64),
}
fn file_identity(path: &Path) -> Result<Option<FileIdentity>> {
    match fs::metadata(path) {
        Ok(meta) => {
            #[cfg(unix)]
            use std::os::unix::fs::MetadataExt;
            Ok(Some(FileIdentity {
                modified: meta.modified()?,
                len: meta.len(),
                #[cfg(unix)]
                inode: (meta.dev(), meta.ino()),
            }))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn path_text(path: &Path) -> Result<&str> {
    path.to_str().context("history database path is not UTF-8")
}
fn repo_key(repo: &str) -> String {
    format!("repo:{repo}")
}
fn commit_key(repo: &str, sha: &str) -> String {
    format!("{repo}@{sha}")
}
fn pull_key(repo: &str, n: u64) -> String {
    format!("{repo}#pr:{n}")
}
fn issue_key(repo: &str, n: u64) -> String {
    format!("{repo}#issue:{n}")
}
fn path_key(repo: &str, path: &str) -> String {
    format!("{repo}:path:{path}")
}
fn external_key(workspace: &str, id: &str) -> String {
    format!("external:linear:{workspace}:{id}")
}

fn external_alias_key(workspace: &str, id: &str) -> String {
    format!("external-alias:linear:{workspace}:{id}")
}

fn params(values: impl IntoIterator<Item = (&'static str, Value)>) -> BTreeMap<String, Value> {
    values.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}
fn string(s: &str) -> Value {
    Value::String(s.to_owned().into())
}
fn integer(n: usize) -> Value {
    Value::Int(n as i64)
}
fn as_value(v: &Json) -> Result<Value> {
    Ok(match v {
        Json::Null => Value::Null,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => Value::Int(
            n.as_i64()
                .context("history property exceeds integer range")?,
        ),
        Json::String(s) => string(s),
        Json::Array(xs) => Value::List(Arc::new(xs.iter().map(as_value).collect::<Result<_>>()?)),
        Json::Object(xs) => Value::Map(Arc::new(
            xs.iter()
                .map(|(k, v)| Ok((k.clone(), as_value(v)?)))
                .collect::<Result<BTreeMap<_, _>>>()?
                .into(),
        )),
    })
}
fn text(v: &Value) -> Result<&str> {
    match v {
        Value::String(s) => Ok(s),
        _ => bail!("expected history text"),
    }
}
fn optional_text(v: &Value) -> Result<Option<String>> {
    match v {
        Value::Null => Ok(None),
        _ => Ok(Some(text(v)?.to_owned())),
    }
}
fn optional_bool(v: &Value) -> Result<Option<bool>> {
    match v {
        Value::Null => Ok(None),
        Value::Bool(b) => Ok(Some(*b)),
        _ => bail!("expected history Boolean"),
    }
}
fn number(v: &Value) -> Result<u64> {
    match v {
        Value::Int(n) => Ok(u64::try_from(*n)?),
        _ => bail!("expected history integer"),
    }
}
fn decode<T: DeserializeOwned>(v: &Value) -> Result<T> {
    Ok(serde_json::from_str(text(v)?)?)
}
fn encoded<T: serde::Serialize>(v: &T) -> Result<String> {
    Ok(serde_json::to_string(v)?)
}

fn initialize_schema(c: &mut Connection) -> Result<()> {
    c.query("CREATE CONSTRAINT history_schema_key IF NOT EXISTS FOR (n:HistorySchema) REQUIRE n.key IS UNIQUE")?;
    c.query(&format!(
        "CREATE (:HistorySchema {{key:'chaos-history',version:{SCHEMA_VERSION}}})"
    ))?;
    c.query(
        "CREATE CONSTRAINT history_key IF NOT EXISTS FOR (n:HistoryEntity) REQUIRE n.key IS UNIQUE",
    )?;
    c.query("CREATE INDEX history_repo IF NOT EXISTS FOR (n:HistoryChange) ON (n.repository)")?;
    c.query(
        "CREATE INDEX history_ref_identifier IF NOT EXISTS FOR (n:HistoryRef) ON (n.identifier)",
    )?;
    c.query("CREATE FULLTEXT INDEX history_titles IF NOT EXISTS FOR (n:HistoryChange) ON EACH [n.title] OPTIONS {indexConfig: {`fulltext.analyzer`: 'english'}}")?;
    Ok(())
}

fn verify_schema(c: &mut Connection) -> Result<()> {
    let rows = c
        .query("MATCH (n:HistorySchema) RETURN n.key,n.version")?
        .rows;
    ensure!(matches!(rows.as_slice(),[row] if row.as_slice()==[string("chaos-history"),Value::Int(SCHEMA_VERSION)]),"not a supported Chaos history graph; choose a new history file or explicitly import compact history records");
    Ok(())
}

fn rows(c: &mut Connection, q: &str, p: BTreeMap<String, Value>) -> Result<Vec<Vec<Value>>> {
    Ok(c.query_with_params(q, p)?.rows)
}
fn bulk(c: &mut Connection, q: &str, items: &[Json], count: bool) -> Result<()> {
    for chunk in items.chunks(512) {
        let result = rows(c, q, params([("rows", as_value(&json!(chunk))?)]))?;
        if count {
            ensure!(
                matches!(result.as_slice(),[row] if row.as_slice()==[Value::Int(chunk.len() as i64)]),
                "history batch did not match all endpoints"
            );
        }
    }
    Ok(())
}

#[derive(Default)]
struct GraphRows {
    nodes: BTreeMap<&'static str, BTreeMap<String, Json>>,
    edges: BTreeMap<&'static str, BTreeMap<String, Json>>,
}
impl GraphRows {
    fn node(&mut self, label: &'static str, key: &str, mut props: Json) -> Result<()> {
        props["key"] = json!(key);
        if let Some(old) = self
            .nodes
            .entry(label)
            .or_default()
            .insert(key.to_owned(), props.clone())
        {
            // Several source references can identify the same path or actor.
            ensure!(old == props, "conflicting history node {key}");
        }
        Ok(())
    }
    fn edge(&mut self, rel: &'static str, from: &str, to: &str, props: Json) -> Result<()> {
        let key = sha256_hex(&encoded(&(rel, from, to, &props))?);
        self.edges.entry(rel).or_default().insert(
            key.clone(),
            json!({"key":key,"from":from,"to":to,"props":props}),
        );
        Ok(())
    }
    fn write(self, c: &mut Connection) -> Result<()> {
        for (label, items) in self.nodes {
            let records = items.into_values().collect::<Vec<_>>();
            let query=format!("UNWIND $rows AS r MERGE (n:HistoryEntity:{label} {{key:r.key}}) SET n += r RETURN count(n)");
            bulk(c, &query, &records, true)?;
        }
        for (rel, items) in self.edges {
            let records = items.into_values().collect::<Vec<_>>();
            let query=format!("UNWIND $rows AS r MATCH (a:HistoryEntity {{key:r.from}}), (b:HistoryEntity {{key:r.to}}) MERGE (a)-[e:{rel} {{key:r.key}}]->(b) SET e += r.props RETURN count(e)");
            bulk(c, &query, &records, true)?;
        }
        Ok(())
    }
}

fn actor(
    g: &mut GraphRows,
    record: &str,
    role: &'static str,
    login: &Option<String>,
) -> Result<()> {
    if let Some(login) = login {
        let key = format!("github-actor:{}", login.to_ascii_lowercase());
        g.node(
            "HistoryGitHubActor",
            &key,
            json!({"login":login.to_ascii_lowercase()}),
        )?;
        g.edge(role, record, &key, json!({}))?;
    }
    Ok(())
}

/// Public reference semantics are preserved both as typed graph edges and as a
/// compact property used to reconstruct exact evidence records.
fn reference(g: &mut GraphRows, record: &str, reference: &HistoryReference) -> Result<()> {
    let (key, id, workspace, target, explicit) = match reference {
        HistoryReference::TitleIdentifier { identifier } => (
            format!("title-ref:{identifier}"),
            identifier.clone(),
            None,
            None,
            false,
        ),
        HistoryReference::TitlePullRequest { repository, number } => (
            format!("pr-ref:{repository}#{number}"),
            format!("{repository}#{number}"),
            None,
            Some(pull_key(repository, *number)),
            false,
        ),
        HistoryReference::LinearLink {
            workspace,
            identifier,
            ..
        } => (
            format!("linear-ref:{workspace}:{identifier}"),
            identifier.clone(),
            Some(workspace.clone()),
            Some(external_key(workspace, identifier)),
            true,
        ),
        HistoryReference::ClosingIssue {
            repository, number, ..
        } => (
            format!("issue-ref:{repository}#{number}"),
            format!("{repository}#{number}"),
            None,
            Some(issue_key(repository, *number)),
            true,
        ),
    };
    g.node(
        "HistoryRef",
        &key,
        json!({"identifier":id,"workspace":workspace,"target_key":target}),
    )?;
    g.edge(
        "REFERS_TO",
        record,
        &key,
        json!({"explicit":explicit,"reference":encoded(reference)?}),
    )?;
    Ok(())
}

fn checkpoint(c: &mut Connection, repo: &str) -> Result<Option<HistoryCheckpoint>> {
    let r=rows(c,"MATCH (n:HistoryRepo {key:$key}) RETURN n.repository_record,n.generation,n.pull_updated_at,n.issue_updated_at,n.issues_enabled,n.reachable_digest",params([("key",string(&repo_key(repo)))]))?;
    let Some(row) = r.first() else {
        return Ok(None);
    };
    let merge_shas=rows(c,"MATCH (n:HistoryPullRequest {repository:$repo}) WHERE n.merge_sha IS NOT NULL RETURN DISTINCT n.merge_sha ORDER BY n.merge_sha",params([("repo",string(repo))]))?
        .iter().map(|r|text(&r[0]).map(str::to_owned)).collect::<Result<_>>()?;
    let observed_merges=rows(c,"MATCH (n:HistoryCommit {repository:$repo,files_observed:true}) RETURN n.sha ORDER BY n.sha",params([("repo",string(repo))]))?
        .iter().map(|r|text(&r[0]).map(str::to_owned)).collect::<Result<_>>()?;
    Ok(Some(HistoryCheckpoint {
        repository: decode(&row[0])?,
        generation: number(&row[1])?,
        pull_updated_at: optional_text(&row[2])?.map(|v| v.parse()).transpose()?,
        issue_updated_at: optional_text(&row[3])?.map(|v| v.parse()).transpose()?,
        github_issues_enabled: optional_bool(&row[4])?.context("missing issue state")?,
        reachable_digest: text(&row[5])?.to_owned(),
        merge_shas,
        observed_merges,
    }))
}

fn max_time<'a>(
    previous: Option<chrono::DateTime<chrono::Utc>>,
    values: impl Iterator<Item = &'a chrono::DateTime<chrono::Utc>>,
) -> Option<chrono::DateTime<chrono::Utc>> {
    previous.into_iter().chain(values.copied()).max()
}

fn reachable_digest(batch: &HistoryBatch) -> String {
    let mut shas = batch
        .reachable_commits
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    shas.sort_unstable();
    sha256_hex(&shas.join("\n"))
}

fn validate(batch: &HistoryBatch) -> Result<()> {
    let repo = &batch.repository.key;
    let valid_repo = repo.split_once('/').is_some_and(|(a, b)| {
        !a.is_empty()
            && !b.is_empty()
            && !b.contains('/')
            && repo.bytes().all(|c| {
                c.is_ascii_lowercase()
                    || c.is_ascii_digit()
                    || matches!(c, b'/' | b'.' | b'_' | b'-')
            })
    });
    ensure!(valid_repo, "noncanonical history repository key");
    let sha = |s: &str| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit());
    let reachable: BTreeSet<_> = batch.reachable_commits.iter().collect();
    ensure!(
        reachable.len() == batch.reachable_commits.len()
            && reachable.contains(&batch.repository.head)
            && reachable.iter().all(|s| sha(s)),
        "invalid reachable history scope"
    );
    let commits: BTreeSet<_> = batch.commits.iter().map(|c| &c.sha).collect();
    ensure!(
        commits.len() == batch.commits.len() && commits.is_subset(&reachable),
        "duplicate or out-of-scope commits"
    );
    ensure!(
        batch
            .commits
            .iter()
            .all(|c| c.parents.iter().all(|s| sha(s))),
        "invalid parent SHA"
    );
    let prs: BTreeSet<_> = batch.pull_requests.iter().map(|p| p.number).collect();
    let issues: BTreeSet<_> = batch.issues.iter().map(|i| i.number).collect();
    ensure!(
        !prs.contains(&0)
            && !issues.contains(&0)
            && prs.len() == batch.pull_requests.len()
            && issues.len() == batch.issues.len(),
        "duplicate or invalid provider number"
    );
    ensure!(
        batch.pull_requests.iter().all(|p| p
            .merge_sha
            .as_ref()
            .is_none_or(|s| p.state == PullState::Merged && sha(s))),
        "invalid merge commit"
    );
    let merges: BTreeSet<_> = batch.merge_changes.iter().map(|m| &m.sha).collect();
    ensure!(
        merges.len() == batch.merge_changes.len() && merges.is_subset(&reachable),
        "invalid merge change scope"
    );
    for change in &batch.merge_changes {
        let paths: BTreeSet<_> = change.changes.iter().map(|c| &c.path).collect();
        ensure!(
            paths.len() == change.changes.len()
                && paths.iter().all(|p| !p.is_empty()
                    && !p.starts_with('/')
                    && !p.split('/').any(|s| s == "..")),
            "invalid or duplicate historical source path"
        );
    }
    let mut ids = BTreeSet::new();
    let mut sources = BTreeSet::new();
    for issue in &batch.external_issues {
        ensure!(
            !issue.workspace.is_empty()
                && !issue.title.is_empty()
                && !issue.state.is_empty()
                && !issue.url.is_empty(),
            "missing authoritative issue metadata"
        );
        ensure!(
            issue
                .source_id
                .as_ref()
                .is_none_or(|id| uuid::Uuid::parse_str(id).is_ok())
                && issue
                    .reporter_id
                    .as_ref()
                    .is_none_or(|id| uuid::Uuid::parse_str(id).is_ok()),
            "invalid authoritative issue identity"
        );
        if let Some(id) = &issue.source_id {
            ensure!(
                sources.insert((&issue.workspace, id)),
                "duplicate authoritative issue source ID"
            );
        }
        for id in std::iter::once(&issue.identifier).chain(&issue.aliases) {
            ensure!(
                !id.is_empty() && ids.insert((&issue.workspace, id)),
                "duplicate or empty authoritative issue identifier"
            );
        }
    }
    Ok(())
}

/// Preserve the observed prior state when a provider reports a transition.
/// Repeated metadata with the same state need not create state observations.
fn state_observation(
    old: &BTreeMap<String, (String, chrono::DateTime<chrono::Utc>)>,
    g: &mut GraphRows,
    key: &str,
    state: &str,
    updated_at: chrono::DateTime<chrono::Utc>,
    collected_at: chrono::DateTime<chrono::Utc>,
) -> Result<()> {
    if let Some((previous_state, previous_time)) = old.get(key) {
        ensure!(
            updated_at >= *previous_time,
            "provider returned older history metadata"
        );
        if previous_state == state {
            return Ok(());
        }
    }
    let observed = StateObservation {
        state: state.to_owned(),
        updated_at,
        collected_at,
    };
    let observation_key = format!(
        "{key}:state:{}",
        sha256_hex(&encoded(&(state, updated_at))?)
    );
    g.node(
        "HistoryState",
        &observation_key,
        json!({"record":encoded(&observed)?}),
    )?;
    g.edge("OBSERVED_STATE", key, &observation_key, json!({}))?;
    Ok(())
}

/// Resolve source-confirmed identifiers and retain one storage identity even
/// when the provider moves an issue between teams. Older records without a
/// provider UUID can be upgraded from a matching confirmed identifier.
fn resolve_external_issues(
    c: &mut Connection,
    incoming: &[ExternalIssue],
) -> Result<Vec<(String, ExternalIssue)>> {
    if incoming.is_empty() {
        return Ok(Vec::new());
    }
    let stored = rows(
        c,
        "MATCH (n:HistoryExternalIssue) RETURN n.key,n.record",
        BTreeMap::new(),
    )?
    .into_iter()
    .map(|row| {
        let HistoricalRecord::ExternalIssue(issue) = decode(&row[1])? else {
            bail!("invalid authoritative issue record")
        };
        Ok((text(&row[0])?.to_owned(), issue))
    })
    .collect::<Result<Vec<_>>>()?;
    let mut used = BTreeSet::new();
    let mut resolved = Vec::new();
    for issue in incoming {
        let mut identifiers: BTreeSet<_> = std::iter::once(issue.identifier.clone())
            .chain(issue.aliases.clone())
            .collect();
        let matched: Vec<_> = stored
            .iter()
            .filter(|(_, prior)| {
                prior.workspace == issue.workspace
                    && ((issue.source_id.is_some() && issue.source_id == prior.source_id)
                        || identifiers.contains(&prior.identifier)
                        || prior.aliases.iter().any(|id| identifiers.contains(id)))
            })
            .collect();
        ensure!(
            matched.len() <= 1,
            "authoritative issue identifies multiple existing records"
        );
        let mut next = issue.clone();
        let key = if let Some((key, prior)) = matched.first() {
            ensure!(
                prior.source_id.is_none()
                    || next.source_id.is_none()
                    || prior.source_id == next.source_id,
                "conflicting authoritative issue source ID"
            );
            ensure!(
                next.updated_at >= prior.updated_at,
                "stale authoritative issue metadata"
            );
            identifiers.insert(prior.identifier.clone());
            identifiers.extend(prior.aliases.iter().cloned());
            if next.source_id.is_none() {
                next.source_id = prior.source_id.clone();
            }
            if next.reporter_id.is_none() && next.reporter == prior.reporter {
                next.reporter_id = prior.reporter_id.clone();
            }
            key.clone()
        } else {
            external_key(&next.workspace, &next.identifier)
        };
        ensure!(
            used.insert(key.clone()),
            "duplicate authoritative issue storage identity"
        );
        identifiers.remove(&next.identifier);
        next.aliases = identifiers.into_iter().collect();
        resolved.push((key, next));
    }
    Ok(resolved)
}

fn apply_batch(
    c: &mut Connection,
    batch: &HistoryBatch,
    previous: Option<&HistoryCheckpoint>,
    report: &HistoryImportReport,
    digest: &str,
    missing: &[Json],
) -> Result<()> {
    let repo = &batch.repository.key;
    let repo_parameter = || params([("repo", string(repo))]);
    let mut graph = GraphRows::default();
    let repo_id = repo_key(repo);
    let mut old_states = BTreeMap::new();
    let mut stored_states = rows(c, "MATCH (n:HistoryChange {repository:$repo}) WHERE n.state IS NOT NULL RETURN n.key,n.state,n.updated_at", repo_parameter())?;
    if !batch.external_issues.is_empty() {
        stored_states.extend(rows(
            c,
            "MATCH (n:HistoryExternalIssue) RETURN n.key,n.state,n.updated_at",
            BTreeMap::new(),
        )?);
    }
    for row in stored_states {
        old_states.insert(
            text(&row[0])?.to_owned(),
            (text(&row[1])?.to_owned(), text(&row[2])?.parse()?),
        );
    }

    // Replacing just the updated record's mutable evidence keeps old state
    // observations, immutable Git relations and other repositories intact.
    let change_keys = batch
        .pull_requests
        .iter()
        .map(|p| pull_key(repo, p.number))
        .chain(batch.issues.iter().map(|i| issue_key(repo, i.number)))
        .map(|key| json!(key))
        .collect::<Vec<_>>();
    for rel in ["OPENED_BY", "MERGED_BY", "REFERS_TO", "MERGED_AS"] {
        let q = format!(
            "UNWIND $rows AS key MATCH (n:HistoryChange {{key:key}})-[r:{rel}]->() DELETE r"
        );
        bulk(c, &q, &change_keys, false)?;
    }
    bulk(
        c,
        "UNWIND $rows AS key MATCH (n:HistoryChange {key:key}) SET n.present=false RETURN count(n)",
        missing,
        true,
    )?;
    let pull_updated = max_time(
        previous.and_then(|p| p.pull_updated_at),
        batch.pull_requests.iter().map(|p| &p.updated_at),
    );
    let issue_updated = max_time(
        previous.and_then(|p| p.issue_updated_at),
        batch.issues.iter().map(|p| &p.updated_at),
    );
    graph.node("HistoryRepo",&repo_id,json!({"repository_record":encoded(&batch.repository)?,"generation":report.generation,"pull_updated_at":pull_updated,"issue_updated_at":issue_updated,"last_batch":digest,"last_report":encoded(report)?,"issues_enabled":batch.github_issues_enabled,"reachable_digest":reachable_digest(batch)}))?;
    for commit in &batch.commits {
        let key = commit_key(repo, &commit.sha);
        graph.node("HistoryChange:HistoryCommit",&key,json!({"repository":repo,"sha":commit.sha,"title":commit.title,"record":encoded(&HistoricalRecord::Commit(commit.clone()))?,"updated_at":commit.committed_at}))?;
        graph.edge("HAS_CHANGE", &repo_id, &key, json!({}))?;
    }
    for p in &batch.pull_requests {
        let key = pull_key(repo, p.number);
        let state = match p.state {
            PullState::Open => "open",
            PullState::Closed => "closed",
            PullState::Merged => "merged",
        };
        state_observation(
            &old_states,
            &mut graph,
            &key,
            state,
            p.updated_at,
            batch.collected_at,
        )?;
        graph.node("HistoryChange:HistoryPullRequest",&key,json!({"repository":repo,"number":p.number,"title":p.title,"state":state,"updated_at":p.updated_at,"merge_sha":p.merge_sha,"merge_key":p.merge_sha.as_ref().map(|s|commit_key(repo,s)),"present":true,"record":encoded(&HistoricalRecord::PullRequest(p.clone()))?}))?;
        graph.edge("HAS_CHANGE", &repo_id, &key, json!({}))?;
        actor(&mut graph, &key, "OPENED_BY", &p.opener)?;
        actor(&mut graph, &key, "MERGED_BY", &p.merger)?;
        for r in &p.references {
            reference(&mut graph, &key, r)?;
        }
    }
    for i in &batch.issues {
        let key = issue_key(repo, i.number);
        let state = match i.state {
            IssueState::Open => "open",
            IssueState::Closed => "closed",
        };
        state_observation(
            &old_states,
            &mut graph,
            &key,
            state,
            i.updated_at,
            batch.collected_at,
        )?;
        graph.node("HistoryChange:HistoryIssue",&key,json!({"repository":repo,"number":i.number,"title":i.title,"state":state,"updated_at":i.updated_at,"present":true,"record":encoded(&HistoricalRecord::Issue(i.clone()))?}))?;
        graph.edge("HAS_CHANGE", &repo_id, &key, json!({}))?;
        actor(&mut graph, &key, "OPENED_BY", &i.opener)?;
        for r in &i.references {
            reference(&mut graph, &key, r)?;
        }
    }
    for (key, i) in resolve_external_issues(c, &batch.external_issues)? {
        state_observation(
            &old_states,
            &mut graph,
            &key,
            &i.state,
            i.updated_at,
            batch.collected_at,
        )?;
        graph.node("HistoryChange:HistoryExternalIssue",&key,json!({"title":i.title,"state":i.state,"updated_at":i.updated_at,"present":true,"record":encoded(&HistoricalRecord::ExternalIssue(i.clone()))?}))?;
        for id in std::iter::once(&i.identifier).chain(&i.aliases) {
            graph.node(
                "HistoryExternalAlias",
                &external_alias_key(&i.workspace, id),
                json!({"alias_key":external_key(&i.workspace,id),"target_key":key}),
            )?;
        }
    }
    for merge in &batch.merge_changes {
        for change in &merge.changes {
            let key = path_key(repo, &change.path);
            graph.node(
                "HistorySourcePath",
                &key,
                json!({"repository":repo,"path":change.path}),
            )?;
            graph.edge(
                "TOUCHED_FILE",
                &commit_key(repo, &merge.sha),
                &key,
                json!({"status":encoded(&change.status)?,"source":"git_first_parent_tree"}),
            )?;
        }
    }
    graph.write(c)?;

    // A shallow boundary may name a parent whose commit was not collected.
    // The preserved parent SHA remains in the compact record; later imports
    // create the typed parent edge once both endpoints are known.
    let parents=batch.commits.iter().flat_map(|commit|commit.parents.iter().map(move |parent| json!({"from":commit_key(repo,&commit.sha),"to":commit_key(repo,parent)}))).collect::<Vec<_>>();
    bulk(c,"UNWIND $rows AS r MATCH (a:HistoryCommit {key:r.from}), (b:HistoryCommit {key:r.to}) MERGE (a)-[:PARENT]->(b)",&parents,false)?;

    // Change only the membership delta. Retain historical commits when a
    // checkout moves to a branch that no longer contains them.
    let old_reachable = rows(
        c,
        "MATCH (n:HistoryCommit {repository:$repo,reachable:true}) RETURN n.key",
        repo_parameter(),
    )?
    .iter()
    .map(|r| text(&r[0]).map(str::to_owned))
    .collect::<Result<BTreeSet<_>>>()?;
    let current: BTreeSet<_> = batch
        .reachable_commits
        .iter()
        .map(|sha| commit_key(repo, sha))
        .collect();
    let remove = old_reachable
        .difference(&current)
        .map(|key| json!(key))
        .collect::<Vec<_>>();
    let add = current
        .difference(&old_reachable)
        .map(|key| json!(key))
        .collect::<Vec<_>>();
    bulk(c,"UNWIND $rows AS key MATCH (n:HistoryCommit {key:key}) SET n.reachable=false RETURN count(n)",&remove,true)?;
    bulk(c,"UNWIND $rows AS key MATCH (n:HistoryCommit {key:key}) SET n.reachable=true RETURN count(n)",&add,true)?;
    let observed = batch
        .merge_changes
        .iter()
        .map(|m| json!(commit_key(repo, &m.sha)))
        .collect::<Vec<_>>();
    bulk(c,"UNWIND $rows AS key MATCH (n:HistoryCommit {key:key}) SET n.files_observed=true RETURN count(n)",&observed,true)?;

    // Newly reachable merges may correspond to unchanged PR metadata.
    c.query_with_params(
        "MATCH (p:HistoryPullRequest {repository:$repo}) SET p.reachable=CASE WHEN p.merge_sha IS NULL THEN null ELSE false END",
        repo_parameter(),
    )?;
    c.query_with_params("MATCH (p:HistoryPullRequest {repository:$repo}), (m:HistoryCommit {key:p.merge_key}) MERGE (p)-[:MERGED_AS]->(m) SET p.reachable=m.reachable",repo_parameter())?;
    c.query(
        "MATCH (r:HistoryRef), (n:HistoryChange {key:r.target_key}) MERGE (r)-[:RESOLVES_TO]->(n)",
    )?;
    c.query("MATCH (r:HistoryRef), (a:HistoryExternalAlias {alias_key:r.target_key}), (n:HistoryChange {key:a.target_key}) MERGE (r)-[:RESOLVES_TO]->(n)")?;
    Ok(())
}

// A provider's overlapping watermark intentionally replays recent items.
// Compare compact records and current presence before staging an incremental
// write. A complete scan reconciles only items actually missing from it.
fn effective_batch(c: &mut Connection, batch: &HistoryBatch) -> Result<(HistoryBatch, Vec<Json>)> {
    let repo = &batch.repository.key;
    let mut incoming = BTreeMap::new();
    for commit in &batch.commits {
        incoming.insert(
            commit_key(repo, &commit.sha),
            encoded(&HistoricalRecord::Commit(commit.clone()))?,
        );
    }
    for pull in &batch.pull_requests {
        incoming.insert(
            pull_key(repo, pull.number),
            encoded(&HistoricalRecord::PullRequest(pull.clone()))?,
        );
    }
    for issue in &batch.issues {
        incoming.insert(
            issue_key(repo, issue.number),
            encoded(&HistoricalRecord::Issue(issue.clone()))?,
        );
    }
    let external = resolve_external_issues(c, &batch.external_issues)?;
    for (key, issue) in &external {
        incoming.insert(
            key.clone(),
            encoded(&HistoricalRecord::ExternalIssue(issue.clone()))?,
        );
    }
    let keys = incoming.keys().map(|key| json!(key)).collect::<Vec<_>>();
    let mut equal = BTreeSet::new();
    for chunk in keys.chunks(512) {
        let stored = rows(
            c,
            "UNWIND $keys AS key MATCH (n:HistoryChange {key:key}) RETURN n.key,n.record,n.present",
            params([("keys", as_value(&json!(chunk))?)]),
        )?;
        for row in stored {
            let key = text(&row[0])?;
            if incoming
                .get(key)
                .is_some_and(|record| text(&row[1]).is_ok_and(|stored| stored == record))
                && optional_bool(&row[2])? != Some(false)
            {
                equal.insert(key.to_owned());
            }
        }
    }
    let mut missing = Vec::new();
    for (full, label) in [
        (batch.full_pulls, "HistoryPullRequest"),
        (batch.full_issues, "HistoryIssue"),
    ] {
        if full {
            let stored = rows(
                c,
                &format!("MATCH (n:{label} {{repository:$repo,present:true}}) RETURN n.key"),
                params([("repo", string(repo))]),
            )?;
            for row in stored {
                let key = text(&row[0])?;
                if !incoming.contains_key(key) {
                    missing.push(json!(key));
                }
            }
        }
    }
    let mut effective = batch.clone();
    effective
        .commits
        .retain(|x| !equal.contains(&commit_key(repo, &x.sha)));
    effective
        .pull_requests
        .retain(|x| !equal.contains(&pull_key(repo, x.number)));
    effective
        .issues
        .retain(|x| !equal.contains(&issue_key(repo, x.number)));
    effective.external_issues = external
        .into_iter()
        .filter_map(|(key, issue)| (!equal.contains(&key)).then_some(issue))
        .collect();
    Ok((effective, missing))
}

impl HistoryStore for RelateHistoryStore {
    fn checkpoint(&self, repository: &str) -> Result<Option<HistoryCheckpoint>> {
        Ok(self.read(|c| checkpoint(c, repository))?.flatten())
    }

    fn apply(&self, batch: &HistoryBatch) -> Result<HistoryImportReport> {
        let mut batch = batch.clone();
        for merge in &mut batch.merge_changes {
            merge.changes.sort_by(|a, b| a.path.cmp(&b.path));
            merge.changes.dedup();
        }
        let batch = &batch;
        validate(batch)?;
        let lock_path = self.path.with_extension("history.lock");
        let lock = FileOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(lock_path)?;
        lock.lock()?;
        let before = file_identity(&self.path)?;
        let repo = &batch.repository.key;
        let digest = sha256_hex(&encoded(batch)?);
        let existing = self.read(|c| {
            let result = rows(
                c,
                "MATCH (n:HistoryRepo {key:$repo}) WHERE n.last_batch=$digest RETURN n.last_report",
                params([
                    ("repo", string(&repo_key(repo))),
                    ("digest", string(&digest)),
                ]),
            )?;
            let replay = result
                .first()
                .map(|row| decode::<HistoryImportReport>(&row[0]))
                .transpose()?;
            if replay.is_some() {
                return Ok((replay, None, None));
            }
            let previous = checkpoint(c, repo)?;
            ensure!(
                previous.as_ref().map(|p| p.generation) == batch.base_generation,
                "history checkpoint advanced; recollect before retrying"
            );
            let effective = effective_batch(c, batch)?;
            Ok((None, previous, Some(effective)))
        })?;
        let (previous, effective, missing) = match existing {
            Some((Some(report), _, _)) => return Ok(report),
            Some((None, previous, Some((effective, missing)))) => (previous, effective, missing),
            None => {
                ensure!(
                    batch.base_generation.is_none(),
                    "missing history database for existing checkpoint"
                );
                (None, batch.clone(), Vec::new())
            }
            _ => bail!("missing history import plan"),
        };
        let observed: BTreeSet<_> = previous
            .as_ref()
            .into_iter()
            .flat_map(|p| p.observed_merges.iter())
            .collect();
        ensure!(
            effective
                .merge_changes
                .iter()
                .all(|m| !observed.contains(&m.sha)),
            "merge paths were already observed; recollect from current history checkpoint"
        );
        let no_op = previous.as_ref().is_some_and(|p| {
            p.repository == batch.repository
                && p.github_issues_enabled == batch.github_issues_enabled
                && p.reachable_digest == reachable_digest(batch)
        }) && effective.commits.is_empty()
            && effective.pull_requests.is_empty()
            && effective.issues.is_empty()
            && effective.merge_changes.is_empty()
            && effective.external_issues.is_empty()
            && missing.is_empty();
        let generation = if no_op {
            batch.base_generation.unwrap()
        } else {
            batch
                .base_generation
                .unwrap_or(0)
                .checked_add(1)
                .context("history generation overflow")?
        };
        let report = HistoryImportReport {
            repository: repo.clone(),
            generation,
            commits: effective.commits.len(),
            pull_requests: effective.pull_requests.len(),
            issues: effective.issues.len(),
            observed_merge_changes: effective.merge_changes.len(),
            observed_files: effective
                .merge_changes
                .iter()
                .map(|m| m.changes.len())
                .sum(),
        };
        if no_op {
            return Ok(report);
        }
        // The adjacent private directory is ours while the writer lock is
        // held. Remove only known staging files left by an interrupted writer.
        let work = self.path.with_extension("history-stage");
        let stage = work.join("pending.rl");
        let compact = work.join("compact.rl");
        if work.exists() {
            let meta = fs::symlink_metadata(&work)?;
            ensure!(
                meta.is_dir() && !meta.file_type().is_symlink(),
                "unexpected history staging folder"
            );
            for path in [&stage, &compact] {
                if path.exists() {
                    fs::remove_file(path)?;
                }
            }
            fs::remove_dir(&work)?;
        }
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&work)?;
        if before.is_some() {
            fs::copy(&self.path, &stage)?;
        }
        let result = (|| -> Result<()> {
            let db = Database::open_with(
                path_text(&stage)?,
                OpenOptions {
                    checkpoint_interval: Some(Duration::ZERO),
                    ..OpenOptions::with_mode(OpenMode::Writable)
                },
            )?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&stage, fs::Permissions::from_mode(0o600))?;
            }
            let mut c = db.connect()?;
            if before.is_some() {
                verify_schema(&mut c)?;
            } else {
                initialize_schema(&mut c)?;
            }
            apply_batch(
                &mut c,
                &effective,
                previous.as_ref(),
                &report,
                &digest,
                &missing,
            )?;
            drop(c);
            drop(db);
            // A .rl bundle retains its previous maximum allocation. A
            // native clone publishes exactly the loaded graph with a fresh WAL
            // and drops obsolete pages before we expose the new snapshot.
            Database::clone(
                path_text(&stage)?,
                path_text(&compact)?,
                CloneOptions::default(),
            )?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&compact, fs::Permissions::from_mode(0o600))?;
            }
            File::open(&compact)?.sync_all()?;
            ensure!(
                file_identity(&self.path)? == before,
                "history file changed during staging; recollect before publication"
            );
            fs::rename(&compact, &self.path)?;
            File::open(self.path.parent().context("history parent missing")?)?.sync_all()?;
            Ok(())
        })();
        for path in [&stage, &compact] {
            if path.exists() {
                let _ = fs::remove_file(path);
            }
        }
        let _ = fs::remove_dir(&work);
        result?;
        Ok(report)
    }

    fn search(&self, query: &HistoryQuery, limit: usize) -> Result<Vec<HistoryHit>> {
        let limit = limit.min(MAX_RESULTS);
        if limit == 0 {
            return Ok(Vec::new());
        }
        Ok(self.read(|c| search(c, query, limit))?.unwrap_or_default())
    }
}

fn exact_rows(c: &mut Connection, key: &str) -> Result<Vec<Vec<Value>>> {
    rows(c,"MATCH (n:HistoryChange {key:$key}) RETURN n.key,n.repository,n.record,n.reachable,n.present",params([("key",string(key))]))
}

fn ref_matches(
    reference: &HistoryReference,
    identifier: &str,
    workspace: Option<&str>,
    explicit_only: bool,
) -> bool {
    match reference {
        HistoryReference::TitleIdentifier { identifier: id } => {
            !explicit_only && workspace.is_none() && id == identifier
        }
        HistoryReference::TitlePullRequest { repository, number } => {
            !explicit_only && workspace.is_none() && format!("{repository}#{number}") == identifier
        }
        HistoryReference::LinearLink {
            workspace: w,
            identifier: id,
            ..
        } => workspace.is_none_or(|value| value == w) && id == identifier,
        HistoryReference::ClosingIssue {
            repository, number, ..
        } => workspace.is_none() && format!("{repository}#{number}") == identifier,
    }
}

fn search(c: &mut Connection, query: &HistoryQuery, limit: usize) -> Result<Vec<HistoryHit>> {
    let data=match query {
        HistoryQuery::Commit{repository,sha}=>exact_rows(c,&commit_key(repository,sha))?,
        HistoryQuery::PullRequest{repository,number}=>exact_rows(c,&pull_key(repository,*number))?,
        HistoryQuery::Issue{repository,number}=>exact_rows(c,&issue_key(repository,*number))?,
        HistoryQuery::ExternalIssue{workspace,identifier}=>{
            let aliased=rows(c,"MATCH (a:HistoryExternalAlias {key:$key}), (n:HistoryExternalIssue {key:a.target_key}) RETURN n.key,n.repository,n.record,n.reachable,n.present",params([("key",string(&external_alias_key(workspace,identifier)))]))?;
            if aliased.is_empty(){exact_rows(c,&external_key(workspace,identifier))?}else{aliased}
        },
        HistoryQuery::File{repository,path}=>rows(c,"MATCH (f:HistorySourcePath {key:$path})<-[t:TOUCHED_FILE]-(m:HistoryCommit)<-[:MERGED_AS]-(n:HistoryPullRequest) RETURN n.key,n.repository,n.record,n.reachable,n.present,m.sha,t.status ORDER BY n.reachable DESC,n.updated_at DESC,n.key LIMIT $limit",params([("path",string(&path_key(repository,path))),("limit",integer(limit))]))?,
        HistoryQuery::Reference{identifier,workspace,explicit_only}=>rows(c,"MATCH (r:HistoryRef {identifier:$identifier})<-[e:REFERS_TO]-(n:HistoryChange) WHERE ($workspace IS NULL OR r.workspace=$workspace) AND (NOT $explicit OR e.explicit=true) RETURN DISTINCT n.key,n.repository,n.record,n.reachable,n.present ORDER BY n.key LIMIT $limit",params([("identifier",string(identifier)),("workspace",workspace.as_deref().map_or(Value::Null,string)),("explicit",Value::Bool(*explicit_only)),("limit",integer(limit))]))?,
        HistoryQuery::Title{query,repository}=>{
            let words=query.split(|c:char|!c.is_alphanumeric()).filter(|s|!s.is_empty()).take(32).collect::<Vec<_>>().join(" ");
            if words.is_empty(){return Ok(Vec::new())}
            let mut p=params([("query",string(&words)),("limit",integer(limit))]);
            let pattern=if let Some(repo)=repository {p.insert("repo".into(),string(repo));"(n:HistoryChange {repository:$repo})"} else {"(n:HistoryChange)"};
            rows(c,&format!("MATCH {pattern} SEARCH n IN (FULLTEXT INDEX history_titles FOR $query LIMIT $limit) SCORE AS score RETURN n.key,n.repository,n.record,n.reachable,n.present ORDER BY score DESC,n.key"),p)?
        }
    };
    let mut hits = Vec::new();
    for row in data.into_iter().take(limit) {
        let record: HistoricalRecord = decode(&row[2])?;
        let evidence = match query {
            HistoryQuery::File { path, .. } => HistoryEvidence::FirstParentFileChange {
                merge_sha: text(&row[5])?.to_owned(),
                path: path.clone(),
                status: decode(&row[6])?,
            },
            HistoryQuery::Reference {
                identifier,
                workspace,
                explicit_only,
            } => {
                let refs = match &record {
                    HistoricalRecord::PullRequest(p) => &p.references,
                    HistoricalRecord::Issue(i) => &i.references,
                    _ => bail!("unexpected reference record"),
                };
                let reference = refs
                    .iter()
                    .find(|r| ref_matches(r, identifier, workspace.as_deref(), true))
                    .or_else(|| {
                        refs.iter().find(|r| {
                            ref_matches(r, identifier, workspace.as_deref(), *explicit_only)
                        })
                    })
                    .context("missing matching reference")?;
                HistoryEvidence::Reference {
                    reference: reference.clone(),
                }
            }
            HistoryQuery::Title { .. } => HistoryEvidence::TitleSearch,
            _ => HistoryEvidence::ExactIdentity,
        };
        let observations=rows(c,"MATCH (n:HistoryChange {key:$key})-[:OBSERVED_STATE]->(s:HistoryState) RETURN s.record",params([("key",row[0].clone())]))?;
        let mut state_observations = observations
            .iter()
            .map(|r| decode::<StateObservation>(&r[0]))
            .collect::<Result<Vec<_>>>()?;
        state_observations.sort_by_key(|s| (s.updated_at, s.collected_at));
        hits.push(HistoryHit {
            repository: optional_text(&row[1])?,
            record,
            reachable: optional_bool(&row[3])?,
            present: optional_bool(&row[4])?,
            evidence,
            state_observations,
        });
    }
    Ok(hits)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn moment(s: &str) -> chrono::DateTime<chrono::Utc> {
        s.parse().unwrap()
    }
    fn batch() -> HistoryBatch {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let created = moment("2026-01-01T00:00:00Z");
        let updated = moment("2026-01-02T00:00:00Z");
        let repository = HistoryRepository {
            key: "team/infra".into(),
            alias: "infra".into(),
            head: b.clone(),
            branch: "main".into(),
            shallow: false,
        };
        let commit = |sha: &str, parents: Vec<String>, title: &str| HistoryCommit {
            sha: sha.into(),
            parents,
            author_name: "Local author".into(),
            committer_name: "Local committer".into(),
            authored_at: created,
            committed_at: updated,
            title: title.into(),
        };
        let pull = HistoryPullRequest {
            number: 7,
            title: "feat: water access controls IP-42".into(),
            declared_kind: Some(DeclaredKind::Feat),
            state: PullState::Merged,
            is_draft: false,
            opener: Some("opener".into()),
            merger: Some("merger".into()),
            created_at: created,
            updated_at: updated,
            closed_at: Some(updated),
            merged_at: Some(updated),
            base: "main".into(),
            head: "feature".into(),
            merge_sha: Some(b.clone()),
            url: "https://github.com/team/infra/pull/7".into(),
            references: vec![
                HistoryReference::TitleIdentifier {
                    identifier: "IP-42".into(),
                },
                HistoryReference::LinearLink {
                    workspace: "team".into(),
                    identifier: "IP-42".into(),
                    url: "https://linear.app/team/issue/IP-42/water-access".into(),
                },
                HistoryReference::TitlePullRequest {
                    repository: "team/sdk".into(),
                    number: 9,
                },
            ],
        };
        let issue = HistoryIssue {
            number: 8,
            title: "Water access proposal".into(),
            declared_kind: None,
            state: IssueState::Open,
            opener: Some("reporter".into()),
            created_at: created,
            updated_at: created,
            closed_at: None,
            labels: vec!["proposal".into()],
            url: "https://github.com/team/infra/issues/8".into(),
            references: vec![],
        };
        HistoryBatch {
            repository,
            base_generation: None,
            collected_at: updated,
            full_pulls: true,
            full_issues: true,
            github_issues_enabled: true,
            reachable_commits: vec![a.clone(), b.clone()],
            commits: vec![
                commit(&a, vec![], "initial"),
                commit(&b, vec![a], "water access"),
            ],
            pull_requests: vec![pull],
            issues: vec![issue],
            merge_changes: vec![MergeChanges {
                sha: b.clone(),
                changes: vec![HistoricalFileChange {
                    path: "src/water.ts".into(),
                    status: FileChangeStatus::Added,
                }],
            }],
            external_issues: vec![],
        }
    }

    #[test]
    fn authoritative_issue_renames_keep_historical_links_and_one_record() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let store = RelateHistoryStore::open(scratch.path().join("history.rl"))?;
        let seed = batch();
        store.apply(&seed)?;
        let mut update = seed.clone();
        update.full_pulls = false;
        update.full_issues = false;
        update.merge_changes.clear();
        update.commits.clear();
        update.pull_requests.clear();
        update.issues.clear();
        update.base_generation = Some(1);
        update.collected_at = moment("2026-01-03T00:00:00Z");
        let source = "a28aa7bd-1ce6-47c1-a3c5-e51b3a20aac1";
        let reporter = "32caf4c1-011c-4e89-8282-28b081c6db43";
        let mut issue = json!({"workspace":"team","identifier":"OTH-42","title":"Water access proposal","reporter":"Actual issue reporter","reporter_id":reporter,"source_id":source,"aliases":["IP-42"],"created_at":"2025-12-31T00:00:00Z","updated_at":"2026-01-03T00:00:00Z","state":"accepted","url":"https://linear.app/team/issue/OTH-42/water-access"});
        update.external_issues = vec![serde_json::from_value(issue.clone())?];
        store.apply(&update)?;
        let query = |identifier: &str| HistoryQuery::ExternalIssue {
            workspace: "team".into(),
            identifier: identifier.into(),
        };
        let old = store.search(&query("IP-42"), 20)?;
        let canonical = store.search(&query("OTH-42"), 20)?;
        assert_eq!(
            old.len(),
            1,
            "historical reference must resolve to the authoritative issue"
        );
        assert_eq!(old, canonical);
        assert_eq!(serde_json::to_value(&old[0].record)?["source_id"], source);
        let resolved = store.read(|c| rows(c,"MATCH (r:HistoryRef {identifier:'IP-42'})-[:RESOLVES_TO]->(n:HistoryExternalIssue) RETURN n.key",BTreeMap::new()))?.unwrap();
        assert_eq!(resolved.len(), 1);
        update.base_generation = Some(2);
        update.collected_at = moment("2026-01-04T00:00:00Z");
        issue["identifier"] = json!("MIRA-42");
        issue["aliases"] = json!([]);
        issue["state"] = json!("done");
        issue["updated_at"] = json!("2026-01-04T00:00:00Z");
        issue["url"] = json!("https://linear.app/team/issue/MIRA-42/water-access");
        update.external_issues = vec![serde_json::from_value(issue.clone())?];
        store.apply(&update)?;
        let latest = store.search(&query("MIRA-42"), 20)?;
        assert_eq!(latest.len(), 1);
        assert_eq!(latest, store.search(&query("IP-42"), 20)?);
        assert_eq!(latest, store.search(&query("OTH-42"), 20)?);
        assert_eq!(latest[0].state_observations.len(), 2);
        assert_eq!(
            store
                .read(|c| rows(
                    c,
                    "MATCH (n:HistoryExternalIssue) RETURN count(n)",
                    BTreeMap::new()
                ))?
                .unwrap(),
            vec![vec![Value::Int(1)]]
        );
        let after = fs::read(&store.path)?;
        update.base_generation = Some(3);
        assert_eq!(store.apply(&update)?.generation, 3);
        assert_eq!(fs::read(&store.path)?, after);
        issue["identifier"] = json!("OTHER-42");
        issue["source_id"] = json!("1d6dcc42-7038-47fb-9750-6b42b2b293d2");
        issue["aliases"] = json!(["IP-42"]);
        update.external_issues = vec![serde_json::from_value(issue)?];
        assert!(store.apply(&update).is_err());
        assert_eq!(fs::read(&store.path)?, after);
        Ok(())
    }

    #[test]
    fn history_refuses_a_code_graph_without_touching_it() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let path = scratch.path().join("code.rl");
        let code = crate::adapters::relate_store::RelateStore::open(&path, true)?;
        code.write(|c| {
            c.query("CREATE (:CodeNode {id:'synthetic-node'})")?;
            Ok(())
        })?;
        drop(code);
        let original = fs::read(&path)?;
        assert!(
            RelateHistoryStore::open(&path).is_err(),
            "history must reject a code graph"
        );
        assert_eq!(fs::read(&path)?, original);

        // A file may have been absent at configuration time and replaced
        // afterward. Validate the current snapshot at every read/write.
        let later = scratch.path().join("history.rl");
        let history = RelateHistoryStore::open(&later)?;
        fs::copy(&path, &later)?;
        assert!(history.checkpoint("team/infra").is_err());
        assert!(history
            .search(
                &HistoryQuery::Title {
                    query: "code".into(),
                    repository: None
                },
                1
            )
            .is_err());
        assert!(history.apply(&batch()).is_err());
        assert_eq!(fs::read(&later)?, original);
        Ok(())
    }

    #[test]
    fn history_retry_roles_reachability_and_observed_source_paths() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let store = RelateHistoryStore::open(scratch.path().join("history.rl"))?;
        let batch = batch();
        let report = store.apply(&batch)?;
        assert_eq!(report.generation, 1);
        let snapshot = fs::read(&store.path)?;
        assert_eq!(store.apply(&batch)?, report);
        assert_eq!(fs::read(&store.path)?, snapshot);
        let checkpoint = store.checkpoint("team/infra")?.unwrap();
        let mut unchanged = batch.clone();
        unchanged.base_generation = Some(1);
        unchanged.full_pulls = false;
        unchanged.full_issues = false;
        unchanged.merge_changes.clear();
        unchanged.collected_at = moment("2026-01-03T00:00:00Z");
        let unchanged_report = store.apply(&unchanged)?;
        assert_eq!(unchanged_report.generation, 1);
        assert_eq!(
            (
                unchanged_report.commits,
                unchanged_report.pull_requests,
                unchanged_report.issues
            ),
            (0, 0, 0)
        );
        assert_eq!(fs::read(&store.path)?, snapshot);
        assert_eq!(
            checkpoint.observed_merges.as_slice(),
            std::slice::from_ref(&batch.repository.head)
        );
        let file = HistoryQuery::File {
            repository: "team/infra".into(),
            path: "src/water.ts".into(),
        };
        let hits = store.search(&file, 20)?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].reachable, Some(true));
        let HistoricalRecord::PullRequest(p) = &hits[0].record else {
            panic!("missing PR")
        };
        assert_eq!(p.opener.as_deref(), Some("opener"));
        assert_eq!(p.merger.as_deref(), Some("merger"));
        assert!(matches!(
            hits[0].evidence,
            HistoryEvidence::FirstParentFileChange {
                status: FileChangeStatus::Added,
                ..
            }
        ));
        let query = HistoryQuery::Reference {
            identifier: "IP-42".into(),
            workspace: Some("team".into()),
            explicit_only: true,
        };
        let hits = store.search(&query, 20)?;
        assert_eq!(hits.len(), 1);
        assert!(matches!(
            hits[0].evidence,
            HistoryEvidence::Reference {
                reference: HistoryReference::LinearLink { .. }
            }
        ));
        let miss = HistoryQuery::Reference {
            identifier: "IP-42".into(),
            workspace: Some("wrong".into()),
            explicit_only: true,
        };
        assert!(store.search(&miss, 20)?.is_empty());
        let title = HistoryQuery::Title {
            query: "water access controls".into(),
            repository: Some("team/infra".into()),
        };
        assert!(!store.search(&title, 20)?.is_empty());

        // An updated issue closes, and a branch switch leaves an independently
        // observed historical PR/merge out of the current checkout scope.
        let mut delta = batch.clone();
        delta.base_generation = Some(1);
        delta.collected_at = moment("2026-01-03T00:00:00Z");
        delta.repository.head = batch.reachable_commits[0].clone();
        delta.reachable_commits = vec![delta.repository.head.clone()];
        delta.commits.clear();
        delta.pull_requests.clear();
        delta.merge_changes.clear();
        delta.full_pulls = false;
        delta.full_issues = false;
        delta.issues[0].state = IssueState::Closed;
        delta.issues[0].updated_at = delta.collected_at;
        delta.issues[0].closed_at = Some(delta.collected_at);
        assert_eq!(store.apply(&delta)?.generation, 2);
        let hit = store.search(&file, 20)?.pop().unwrap();
        assert_eq!(hit.reachable, Some(false));
        assert_eq!(hit.present, Some(true));
        let issue = store
            .search(
                &HistoryQuery::Issue {
                    repository: "team/infra".into(),
                    number: 8,
                },
                20,
            )?
            .pop()
            .unwrap();
        assert_eq!(
            issue
                .state_observations
                .iter()
                .map(|s| s.state.as_str())
                .collect::<Vec<_>>(),
            ["open", "closed"]
        );
        // Interleaved stale work cannot overwrite the complete published graph.
        assert!(store.apply(&batch).is_err());
        let mut invalid = delta.clone();
        invalid.base_generation = Some(2);
        invalid.reachable_commits.push("c".repeat(40));
        let before = fs::read(&store.path)?;
        assert!(store.apply(&invalid).is_err());
        assert_eq!(fs::read(&store.path)?, before);

        let mut reconcile = delta.clone();
        reconcile.base_generation = Some(2);
        reconcile.full_pulls = true;
        reconcile.full_issues = true;
        reconcile.issues.clear();
        store.apply(&reconcile)?;
        let mut authority = reconcile.clone();
        authority.base_generation = Some(3);
        authority.full_pulls = false;
        authority.full_issues = false;
        authority.external_issues = vec![ExternalIssue {
            workspace: "team".into(),
            identifier: "IP-42".into(),
            title: "Water access proposal".into(),
            reporter: Some("issue-reporter".into()),
            source_id: None,
            reporter_id: None,
            aliases: vec![],
            created_at: moment("2025-12-31T00:00:00Z"),
            updated_at: moment("2026-01-03T00:00:00Z"),
            state: "accepted".into(),
            url: "https://linear.app/team/issue/IP-42/water-access".into(),
        }];
        store.apply(&authority)?;
        let hit = store
            .search(
                &HistoryQuery::ExternalIssue {
                    workspace: "team".into(),
                    identifier: "IP-42".into(),
                },
                20,
            )?
            .pop()
            .unwrap();
        assert!(hit.repository.is_none());
        assert!(
            matches!(hit.record,HistoricalRecord::ExternalIssue(ExternalIssue{reporter:Some(ref name),..})if name=="issue-reporter")
        );
        assert_eq!(store.search(&file, 20)?[0].present, Some(false));
        assert_eq!(
            store.search(
                &HistoryQuery::Issue {
                    repository: "team/infra".into(),
                    number: 8
                },
                20
            )?[0]
                .present,
            Some(false)
        );
        Ok(())
    }
}
