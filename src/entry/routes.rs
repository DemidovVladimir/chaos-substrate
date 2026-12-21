//! Local project registry. Resolve requests before opening any graph so a
//! global client uses the same physical database as that project's CLI.
use super::cli::{Cli, Command, Services};
use crate::adapters::config::{Config, Project, StorageBackend, PROJECT_FILE};
use crate::{adapters::history::GitHubHistorySource, ports::history::HistorySource};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
struct Manifest {
    scopes: Vec<ScopePaths>,
}

#[derive(Deserialize)]
struct ScopePaths {
    config: PathBuf,
    project: PathBuf,
}

struct Scope {
    config: PathBuf,
    project_file: PathBuf,
    project: Project,
}

pub(super) struct Routes {
    scopes: Vec<Scope>,
}

struct Selection {
    scope: usize,
    args: Value,
}

fn project_file(path: PathBuf) -> Result<PathBuf> {
    let path = if path.is_dir() {
        path.join(PROJECT_FILE)
    } else {
        path
    };
    path.canonicalize()
        .with_context(|| format!("project file {}", path.display()))
}

impl Routes {
    pub(super) fn load(path: &Path) -> Result<Self> {
        let path = path.canonicalize()?;
        let base = path.parent().context("routes directory")?;
        let manifest: Manifest = toml::from_str(&fs::read_to_string(&path)?)?;
        ensure!(
            !manifest.scopes.is_empty(),
            "routes requires at least one scope"
        );
        let mut roots = BTreeSet::new();
        let mut graphs = BTreeSet::new();
        let mut scopes = Vec::new();
        for entry in manifest.scopes {
            let config = base.join(entry.config).canonicalize()?;
            let settings = Config::load(Some(&config))?;
            ensure!(
                settings.storage.backend == StorageBackend::Relate,
                "routed scopes require Relate"
            );
            let graph = settings.storage.relate_path()?;
            let identity = graph.canonicalize().unwrap_or_else(|_| graph.to_owned());
            ensure!(
                graphs.insert(identity),
                "scope code graph is already registered"
            );
            let project_file = project_file(base.join(entry.project))?;
            let project = Project::load(&project_file)?;
            ensure!(
                !project.repos.is_empty(),
                "route project {} has no repositories",
                project.name
            );
            let mut aliases = BTreeSet::new();
            for repo in &project.repos {
                ensure!(
                    Path::new(&repo.path).is_dir(),
                    "registered repository {} is missing",
                    repo.path
                );
                ensure!(
                    roots.insert(repo.path.clone()),
                    "repository {} belongs to multiple scopes",
                    repo.path
                );
                ensure!(
                    aliases.insert(repo.alias.clone()),
                    "duplicate project alias {}",
                    repo.alias
                );
            }
            scopes.push(Scope {
                config,
                project_file,
                project,
            });
        }
        Ok(Self { scopes })
    }

    fn root_scope(&self, path: &Path) -> Option<(usize, PathBuf)> {
        self.scopes
            .iter()
            .enumerate()
            .flat_map(|(i, s)| {
                s.project
                    .repos
                    .iter()
                    .map(move |r| (i, PathBuf::from(&r.path)))
            })
            .filter(|(_, root)| path.starts_with(root))
            .max_by_key(|(_, root)| root.components().count())
    }

    fn cwd_scope(&self, cwd: &Path) -> Option<usize> {
        self.root_scope(cwd).map(|(i, _)| i).or_else(|| {
            self.scopes
                .iter()
                .enumerate()
                .filter(|(_, s)| s.project_file.parent().is_some_and(|p| cwd.starts_with(p)))
                .max_by_key(|(_, s)| s.project_file.components().count())
                .map(|(i, _)| i)
        })
    }

