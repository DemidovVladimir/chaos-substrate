//! Read-only history collection. GitHub bodies exist only while extracting
//! observed links from the current page.

use crate::domain::history::*;
use crate::ports::history::HistorySource;
use anyhow::{bail, ensure, Context, Result};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Copy, Default)]
pub struct GitHubHistorySource;

fn git(root: &Path, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>> {
    let mut command = Command::new("git");
    command.arg("-C").arg(root).args(args);
    if let Some(input) = input {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("starting Git history command")?;
        // Git may return a large diff while reading many SHAs. Feed the
        // pipe concurrently so neither producer waits on the other.
        let mut pipe = child.stdin.take().context("Git stdin unavailable")?;
        let input = input.to_vec();
        let writer = std::thread::spawn(move || pipe.write_all(&input));
        let output = child.wait_with_output()?;
        writer
            .join()
            .map_err(|_| anyhow::anyhow!("Git stdin writer panicked"))??;
        ensure!(output.status.success(), "Git {} failed", args[0]);
        Ok(output.stdout)
    } else {
        let output = command.output().context("starting Git history command")?;
        ensure!(output.status.success(), "Git {} failed", args[0]);
        Ok(output.stdout)
    }
}

fn git_text(root: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8(git(root, args, None)?)?
        .trim_end_matches(['\r', '\n'])
        .to_string())
}

