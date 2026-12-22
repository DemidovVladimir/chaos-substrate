//! Bounded declaration leads from documentation-led feature evidence.
//!
//! Only indexed declarations qualify. Names from comments and docs are clues;
//! this use case never treats them as proof of an executable condition.
use super::entry_points::is_test_path;
use super::feature::{node_path, node_symbol, Excerpt, GraphEdge};
use crate::domain::model::{ChunkKind, Language, Node, NodeKind, Repo};
use crate::domain::summary::split_identifier;
use crate::ports::search_store::SearchStore;
use anyhow::Result;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use uuid::Uuid;

const MAX_FILES: usize = 6;
const MAX_TERMS: usize = 64;
const MAX_LEADS: usize = 3;
const MAX_FALLBACK_TERMS: usize = 3;
const MAX_WARNING_CHARS: usize = 640;

fn documentation(path: &str) -> bool {
    matches!(
        Language::from_path(path),
        Some(Language::Markdown | Language::GraphQL | Language::Transcript | Language::Abi)
    )
}

fn source(path: &str) -> bool {
    Language::from_path(path).is_some() && !documentation(path) && !is_test_path(path)
}

fn document_led(excerpts: &[Excerpt]) -> bool {
    excerpts.first().is_some_and(|e| documentation(&e.path))
        && excerpts
            .iter()
            .take(3)
            .filter(|e| documentation(&e.path))
            .count()
            >= 2.min(excerpts.len())
}

/// Extract source-shaped identifiers from returned documentation and file heads.
fn terms(excerpts: &[Excerpt]) -> Vec<(&str, Vec<String>)> {
    let mut seen = HashSet::new();
    excerpts
        .iter()
        .take(12)
        .filter(|e| documentation(&e.path) || e.kind == "file")
        .flat_map(|e| {
            e.code.lines().filter(|line| {
                ![
                    "// file:",
                    "// module:",
                    "// in:",
                    "// kind:",
                    "// uses:",
                    "// calls:",
                    "// doc:",
                    "// abi:",
                    "// part ",
                ]
                .iter()
                .any(|prefix| line.starts_with(prefix))
            })
        })
        .flat_map(|line| line.split(|c: char| !c.is_ascii_alphanumeric() && c != '_'))
        .filter(|name| {
            (4..=128).contains(&name.len())
                && name.bytes().any(|c| c.is_ascii_lowercase())
                && (name.contains('_')
                    || name
                        .as_bytes()
                        .windows(2)
                        .any(|w| w[0].is_ascii_lowercase() && w[1].is_ascii_uppercase()))
        })
        .filter(|name| seen.insert(*name))
        .map(|name| (name, split_identifier(name)))
        .filter(|(_, words)| words.len() >= 2)
        .take(MAX_TERMS)
        .collect()
}

/// The matching suffix permits a wrapper or verb prefix, e.g. a named public
/// operation and its handler, while requiring at least two whole name words.
fn name_match(words: &[String], term: &[String]) -> usize {
    words
        .iter()
        .rev()
        .zip(term.iter().rev())
        .take_while(|(a, b)| a == b)
        .count()
}

/// Only already-returned source files and their returned import neighbours are
/// eligible for the one scoped declaration query. Generic imports without
/// two filename words in a documentation identifier are ignored.
fn candidate_files(
    excerpts: &[Excerpt],
    graph: &[GraphEdge],
    nodes: &HashMap<Uuid, Node>,
    path_by_file: &HashMap<Uuid, String>,
    repo_id: Uuid,
    terms: &[(&str, Vec<String>)],
) -> Vec<(Uuid, String)> {
    let mut files: BTreeMap<String, Uuid> = path_by_file
        .iter()
        .filter(|(_, path)| source(path))
        .map(|(id, path)| (path.clone(), *id))
        .collect();
    for n in nodes.values().filter(|n| n.repo_id == repo_id) {
        if let Some(id) = n.file_id {
            let path = node_path(n);
            if source(&path) {
                files.insert(path, id);
            }
        }
    }
    let imports: HashSet<&str> = graph
        .iter()
        .filter(|edge| edge.kind == "imports")
        .flat_map(|edge| [edge.from_path.as_str(), edge.to_path.as_str()])
        .collect();
    let mut selected: Vec<_> = files
        .into_iter()
        .filter_map(|(path, id)| {
            let direct = excerpts.iter().position(|e| e.path == path);
            let stem = Path::new(&path).file_stem()?.to_str()?;
            let words = split_identifier(stem);
            let overlap = terms
                .iter()
                .map(|(_, term)| words.iter().filter(|word| term.contains(word)).count())
                .max()
                .unwrap_or(0);
            if direct.is_some() || (imports.contains(path.as_str()) && overlap >= 2) {
                Some((direct.unwrap_or(usize::MAX), Reverse(overlap), path, id))
            } else {
                None
            }
        })
        .collect();
    selected.sort();
    selected.truncate(MAX_FILES);
    selected
        .into_iter()
        .map(|(_, _, path, id)| (id, path))
        .collect()
}