    fn resolve(
        &self,
        value: &str,
        cwd: &Path,
        local: Option<&Project>,
    ) -> Result<(usize, PathBuf)> {
        if let Some(repo) = local.and_then(|p| p.repos.iter().find(|r| r.alias == value)) {
            return self
                .root_scope(Path::new(&repo.path))
                .context("project repository is not registered");
        }
        if let Ok(path) = cwd.join(value).canonicalize() {
            return self.root_scope(&path).with_context(|| {
                format!("repository {} is not registered in routes", path.display())
            });
        }
        let mut matches = self.scopes.iter().enumerate().flat_map(|(i, s)| {
            s.project
                .repos
                .iter()
                .filter(move |r| r.alias == value)
                .map(move |r| (i, PathBuf::from(&r.path)))
        });
        let found = matches
            .next()
            .with_context(|| format!("repository or alias {value} is not registered in routes"))?;
        ensure!(
            matches.next().is_none(),
            "ambiguous repository alias {value}; use an absolute repository path"
        );
        Ok(found)
    }

    fn select(&self, name: &str, args: &Value, cwd: &Path) -> Result<Selection> {
        ensure!(args.is_object(), "tool arguments must be an object");
        let mut args = args.clone();
        let explicit_project = args
            .get("project")
            .and_then(Value::as_str)
            .map(|p| project_file(cwd.join(p)))
            .transpose()?;
        let project = explicit_project.as_deref().map(Project::load).transpose()?;
        let project_scope = project
            .as_ref()
            .map(|p| {
                let scopes = p
                    .repos
                    .iter()
                    .map(|r| {
                        self.root_scope(Path::new(&r.path))
                            .map(|(i, _)| i)
                            .context("project repository is not registered")
                    })
                    .collect::<Result<BTreeSet<_>>>()?;
                ensure!(scopes.len() == 1, "project must belong to one routed scope");
                Ok::<_, anyhow::Error>(*scopes.iter().next().unwrap())
            })
            .transpose()?;
        let context_scope = project_scope.or_else(|| self.cwd_scope(cwd));
        let local = project
            .as_ref()
            .or_else(|| context_scope.map(|i| &self.scopes[i].project));
        let repos = args
            .get("repos")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let all = args.get("all_repos").and_then(Value::as_bool) == Some(true);
        let scope = if !repos.is_empty() {
            let selected = repos
                .iter()
                .map(|r| {
                    self.resolve(
                        r.as_str().context("repository must be a string")?,
                        cwd,
                        local,
                    )
                })
                .collect::<Result<Vec<_>>>()?;
            let scope = selected[0].0;
            ensure!(
                selected.iter().all(|(i, _)| *i == scope),
                "selected repositories span routed scopes; query each project separately"
            );
            args["repos"] = json!(selected.iter().map(|(_, r)| r).collect::<Vec<_>>());
            scope
        } else if all || name == "correlations" {
            context_scope.context("select a registered project or repository scope")?
        } else if let Some(repo) = args.get("repo").and_then(Value::as_str) {
            let (scope, root) = self.resolve(repo, cwd, local)?;
            args["repo"] = json!(root);
            scope
        } else if let Some((scope, root)) = self.root_scope(cwd) {
            args["repo"] = json!(root);
            scope
        } else {
            context_scope.context("no registered project or repository at client working directory; supply a repository or project")?
        };
        ensure!(
            project_scope.is_none_or(|i| i == scope),
            "explicit project and repository resolve to different scopes"
        );
        if let Some(path) = explicit_project {
            args["project"] = json!(path);
        }
        Ok(Selection { scope, args })
    }