fn sha_valid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn repo_slug(s: &str) -> Option<String> {
    let (owner, repo) = s.split_once('/')?;
    let valid = |part: &str| {
        !part.is_empty()
            && !matches!(part, "." | "..")
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    (valid(owner) && valid(repo)).then(|| s.to_ascii_lowercase())
}

fn remote_slug(url: &str) -> Result<String> {
    let path = if let Some(path) = url.strip_prefix("git@github.com:") {
        path.to_owned()
    } else {
        let url = reqwest::Url::parse(url).context("invalid GitHub origin")?;
        ensure!(
            url.host_str() == Some("github.com"),
            "origin must be on github.com"
        );
        ensure!(
            matches!(url.scheme(), "https" | "ssh"),
            "unsupported origin protocol"
        );
        url.path().trim_start_matches('/').to_string()
    };
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    repo_slug(path).context("origin must name a GitHub owner/repository")
}

fn nul_fields(bytes: &[u8]) -> Result<Vec<&str>> {
    let text = std::str::from_utf8(bytes).context("Git history contains invalid UTF-8")?;
    if text.is_empty() {
        return Ok(Vec::new());
    }
    ensure!(text.ends_with('\0'), "unterminated Git record");
    Ok(text[..text.len() - 1].split('\0').collect())
}

fn parse_git_log(bytes: &[u8]) -> Result<Vec<HistoryCommit>> {
    let fields = nul_fields(bytes)?;
    ensure!(fields.len() % 7 == 0, "malformed Git metadata record");
    fields
        .as_chunks::<7>()
        .0
        .iter()
        .map(|f| {
            ensure!(sha_valid(f[0]), "invalid Git commit SHA");
            let parents = f[1]
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            ensure!(parents.iter().all(|p| sha_valid(p)), "invalid parent SHA");
            Ok(HistoryCommit {
                sha: f[0].to_owned(),
                parents,
                authored_at: f[2].parse()?,
                committed_at: f[3].parse()?,
                author_name: f[4].to_owned(),
                committer_name: f[5].to_owned(),
                title: f[6].to_owned(),
            })
        })
        .collect()
}

fn parse_merge_changes(bytes: &[u8], shas: &BTreeSet<String>) -> Result<Vec<MergeChanges>> {
    let mut rows: BTreeMap<&str, Vec<HistoricalFileChange>> =
        shas.iter().map(|s| (s.as_str(), Vec::new())).collect();
    let mut fields = nul_fields(bytes)?.into_iter();
    let mut current = None;
    while let Some(field) = fields.next() {
        if shas.contains(field) {
            current = Some(field);
            continue;
        }
        let status = match field {
            "A" => FileChangeStatus::Added,
            "M" => FileChangeStatus::Modified,
            "D" => FileChangeStatus::Deleted,
            "T" => FileChangeStatus::TypeChanged,
            "U" => FileChangeStatus::Unmerged,
            "X" => FileChangeStatus::Unknown,
            "B" => FileChangeStatus::BrokenPair,
            _ => bail!("unexpected Git tree-diff status"),
        };
        let path = fields.next().context("Git tree diff has no path")?;
        rows.get_mut(current.context("Git tree diff has no commit")?)
            .context("unexpected Git tree-diff commit")?
            .push(HistoricalFileChange {
                path: path.to_owned(),
                status,
            });
    }
    Ok(rows
        .into_iter()
        .map(|(sha, mut changes)| {
            changes.sort_by(|a, b| a.path.cmp(&b.path));
            changes.dedup();
            MergeChanges {
                sha: sha.to_owned(),
                changes,
            }
        })
        .collect())
}

fn first_parent_changes(
    root: &Path,
    merges: &BTreeSet<String>,
    parents: &BTreeMap<String, Vec<String>>,
) -> Result<Vec<MergeChanges>> {
    if merges.is_empty() {
        return Ok(Vec::new());
    }
    // diff-tree -m --first-parent may emit one diff per parent. Explicitly
    // specifying one parent gives the intended comparison.
    let input = merges
        .iter()
        .map(|sha| {
            let parents = parents.get(sha).context("merge absent from Git ancestry")?;
            Ok(match parents.first() {
                Some(parent) => format!("{sha} {parent}"),
                None => sha.clone(),
            })
        })
        .collect::<Result<Vec<_>>>()?
        .join("\n")
        + "\n";
    parse_merge_changes(
        &git(
            root,
            &[
                "diff-tree",
                "--stdin",
                "--root",
                "-r",
                "--name-status",
                "--no-renames",
                "-z",
            ],
            Some(input.as_bytes()),
        )?,
        merges,
    )
}

fn title_references(title: &str, repository: &str) -> BTreeSet<HistoryReference> {
    let mut refs = BTreeSet::new();
    for token in title
        .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | '#')))
    {
        let token = token.trim_matches('.');
        if let Some((prefix, number)) = token.split_once('-') {
            if prefix.len() >= 2
                && prefix.starts_with(|c: char| c.is_ascii_uppercase())
                && prefix
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
                && !number.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit())
            {
                refs.insert(HistoryReference::TitleIdentifier {
                    identifier: token.to_owned(),
                });
            }
        }
        if let Some((name, number)) = token.rsplit_once('#') {
            let Ok(number) = number.parse::<u64>() else {
                continue;
            };
            let qualified = if name.contains('/') {
                name.to_owned()
            } else {
                format!("{}/{}", repository.split('/').next().unwrap_or(""), name)
            };
            if let Some(repository) = repo_slug(&qualified) {
                refs.insert(HistoryReference::TitlePullRequest { repository, number });
            }
        }
    }
    refs
}

fn issue_identifier(s: &str) -> bool {
    s.split_once('-').is_some_and(|(prefix, digits)| {
        prefix.len() >= 2
            && prefix.starts_with(|c: char| c.is_ascii_uppercase())
            && prefix
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            && !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
    })
}

fn linear_links(body: &str) -> BTreeSet<HistoryReference> {
    let mut refs = BTreeSet::new();
    for (start, _) in body.match_indices("https://linear.app/") {
        if body[..start].chars().next_back().is_some_and(|c| {
            !c.is_whitespace() && !matches!(c, '(' | '[' | '<' | '"' | '\'' | '`' | ':')
        }) {
            continue;
        }
        let end = body[start..]
            .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | ')' | ']' | '"' | '\''))
            .unwrap_or(body.len() - start);
        let candidate = body[start..start + end].trim_end_matches(['.', ',', ';']);
        let Ok(mut url) = reqwest::Url::parse(candidate) else {
            continue;
        };
        if url.host_str() != Some("linear.app")
            || url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
        {
            continue;
        }
        let parts = url
            .path_segments()
            .map(|s| s.collect::<Vec<_>>())
            .unwrap_or_default();
        if parts.len() < 3 || parts[1] != "issue" || !issue_identifier(parts[2]) {
            continue;
        }
        let workspace = parts[0].to_owned();
        let identifier = parts[2].to_owned();
        if workspace.is_empty()
            || !workspace
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            continue;
        }
        url.set_query(None);
        url.set_fragment(None);
        refs.insert(HistoryReference::LinearLink {
            workspace,
            identifier,
            url: url.into(),
        });
    }
    refs
}