fn already_visible(excerpts: &[Excerpt], path: &str, symbol: &str) -> bool {
    excerpts
        .iter()
        .any(|e| e.path == path && e.symbol == symbol && !e.code_truncated)
}

pub(crate) async fn discover(
    search: &dyn SearchStore,
    repo: &Repo,
    excerpts: &[Excerpt],
    graph: &[GraphEdge],
    nodes: &HashMap<Uuid, Node>,
    path_by_file: &HashMap<Uuid, String>,
) -> Result<Option<String>> {
    if !document_led(excerpts) {
        return Ok(None);
    }
    let terms = terms(excerpts);
    if terms.is_empty() {
        return Ok(None);
    }
    let files = candidate_files(excerpts, graph, nodes, path_by_file, repo.id, &terms);
    let mut leads = Vec::new();
    if !files.is_empty() {
        let ids: Vec<Uuid> = files.iter().map(|(id, _)| *id).collect();
        let declarations = search
            .surfaces(repo.id, &[NodeKind::Function, NodeKind::Method], Some(&ids))
            .await?;
        for (id, path) in &files {
            // Prefer exact/suffix matches with the most whole words. Earlier
            // returned documentation mentions break ties, then stable names.
            let best = declarations
                .iter()
                .filter(|n| {
                    n.repo_id == repo.id
                        && n.file_id == Some(*id)
                        && node_path(n) == *path
                        && matches!(n.kind, NodeKind::Function | NodeKind::Method)
                        && !already_visible(excerpts, path, &node_symbol(n))
                })
                .filter_map(|node| {
                    let words = split_identifier(&node.name);
                    let (score, index) = terms
                        .iter()
                        .enumerate()
                        .map(|(i, (_, term))| (name_match(&words, term), Reverse(i)))
                        .max()?;
                    (score >= 2).then_some((Reverse(score), index.0, node.name.as_str(), node))
                })
                .min_by(|a, b| {
                    (a.0, a.1, a.2, &a.3.stable_id).cmp(&(b.0, b.1, b.2, &b.3.stable_id))
                });
            if let Some((score, term_order, _, n)) = best {
                let neighbour = !excerpts.iter().any(|e| e.path == *path);
                leads.push((neighbour, score, term_order, n.name.clone(), path.clone()));
            }
        }
    }
    // With no relevant neighbourhood, seek at most three literal declarations
    // mentioned by the docs. A missing or non-executable name adds no lead.
    if leads.is_empty() {
        for (term_order, (name, words)) in terms.iter().take(MAX_FALLBACK_TERMS).enumerate() {
            let found = search.declarations(repo.id, name, None, 3).await?;
            if let Some(hit) = found.iter().find(|h| {
                h.chunk.repo_id == repo.id
                    && source(&h.path)
                    && h.chunk.kind != ChunkKind::FileHead
                    && h.chunk.node_id.is_some()
                    && h.chunk.header.lines().any(|line| {
                        line.starts_with("// kind: function ")
                            || line.starts_with("// kind: method ")
                    })
                    && !already_visible(excerpts, &h.path, name)
            }) {
                leads.push((
                    false,
                    Reverse(words.len()),
                    term_order,
                    name.to_string(),
                    hit.path.clone(),
                ));
            }
        }
    }
    leads.sort();
    let mut warning = String::from("Implementation leads: ");
    let suffix = ". Use these indexed declaration names together in one focused follow-up if executable behavior is still missing.";
    for (_, _, _, name, path) in leads.iter().take(MAX_LEADS) {
        let item = format!("`{name}` in `{path}`");
        if warning.len() + item.len() + suffix.len() + 2 > MAX_WARNING_CHARS {
            break;
        }
        if warning != "Implementation leads: " {
            warning.push_str(", ");
        }
        warning.push_str(&item);
    }
    if warning == "Implementation leads: " {
        return Ok(None);
    }
    warning.push_str(suffix);
    Ok(Some(warning))
}