    pub(super) fn cli(&self, cli: &mut Cli, cwd: &Path) -> Result<()> {
        let (name, repos, all) = match &cli.command {
            Command::Feature {
                repos, all_repos, ..
            }
            | Command::Compose {
                repos, all_repos, ..
            } => ("feature", repos.clone(), *all_repos),
            Command::Correlations { repos, .. } => (
                "correlations",
                if repos.is_empty() {
                    cli.repo.clone().into_iter().collect()
                } else {
                    repos.clone()
                },
                false,
            ),
            Command::HistorySync { all_repos, .. } => ("history-sync", Vec::new(), *all_repos),
            _ => ("repo", Vec::new(), false),
        };
        let args = json!({"repo":cli.repo,"project":cli.project,"repos":repos,"all_repos":all});
        let picked = self.select(name, &args, cwd)?;
        let scope = &self.scopes[picked.scope];
        cli.config = Some(scope.config.clone());
        cli.project = Some(
            picked
                .args
                .get("project")
                .and_then(Value::as_str)
                .map(PathBuf::from)
                .unwrap_or_else(|| scope.project_file.clone()),
        );
        cli.repo = picked
            .args
            .get("repo")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let inputs = picked
            .args
            .get("repos")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        match &mut cli.command {
            Command::Feature { repos, .. }
            | Command::Compose { repos, .. }
            | Command::Correlations { repos, .. } => *repos = inputs,
            _ => {}
        }
        Ok(())
    }

    pub(super) fn configs(&self) -> impl Iterator<Item = &Path> {
        self.scopes.iter().map(|s| s.config.as_path())
    }
}

pub(super) struct RoutedServices {
    routes: Routes,
    services: Vec<Services>,
    history_scopes: BTreeMap<String, Vec<usize>>,
}

impl RoutedServices {
    pub(super) async fn connect(routes: Routes, shared: bool) -> Result<Self> {
        let mut services = Vec::new();
        let mut history_scopes: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (i, scope) in routes.scopes.iter().enumerate() {
            for repo in &scope.project.repos {
                if let Ok(source) = GitHubHistorySource.identify(Path::new(&repo.path), &repo.alias)
                {
                    let scopes = history_scopes.entry(source.key).or_default();
                    if !scopes.contains(&i) {
                        scopes.push(i);
                    }
                }
            }
            let service = Services::connect(Some(&scope.config), Some(&scope.project_file)).await?;
            #[cfg(unix)]
            let service = if shared {
                service.with_shared_reads()
            } else {
                service
            };
            #[cfg(not(unix))]
            let _ = shared;
            services.push(service);
        }
        Ok(Self {
            routes,
            services,
            history_scopes,
        })
    }

    pub(super) async fn call_from(
        &self,
        name: &str,
        args: &Value,
        cwd: Option<&Path>,
    ) -> Result<Value> {
        let bare = name.strip_prefix("chaos_").unwrap_or(name);
        if bare == "history" {
            // Exact repository queries select their known source scope. Queries
            // spanning scopes merge local rankings in deterministic order.
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(20)
                .min(20) as usize;
            let mut groups = Vec::new();
            let selected = args
                .pointer("/query/repository")
                .and_then(Value::as_str)
                .and_then(|repo| self.history_scopes.get(repo));
            for (i, service) in self.services.iter().enumerate() {
                if selected.is_some_and(|scopes| !scopes.contains(&i)) {
                    continue;
                }
                let value = service.call_tool_from(bare, args, cwd).await?;
                let rows = value.as_array().context("invalid history response")?;
                groups.push(rows.clone());
            }
            let mut hits = Vec::new();
            for rank in 0..limit {
                for group in &groups {
                    if let Some(hit) = group.get(rank) {
                        if !hits.contains(hit) {
                            hits.push(hit.clone());
                        }
                    }
                }
            }
            hits.truncate(limit);
            return Ok(json!(hits));
        }
        let cwd = cwd
            .map(Path::to_path_buf)
            .map_or_else(std::env::current_dir, Ok)?;
        let selected = self.routes.select(bare, args, &cwd)?;
        self.services[selected.scope]
            .call_tool_from(bare, &selected.args, Some(&cwd))
            .await
    }
}

#[async_trait::async_trait]
impl super::mcp::ToolRunner for RoutedServices {
    async fn call(&self, name: &str, args: Value) -> Result<Value> {
        self.call_from(name, &args, None).await
    }
}