fn closing_issue(url: &str) -> Result<HistoryReference> {
    let parsed = reqwest::Url::parse(url).context("invalid GitHub issue reference URL")?;
    ensure!(
        parsed.host_str() == Some("github.com")
            && parsed.scheme() == "https"
            && parsed.username().is_empty()
            && parsed.password().is_none(),
        "invalid GitHub closing issue origin"
    );
    let parts = parsed
        .path_segments()
        .context("missing GitHub issue path")?
        .collect::<Vec<_>>();
    ensure!(
        parts.len() == 4 && parts[2] == "issues",
        "invalid GitHub issue path"
    );
    let repository = repo_slug(&format!("{}/{}", parts[0], parts[1]))
        .context("invalid GitHub issue repository")?;
    let number = parts[3].parse()?;
    Ok(HistoryReference::ClosingIssue {
        repository,
        number,
        url: format!(
            "https://github.com/{}/{}/issues/{number}",
            parts[0], parts[1]
        ),
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Actor {
    login: String,
}
#[derive(Deserialize)]
struct MergeCommit {
    oid: String,
}
#[derive(Deserialize)]
struct UrlNode {
    url: String,
}
#[derive(Deserialize)]
struct Label {
    name: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Connection<T> {
    nodes: Vec<T>,
    page_info: PageInfo,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawPull {
    number: u64,
    title: String,
    state: String,
    is_draft: bool,
    author: Option<Actor>,
    merged_by: Option<Actor>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    closed_at: Option<DateTime<Utc>>,
    merged_at: Option<DateTime<Utc>>,
    base_ref_name: String,
    head_ref_name: String,
    merge_commit: Option<MergeCommit>,
    url: String,
    body: String,
    closing_issues_references: Connection<UrlNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawIssue {
    number: u64,
    title: String,
    state: String,
    author: Option<Actor>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
    closed_at: Option<DateTime<Utc>>,
    url: String,
    labels: Connection<Label>,
}

fn actor(value: Option<Actor>) -> Option<String> {
    value
        .map(|a| a.login.to_ascii_lowercase())
        .filter(|s| !s.is_empty())
}

fn pull(raw: RawPull, repository: &str) -> Result<HistoryPullRequest> {
    let state = match raw.state.as_str() {
        "OPEN" => PullState::Open,
        "CLOSED" => PullState::Closed,
        "MERGED" => PullState::Merged,
        _ => bail!("unknown PR state"),
    };
    let closing = connection_pages(raw.closing_issues_references, |cursor| {
        let page = github_page(repository, CLOSING_QUERY, Some(cursor), Some(raw.number))?;
        serde_json::from_value(page["pullRequest"]["closingIssuesReferences"].clone())
            .map_err(Into::into)
    })?;
    let mut references = title_references(&raw.title, repository);
    references.extend(linear_links(&raw.body));
    for node in closing {
        references.insert(closing_issue(&node.url)?);
    }
    let merge_sha = raw
        .merge_commit
        .map(|m| m.oid)
        .filter(|_| state == PullState::Merged);
    Ok(HistoryPullRequest {
        number: raw.number,
        declared_kind: declared_kind(&raw.title),
        title: raw.title,
        state,
        is_draft: raw.is_draft,
        opener: actor(raw.author),
        merger: actor(raw.merged_by),
        created_at: raw.created_at,
        updated_at: raw.updated_at,
        closed_at: raw.closed_at,
        merged_at: raw.merged_at,
        base: raw.base_ref_name,
        head: raw.head_ref_name,
        merge_sha,
        url: raw.url,
        references: references.into_iter().collect(),
    })
}

fn issue(raw: RawIssue, repository: &str) -> Result<HistoryIssue> {
    let state = match raw.state.as_str() {
        "OPEN" => IssueState::Open,
        "CLOSED" => IssueState::Closed,
        _ => bail!("unknown issue state"),
    };
    let mut labels = connection_pages(raw.labels, |cursor| {
        let page = github_page(repository, LABEL_QUERY, Some(cursor), Some(raw.number))?;
        serde_json::from_value(page["issue"]["labels"].clone()).map_err(Into::into)
    })?
    .into_iter()
    .map(|l| l.name)
    .collect::<Vec<_>>();
    labels.sort();
    labels.dedup();
    let references = title_references(&raw.title, repository)
        .into_iter()
        .collect();
    Ok(HistoryIssue {
        number: raw.number,
        declared_kind: declared_kind(&raw.title),
        title: raw.title,
        state,
        opener: actor(raw.author),
        created_at: raw.created_at,
        updated_at: raw.updated_at,
        closed_at: raw.closed_at,
        url: raw.url,
        labels,
        references,
    })
}

const PULL_QUERY:&str = "query($owner:String!, $name:String!, $cursor:String) {
 repository(owner:$owner,name:$name) { hasIssuesEnabled pullRequests(first:50,after:$cursor,orderBy:{field:UPDATED_AT,direction:DESC}) {
 totalCount pageInfo {hasNextPage endCursor} nodes {number title state isDraft author{login} mergedBy{login}
 createdAt updatedAt closedAt mergedAt baseRefName headRefName mergeCommit{oid} url body
 closingIssuesReferences(first:100){nodes{url} pageInfo{hasNextPage endCursor}}}}}}";
const ISSUE_QUERY:&str = "query($owner:String!, $name:String!, $cursor:String) {
 repository(owner:$owner,name:$name) { hasIssuesEnabled issues(first:50,after:$cursor,orderBy:{field:UPDATED_AT,direction:DESC}) {
 totalCount pageInfo {hasNextPage endCursor} nodes {number title state author{login} createdAt updatedAt closedAt url
 labels(first:100){nodes{name} pageInfo{hasNextPage endCursor}}}}}}";

const CLOSING_QUERY: &str = "query($owner:String!, $name:String!, $number:Int!, $cursor:String){
 repository(owner:$owner,name:$name){pullRequest(number:$number){closingIssuesReferences(first:100,after:$cursor){nodes{url} pageInfo{hasNextPage endCursor}}}}}";
const LABEL_QUERY: &str = "query($owner:String!, $name:String!, $number:Int!, $cursor:String){
 repository(owner:$owner,name:$name){issue(number:$number){labels(first:100,after:$cursor){nodes{name} pageInfo{hasNextPage endCursor}}}}}";

fn connection_pages<T>(
    mut page: Connection<T>,
    mut fetch: impl FnMut(&str) -> Result<Connection<T>>,
) -> Result<Vec<T>> {
    let mut result = Vec::new();
    let mut cursors = BTreeSet::new();
    loop {
        result.append(&mut page.nodes);
        if !page.page_info.has_next_page {
            return Ok(result);
        }
        let cursor = page
            .page_info
            .end_cursor
            .context("missing nested GitHub cursor")?;
        ensure!(
            cursors.insert(cursor.clone()),
            "nested GitHub cursor repeated"
        );
        page = fetch(&cursor)?;
    }
}

fn github_page(
    repository: &str,
    query: &str,
    cursor: Option<&str>,
    number: Option<u64>,
) -> Result<Value> {
    let (owner, name) = repository
        .split_once('/')
        .context("invalid GitHub repository key")?;
    let mut command = Command::new("gh");
    command
        .args([
            "api",
            "graphql",
            "-f",
            &format!("query={query}"),
            "-f",
            &format!("owner={owner}"),
            "-f",
            &format!("name={name}"),
        ])
        .env("GH_PROMPT_DISABLED", "1");
    if let Some(cursor) = cursor {
        command.args(["-f", &format!("cursor={cursor}")]);
    }
    if let Some(number) = number {
        command.args(["-F", &format!("number={number}")]);
    }
    let output = command
        .output()
        .context("starting GitHub history request")?;
    ensure!(
        output.status.success(),
        "GitHub history request failed for {repository}"
    );
    let value: Value =
        serde_json::from_slice(&output.stdout).context("invalid GitHub history response")?;
    ensure!(
        value.get("errors").is_none(),
        "GitHub returned history errors for {repository}"
    );
    let repo = value
        .get("data")
        .and_then(|v| v.get("repository"))
        .filter(|v| v.is_object())
        .context("GitHub repository unavailable")?;
    Ok(repo.clone())
}

/// Process descending pages and immediately map to compact records. Keeping
/// the full page's body JSON in memory is temporary; it never reaches storage.
fn provider_pages<T>(
    resource: &str,
    cutoff: Option<DateTime<Utc>>,
    mut fetch: impl FnMut(Option<&str>) -> Result<Value>,
    mut convert: impl FnMut(Value) -> Result<T>,
) -> Result<(bool, Vec<T>)> {
    // A small overlapping window accommodates same-second updates and movement
    // between sorted pages. Watermarks are never the local wall-clock time.
    let cutoff = cutoff.and_then(|value| value.checked_sub_signed(chrono::Duration::minutes(1)));
    let mut cursor = None;
    let mut cursors = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut rows = Vec::new();
    let mut total = None;
    loop {
        let page = fetch(cursor.as_deref())?;
        let enabled = page["hasIssuesEnabled"]
            .as_bool()
            .context("missing issue-enabled state")?;
        if resource == "issues" && !enabled {
            return Ok((false, Vec::new()));
        }
        let connection = &page[resource];
        let count = connection["totalCount"]
            .as_u64()
            .context("missing provider total")?;
        if cutoff.is_none() {
            ensure!(
                total.get_or_insert(count) == &count,
                "GitHub history changed during full collection; retry"
            );
        }
        let info: PageInfo = serde_json::from_value(connection["pageInfo"].clone())?;
        let mut older = false;
        for raw in connection["nodes"]
            .as_array()
            .context("missing provider records")?
        {
            let date: DateTime<Utc> = serde_json::from_value(raw["updatedAt"].clone())?;
            let number = raw["number"].as_u64().context("missing provider number")?;
            if cutoff.is_some_and(|since| date < since) {
                older = true;
                continue;
            }
            if !seen.insert(number) {
                ensure!(
                    cutoff.is_some(),
                    "duplicate record in full GitHub history scan; retry"
                );
                continue;
            }
            rows.push(convert(raw.clone())?);
        }
        if older || !info.has_next_page {
            if cutoff.is_none() {
                ensure!(
                    seen.len() as u64 == count,
                    "incomplete full GitHub history scan"
                )
            }
            return Ok((enabled, rows));
        }
        let next = info.end_cursor.context("missing GitHub page cursor")?;
        ensure!(
            cursors.insert(next.clone()),
            "GitHub history cursor repeated"
        );
        cursor = Some(next);
    }
}

impl HistorySource for GitHubHistorySource {
    fn identify(&self, root: &Path, alias: &str) -> Result<HistoryRepository> {
        let top = git_text(root, &["rev-parse", "--show-toplevel"])?;
        ensure!(
            Path::new(&top).canonicalize()? == root.canonicalize()?,
            "history requires a Git repository root"
        );
        let key = remote_slug(&git_text(root, &["remote", "get-url", "origin"])?)?;
        let head = git_text(root, &["rev-parse", "--verify", "HEAD"])?;
        ensure!(sha_valid(&head), "invalid repository HEAD");
        let branch = git_text(root, &["branch", "--show-current"])?;
        let shallow = git_text(root, &["rev-parse", "--is-shallow-repository"])? == "true";
        Ok(HistoryRepository {
            key,
            alias: alias.to_owned(),
            head,
            branch,
            shallow,
        })
    }

    fn collect(
        &self,
        root: &Path,
        repository: HistoryRepository,
        checkpoint: Option<&HistoryCheckpoint>,
        full: bool,
    ) -> Result<HistoryBatch> {
        ensure!(
            checkpoint.is_none_or(|c| c.repository.key == repository.key),
            "history checkpoint belongs to another repository"
        );
        let ancestry = git_text(root, &["rev-list", "--parents", &repository.head])?;
        let parents: BTreeMap<_, _> = ancestry
            .lines()
            .map(|line| {
                let mut fields = line.split_whitespace();
                let sha = fields.next().context("empty Git ancestry record")?;
                ensure!(sha_valid(sha), "invalid Git ancestry SHA");
                let parents = fields.map(str::to_owned).collect::<Vec<_>>();
                ensure!(
                    parents.iter().all(|p| sha_valid(p)),
                    "invalid Git ancestry parent"
                );
                Ok((sha.to_owned(), parents))
            })
            .collect::<Result<_>>()?;
        let reachable = parents.keys().cloned().collect::<BTreeSet<_>>();
        ensure!(
            reachable.contains(&repository.head),
            "Git ancestry missed HEAD"
        );
        let mut log_args = vec![
            "log",
            "--format=%H%x00%P%x00%aI%x00%cI%x00%an%x00%cn%x00%s",
            "-z",
            &repository.head,
        ];
        let excluded = checkpoint
            .filter(|c| {
                !full
                    && !repository.shallow
                    && !c.repository.shallow
                    && reachable.contains(&c.repository.head)
            })
            .map(|c| format!("^{}", c.repository.head));
        if let Some(old) = &excluded {
            log_args.push(old)
        }
        let mut commits = parse_git_log(&git(root, &log_args, None)?)?;
        commits.sort_by(|a, b| a.sha.cmp(&b.sha));

        let full = full || checkpoint.is_none();
        let pull_cutoff = checkpoint.filter(|_| !full).and_then(|c| c.pull_updated_at);
        let issue_cutoff = checkpoint
            .filter(|_| !full)
            .and_then(|c| c.issue_updated_at);
        let (has_issues, mut pull_requests) = provider_pages(
            "pullRequests",
            pull_cutoff,
            |cursor| github_page(&repository.key, PULL_QUERY, cursor, None),
            |raw| pull(serde_json::from_value(raw)?, &repository.key),
        )?;
        let (github_issues_enabled, mut issues) = if has_issues {
            provider_pages(
                "issues",
                issue_cutoff,
                |cursor| github_page(&repository.key, ISSUE_QUERY, cursor, None),
                |raw| issue(serde_json::from_value(raw)?, &repository.key),
            )?
        } else {
            (false, Vec::new())
        };
        pull_requests.sort_by_key(|p| p.number);
        issues.sort_by_key(|i| i.number);

        let mut merges: BTreeSet<String> = pull_requests
            .iter()
            .filter_map(|p| p.merge_sha.clone())
            .collect();
        if let Some(checkpoint) = checkpoint {
            merges.extend(checkpoint.merge_shas.iter().cloned());
            for sha in &checkpoint.observed_merges {
                merges.remove(sha);
            }
        }
        merges.retain(|sha| reachable.contains(sha));
        if repository.shallow {
            let shallow = git_text(root, &["rev-parse", "--git-path", "shallow"])?;
            let path = Path::new(&shallow);
            let path = if path.is_absolute() {
                path.to_owned()
            } else {
                root.join(path)
            };
            for sha in std::fs::read_to_string(path)?.lines() {
                merges.remove(sha);
            }
        }
        let merge_changes = first_parent_changes(root, &merges, &parents)?;
        ensure!(
            self.identify(root, &repository.alias)? == repository,
            "repository changed during collection; retry"
        );
        Ok(HistoryBatch {
            repository,
            base_generation: checkpoint.map(|c| c.generation),
            collected_at: Utc::now(),
            full_pulls: pull_cutoff.is_none(),
            full_issues: github_issues_enabled && issue_cutoff.is_none(),
            github_issues_enabled,
            reachable_commits: reachable.into_iter().collect(),
            commits,
            pull_requests,
            issues,
            merge_changes,
            external_issues: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_records_keep_parents_titles_and_distinct_roles() -> Result<()> {
        let bytes = b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\0bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb cccccccccccccccccccccccccccccccccccccccc\x002026-01-02T08:24:00+07:00\x002026-01-02T03:12:00Z\0Alice\0Maintainer\0feat: add a route\0";
        let rows = parse_git_log(bytes)?;
        assert_eq!(rows.len(), 1, "the compact Git record must be imported");
        let row = &rows[0];
        assert_eq!(row.parents.len(), 2);
        assert_eq!(row.author_name, "Alice");
        assert_eq!(row.committer_name, "Maintainer");
        assert_eq!(row.title, "feat: add a route");
        assert_eq!(row.authored_at.to_rfc3339(), "2026-01-02T01:24:00+00:00");
        Ok(())
    }

    #[test]
    fn links_keep_title_inferences_and_explicit_urls_distinct() {
        let refs = title_references("feat: IP-42 use infra#9 and a/b#8", "team/source");
        assert!(refs.contains(&HistoryReference::TitleIdentifier {
            identifier: "IP-42".into()
        }));
        assert!(refs.contains(&HistoryReference::TitlePullRequest {
            repository: "team/infra".into(),
            number: 9
        }));
        assert!(refs.contains(&HistoryReference::TitlePullRequest {
            repository: "a/b".into(),
            number: 8
        }));
        let links=linear_links("Private prose [issue](https://linear.app/team/issue/IP-42/title?token=secret) https://evil.test/x");
        assert_eq!(
            links,
            BTreeSet::from([HistoryReference::LinearLink {
                workspace: "team".into(),
                identifier: "IP-42".into(),
                url: "https://linear.app/team/issue/IP-42/title".into()
            }])
        );
    }

    #[test]
    fn incremental_provider_scan_stops_below_overlapping_watermark() -> Result<()> {
        let cutoff: DateTime<Utc> = "2026-01-02T00:01:00Z".parse()?;
        let mut requests = 0;
        let (_, rows) = provider_pages(
            "pullRequests",
            Some(cutoff),
            |cursor| {
                requests += 1;
                Ok(if cursor.is_none() {
                    serde_json::json!({"hasIssuesEnabled":true,"pullRequests":{"totalCount":500,"pageInfo":{"hasNextPage":true,"endCursor":"next"},"nodes":[{"number":4,"updatedAt":"2026-01-02T00:02:00Z"},{"number":3,"updatedAt":"2026-01-02T00:01:00Z"}]}})
                } else {
                    serde_json::json!({"hasIssuesEnabled":true,"pullRequests":{"totalCount":500,"pageInfo":{"hasNextPage":true,"endCursor":"unused"},"nodes":[{"number":2,"updatedAt":"2026-01-02T00:00:00Z"},{"number":1,"updatedAt":"2026-01-01T23:59:59Z"}]}})
                })
            },
            |row| Ok(row["number"].as_u64().unwrap()),
        )?;
        assert_eq!(rows, [4, 3, 2]);
        assert_eq!(requests, 2);
        Ok(())
    }

    #[test]
    fn empty_merge_and_non_ascii_paths_are_preserved() -> Result<()> {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let raw = format!("{a}\0A\0src/a b é.rs\0D\0src/deleted.rs\0");
        let rows = parse_merge_changes(raw.as_bytes(), &BTreeSet::from([a, b]))?;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].changes[0].path, "src/a b é.rs");
        assert!(rows[1].changes.is_empty());
        Ok(())
    }
    #[test]
    fn actual_two_parent_merge_uses_first_parent_only() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        let run = |args: &[&str]| git(root, args, None).map(|_| ());
        run(&["init", "-q", "-b", "main"])?;
        run(&["config", "user.name", "Synthetic"])?;
        run(&["config", "user.email", "synthetic@example.invalid"])?;
        std::fs::write(root.join("base"), "base")?;
        run(&["add", "."])?;
        run(&["commit", "-qm", "base"])?;
        run(&["checkout", "-qb", "feature"])?;
        std::fs::write(root.join("feature"), "feature")?;
        run(&["add", "."])?;
        run(&["commit", "-qm", "feature"])?;
        run(&["checkout", "-q", "main"])?;
        std::fs::write(root.join("main"), "main")?;
        run(&["add", "."])?;
        run(&["commit", "-qm", "main"])?;
        run(&["merge", "--no-ff", "-qm", "merge", "feature"])?;
        let head = git_text(root, &["rev-parse", "HEAD"])?;
        let parent_fields = git_text(root, &["rev-list", "--parents", "-n", "1", &head])?;
        let parents = parent_fields
            .split_whitespace()
            .skip(1)
            .map(str::to_owned)
            .collect::<Vec<_>>();
        assert_eq!(parents.len(), 2);
        // The prior pilot command actually produced both parent diffs.
        let rows = first_parent_changes(
            root,
            &BTreeSet::from([head.clone()]),
            &BTreeMap::from([(head, parents)]),
        )?;
        assert_eq!(
            rows[0].changes,
            [HistoricalFileChange {
                path: "feature".into(),
                status: FileChangeStatus::Added
            }]
        );
        Ok(())
    }

    #[test]
    fn provider_body_is_transient_and_closing_reference_is_distinct() -> Result<()> {
        let raw: RawPull = serde_json::from_value(serde_json::json!({
            "number":7,"title":"feat(scope)!: IP-42.","state":"MERGED","isDraft":false,
            "author":{"login":"Opener"},"mergedBy":{"login":"Merger"},
            "createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-02T00:00:00Z","closedAt":"2026-01-02T00:00:00Z","mergedAt":"2026-01-02T00:00:00Z",
            "baseRefName":"main","headRefName":"feature","mergeCommit":{"oid":"a".repeat(40)},
            "url":"https://github.com/team/repo/pull/7",
            "body":"BODY-ONLY-SECRET https://linear.app/team/issue/IP-42/access?token=never-store",
            "closingIssuesReferences":{"nodes":[{"url":"https://github.com/team/repo/issues/42"}],"pageInfo":{"hasNextPage":false,"endCursor":null}}
        }))?;
        let result = pull(raw, "team/repo")?;
        assert_eq!(result.declared_kind, Some(DeclaredKind::Feat));
        assert_eq!(result.opener.as_deref(), Some("opener"));
        assert_eq!(result.merger.as_deref(), Some("merger"));
        assert!(result.references.iter().any(
            |r| matches!(r,HistoryReference::TitleIdentifier{identifier} if identifier=="IP-42")
        ));
        assert!(result
            .references
            .iter()
            .any(|r| matches!(r, HistoryReference::ClosingIssue { number: 42, .. })));
        let serialized = serde_json::to_string(&result)?;
        assert!(!serialized.contains("BODY-ONLY-SECRET"));
        assert!(!serialized.contains("never-store"));
        Ok(())
    }

    #[test]
    fn nested_provider_pages_are_complete_and_bounded_by_cursor() -> Result<()> {
        let p = Connection {
            nodes: vec![1],
            page_info: PageInfo {
                has_next_page: true,
                end_cursor: Some("next".into()),
            },
        };
        let rows = connection_pages(p, |cursor| {
            assert_eq!(cursor, "next");
            Ok(Connection {
                nodes: vec![2],
                page_info: PageInfo {
                    has_next_page: false,
                    end_cursor: None,
                },
            })
        })?;
        assert_eq!(rows, [1, 2]);
        Ok(())
    }
}
