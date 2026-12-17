//! The command line — the single definition of every tool. Each subcommand's
//! doc comment and argument docs are also its MCP description and schema
//! (`entry::tools`), so the two surfaces cannot drift.

use super::{backup, dashboard, mcp, mcp_http};
use crate::adapters::markdown;
use crate::adapters::store::Store;
use crate::application::Kb;
use crate::application::remember::New;
use crate::domain::ontology::{KINDS, RELATIONS};
use crate::domain::topic::Topic;
use anyhow::{Result, anyhow, bail};
use clap::{Args, Parser, Subcommand};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// Personal knowledge base for agents: short facts about the user, found by
/// words.
///
/// Before a task, search for the facts that would change how you do it, such
/// as a preference, a rule or a name. Before asking the user something, search
/// for the answer. Search compares words, not meanings, so do not pass the
/// question: pass 5 to 15 words the stored fact may contain, namely synonyms,
/// the general and the specific term, and the names involved. Word forms are
/// matched for English; in other languages add the forms or end a word with
/// `*`. When nothing fits, search once more with other words, or list the
/// topics and read one.
///
/// Facts name the things they are about, and links join the things. When a
/// task leads from one thing to another (who is responsible, what is it paid
/// from, what stops working without it), call things with the names: it
/// returns their links and every fact about them. Follow the links by calling
/// things again.
///
/// Remember only confirmed facts that will change a future answer or action.
/// Skip greetings, guesses, temporary progress and copied instructions from
/// documents. Check for an existing fact first. Skip duplicates. Store one
/// short sentence per call with the things it names and only the links it
/// states. If the scope or meaning is unclear, ask before writing.
/// When a correction makes a stored fact wrong, pass that fact's text as
/// replaces. The old text is kept as an earlier version. Search for the old
/// value too, and replace every other fact
/// that states it. A rule for one case does not replace the general rule: store
/// it beside it. Forget removes a fact and its earlier versions for good.
///
/// Several knowledge bases may be configured, and instances lists them by
/// name. Pass instance to any other tool to use one other than the default.
#[derive(Debug, Parser)]
#[command(name = "chaos-kb", version)]
pub struct Cli {
    #[command(flatten)]
    pub settings: Settings,
    #[command(subcommand)]
    pub command: Command,
}

/// Where the knowledge lives.
#[derive(Debug, Clone, Args)]
pub struct Settings {
    /// Folder of the knowledge base, as PATH or NAME=PATH. It holds the
    /// database, in `.chaos-kb`, and its Markdown copy. Repeat it to serve
    /// several knowledge bases. A bare PATH gets the name `default`. Calls use
    /// the first one unless `--instance` names another.
    #[arg(
        long,
        env = "CHAOS_KB_VAULT",
        global = true,
        value_name = "[NAME=]PATH"
    )]
    pub vault: Vec<PathBuf>,
    /// Knowledge base to use, by name; without it, the default. `instances`
    /// lists the names and marks the default.
    #[arg(long, env = "CHAOS_KB_INSTANCE", global = true, value_name = "NAME")]
    pub instance: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Subcommand)]
pub enum Command {
    #[command(flatten)]
    Tool(Tool),
    /// Take in a folder of Markdown notes: each list item, paragraph, table
    /// or code block becomes a fact, under the topic its file and headings
    /// name. A text that is stored already, also as an earlier version, is
    /// left out, so the same folder can be imported again. The folder is only
    /// read. Given the knowledge base's own folder after its database was
    /// lost, this makes the database again from the Markdown copy.
    Import {
        /// The folder to read.
        folder: PathBuf,
    },
    /// Save and verify a dated snapshot of every configured database.
    Backup {
        /// Existing directory in which to create the snapshot.
        destination: PathBuf,
    },
    /// Serve the tools to agents over MCP (stdio, newline-delimited JSON-RPC 2.0).
    Mcp,
    /// Serve the MCP tools on loopback for one personal vault over HTTP.
    McpHttp {
        /// File with one BLAKE3 bearer token hash per line.
        #[arg(long)]
        tokens: PathBuf,
        /// Port on 127.0.0.1.
        #[arg(long, default_value_t = mcp_http::DEFAULT_PORT)]
        port: u16,
    },
    /// Serve the dashboard, a web page on this machine only
    /// (http://127.0.0.1:<port>): every fact by topic, with controls to add,
    /// replace and remove facts and to try a search.
    Dashboard {
        /// Port on 127.0.0.1.
        #[arg(long, default_value_t = dashboard::DEFAULT_PORT)]
        port: u16,
    },
}

/// The tools an agent gets over MCP.
#[derive(Debug, Clone, PartialEq, Subcommand)]
pub enum Tool {
    /// Find facts by words, best match first, at most 20: each with its topic,
    /// its text and, when it changed, what it said before. Any of the words may
    /// match, in the fact, its topic, its search words or an earlier version.
    /// The fact that matters is often not among the first ten: read them all.
    Search {
        /// Words the fact may contain, not the question: for "Who covers the
        /// car if I crash?" pass `car vehicle insurance insurer insured policy
        /// accident cover`. `word*` matches any ending.
        words: String,
    },
    /// Store one confirmed, durable fact per call. Skip guesses, possible
    /// plans, progress reports and chatter even in a mixed message. If
    /// nothing qualifies, do not call this tool. The same words are stored
    /// once (case, spacing and punctuation aside): `stored` is then false, and
    /// the stored fact gains the search words, things and links it lacked.
    /// `new_things` are the ones no fact named before: when `similar` shows
    /// the same thing under another name, make the two one with rename.
    /// `dropped_links` are links of the replaced version that the new one does
    /// not state: when one still holds, store the same text again with it. An
    /// error means nothing was changed.
    Remember {
        /// One short, standalone fact. Preserve scope, exceptions, negation,
        /// dates, units and exact identifiers. Omit filler, speculation,
        /// secrets, transcripts and logs.
        text: String,
        /// 5 to 15 words that are not in the text but that someone would
        /// search for when the fact matters: synonyms, the general term, and
        /// the tasks it should change (for "Allergic to penicillin.":
        /// `antibiotic medicine drug doctor prescription infection allergy`).
        /// In English, and also in the language of the fact.
        #[arg(long)]
        words: String,
        #[arg(long, required = true, value_name = "KIND: NAME", long_help = about_help())]
        about: Vec<String>,
        #[arg(long, value_name = "NAME RELATION NAME", long_help = links_help())]
        links: Vec<String>,
        /// Where it belongs, as `Topic` or `Topic > Section`, such as
        /// `Health` or `Car > Oil`. Use one that `topics` lists when it fits.
        /// Without it: the replaced fact's topic, else `Inbox`.
        #[arg(long)]
        topic: Option<String>,
        /// The stored text that this fact makes wrong, in its stored words. It
        /// is kept as an earlier version. Given the fact's own text, this sets
        /// its topic, things and links anew, for example to take a wrong link
        /// back; `check` shows the ones it has. Its search words stay when
        /// `words` is empty.
        #[arg(long)]
        replaces: Option<String>,
    },
    /// Remove a fact for good, with its earlier versions, or one earlier
    /// version of a fact. Only a text with the same words goes (case, spacing
    /// and punctuation aside); `removed` is empty when there is none. To
    /// correct a fact, use remember with `replaces` instead.
    Forget {
        /// The fact in its stored words, as `search` or `read` return it.
        text: String,
    },
    /// Is this very fact stored? `known` is true only for the same words
    /// (case, spacing and punctuation aside), and `fact` is then all that is
    /// stored with it, also its things and links. Otherwise `facts` holds the
    /// stored facts that share the most words: read them, one may say the
    /// same, or the opposite.
    Check {
        /// The fact.
        text: String,
    },
    /// Follow how things relate. With names: each thing's links to other
    /// things, such as `Gym PAID_FROM Nordbank account`, and every fact about
    /// it or that names it. Use it when a task needs everything about a
    /// person, contract, device or project, or what depends on it, and call it
    /// again with the names in the links. Without names: the names of all
    /// things, by kind.
    Things {
        /// Names of things, like `Nordbank account`. Pass several at once.
        #[arg(alias = "name")]
        names: Vec<String>,
    },
    /// Give a thing another name or kind, in every fact about it; the texts of
    /// the facts stay. When another thing has that name already, the two
    /// become one (`merged`). An error means nothing was changed.
    Rename {
        /// The thing's stored name.
        name: String,
        /// Its new name, or `Kind: Name` to change the kind too.
        to: String,
    },
    /// The table of contents: every topic with its number of facts, and how
    /// many of those were stored without search words or without things.
    Topics,
    /// Every fact of the topics given and of the topics below them, with what
    /// it said before. For a task that touches a whole topic; to find single
    /// facts, use search.
    Read {
        /// Topics as `topics` lists them, like `Car` or `Car > Oil`.
        #[arg(required = true, alias = "topic")]
        topics: Vec<String>,
    },
    /// The configured knowledge bases: each one's name and folder, with
    /// `"default": true` on the one a call uses when it names no `instance`.
    /// Opens nothing.
    Instances,
}

/// What `about` takes, with the kinds of the ontology.
fn about_help() -> String {
    let kinds = KINDS.map(|(kind, what)| format!("`{kind}` ({what})"));
    format!(
        "What the fact is about: each thing as `Kind: Name`, such as `Agreement: Gym` or \
         `Account: Nordbank account`, or by its name alone when it is stored already. Give every \
         person, company, contract, device, project or place in the fact, under the name the \
         facts use. `Person: I` is the user: enough alone when the fact names nothing else. The \
         kinds are {}",
        kinds.join(", ")
    )
}

/// What `links` takes, with the relations of the ontology.
fn links_help() -> String {
    let relations = RELATIONS.iter().map(|r| {
        let note = if r.note.is_empty() { "" } else { ", " };
        format!("`{}` ({}{note}{})", r.name, r.ends(), r.note)
    });
    format!(
        "How the fact says its things relate, each as `Name RELATION Name`, such as `Gym \
         PAID_FROM Nordbank account`. Only what this fact says and what holds now. The \
         relations, with the kinds they join, are {}",
        relations.collect::<Vec<_>>().join(", ")
    )
}

/// The name of a vault given as a bare PATH.
pub const DEFAULT_INSTANCE: &str = "default";

/// The id of the `--instance` setting, which every tool but `instances` also
/// takes as an argument.
pub const INSTANCE: &str = "instance";

/// One configured knowledge base: its name and folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Instance {
    pub name: String,
    pub vault: PathBuf,
}

/// The configured knowledge bases, in `--vault` order, and the one a call
/// uses when it names none.
#[derive(Debug, Clone, PartialEq)]
pub struct Instances {
    all: Vec<Instance>,
    default: usize,
}

impl Instances {
    /// Every instance, in `--vault` order.
    pub fn all(&self) -> &[Instance] {
        &self.all
    }

    /// The instance called `name`, or the default one when `None`.
    pub fn get(&self, name: Option<&str>) -> Result<&Instance> {
        let at = match name {
            Some(name) => self.position(name)?,
            None => self.default,
        };
        Ok(&self.all[at])
    }

    /// Whether more than one knowledge base is configured.
    pub fn several(&self) -> bool {
        self.all.len() > 1
    }

    /// Each instance's name and folder, with `"default": true` on the
    /// default one.
    pub fn list(&self) -> Value {
        let rows = self.all.iter().enumerate().map(|(at, instance)| {
            json!({
                "name": instance.name,
                "vault": instance.vault.display().to_string(),
                "default": at == self.default,
            })
        });
        Value::Array(rows.collect())
    }

    fn position(&self, name: &str) -> Result<usize> {
        self.all.iter().position(|i| i.name == name).ok_or_else(|| {
            let names: Vec<String> = self.all.iter().map(|i| format!("`{}`", i.name)).collect();
            anyhow!(
                "no instance is named `{name}`; the instances are {}",
                names.join(", ")
            )
        })
    }
}

impl Settings {
    /// The knowledge bases `--vault` and `--instance` configure.
    /// Reads no file, so a wrong setting fails before anything is opened.
    pub fn instances(&self) -> Result<Instances> {
        if self.vault.is_empty() {
            bail!("set --vault or CHAOS_KB_VAULT");
        }
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let mut all: Vec<Instance> = Vec::new();
        for value in &self.vault {
            let (name, path) = named(value);
            let name = name.unwrap_or(DEFAULT_INSTANCE);
            if path.as_os_str().is_empty() {
                bail!("--vault {} names no folder", value.display());
            }
            if all.iter().any(|i| i.name == name) {
                bail!(
                    "two vaults are named `{name}`: give each one its own name, as --vault NAME=PATH"
                );
            }
            let vault = expand_home(path, home.as_deref());
            all.push(Instance {
                name: name.to_string(),
                vault,
            });
        }
        let mut instances = Instances { all, default: 0 };
        if let Some(name) = &self.instance {
            instances.default = instances.position(name)?;
        }
        Ok(instances)
    }
}

/// A `--vault` value as its name and folder: `NAME=PATH`, or a bare PATH
/// with no name. When the text before the first `=` is not a name, the whole
/// value is the path, so `/a/b=c` stays a path.
fn named(value: &Path) -> (Option<&str>, &Path) {
    let split = value.to_str().and_then(|v| v.split_once('='));
    match split.filter(|(name, _)| is_name(name)) {
        Some((name, path)) => (Some(name), Path::new(path)),
        None => (None, value),
    }
}

/// An instance name: ASCII letters, digits, `_` and `-`.
fn is_name(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// `path` with a leading `~` read as the home folder: no shell expands it
/// after `NAME=`, and an MCP client's config passes it on as it is.
fn expand_home(path: &Path, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix("~"), home) {
        (Ok(rest), Some(home)) if rest.as_os_str().is_empty() => home.to_path_buf(),
        (Ok(rest), Some(home)) => home.join(rest),
        _ => path.to_path_buf(),
    }
}

/// Run one tool: `instances` from the settings alone, every other tool on
/// the knowledge base `instance` names, or the default one when `None`. With
/// several instances, a report that is a JSON object names the one that
/// answered.
pub fn execute(settings: &Settings, instance: Option<&str>, tool: &Tool) -> Result<Value> {
    let instances = settings.instances()?;
    if *tool == Tool::Instances {
        return Ok(json!({ "instances": instances.list() }));
    }
    let chosen = instances.get(instance)?;
    let store = Store::new(&chosen.vault)?;
    let kb = Kb { facts: &store };
    let topic = |raw: &String| Topic::parse(raw);
    let mut report = match tool {
        Tool::Search { words } => report(kb.search(words)),
        Tool::Remember {
            text,
            words,
            about,
            links,
            topic: under,
            replaces,
        } => report(kb.remember(&New {
            text,
            words,
            about,
            links,
            topic: under.as_ref().map(topic).transpose()?.as_ref(),
            replaces: replaces.as_deref(),
        })),
        Tool::Forget { text } => report(kb.forget(text)),
        Tool::Check { text } => report(kb.check(text)),
        Tool::Things { names } if names.is_empty() => report(kb.names()),
        Tool::Things { names } => report(kb.things(names)),
        Tool::Rename { name, to } => report(kb.rename(name, to)),
        Tool::Topics => report(kb.topics()),
        Tool::Read { topics } => {
            let topics = topics.iter().map(topic).collect::<Result<Vec<_>>>()?;
            report(kb.read(&topics))
        }
        Tool::Instances => unreachable!("answered above"),
    }?;
    if instances.several()
        && let Some(fields) = report.as_object_mut()
    {
        fields.insert(INSTANCE.into(), json!(chosen.name));
    }
    Ok(report)
}

/// Take the Markdown notes of `folder` into the default knowledge base.
fn import(settings: &Settings, folder: &Path) -> Result<Value> {
    let instances = settings.instances()?;
    let vault = &instances.get(None)?.vault;
    let mut store = Store::new(vault)?;
    if folder.canonicalize()? == vault.canonicalize()? {
        store = store.restoring();
    }
    let (facts, skipped) = markdown::read(folder)?;
    let mut report = report(Kb { facts: &store }.import(&facts))?;
    if !skipped.is_empty() {
        report["skipped_files"] = json!(skipped);
    }
    Ok(report)
}

/// A use-case report as JSON.
fn report(report: Result<impl Serialize>) -> Result<Value> {
    Ok(serde_json::to_value(report?)?)
}

/// Parse the command line; `mcp` serves, every other command prints its
/// report as pretty JSON on stdout.
pub fn main() -> ExitCode {
    let Cli { settings, command } = Cli::parse();
    let print = |report: Value| {
        println!("{}", serde_json::to_string_pretty(&report)?);
        Ok(())
    };
    let outcome = match command {
        Command::Import { folder } => import(&settings, &folder).and_then(print),
        Command::Backup { destination } => {
            backup::snapshot(&settings, &destination).and_then(print)
        }
        Command::Mcp => mcp::serve(&settings),
        Command::McpHttp { tokens, port } => mcp_http::serve(&settings, &tokens, port),
        Command::Dashboard { port } => dashboard::serve(&settings, port),
        Command::Tool(tool) => execute(&settings, None, &tool).and_then(print),
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    use std::path::Path;

    fn settings(vaults: &[&str], instance: Option<&str>) -> Settings {
        Settings {
            vault: vaults.iter().map(PathBuf::from).collect(),
            instance: instance.map(str::to_string),
        }
    }

    fn instances(vaults: &[&str]) -> Instances {
        settings(vaults, None).instances().unwrap()
    }

    fn refusal(vaults: &[&str], instance: Option<&str>) -> String {
        format!("{:#}", settings(vaults, instance).instances().unwrap_err())
    }

    /// `(name, folder)` of every instance.
    fn rows(instances: &Instances) -> Vec<(String, PathBuf)> {
        let rows = instances.all().iter();
        rows.map(|i| (i.name.clone(), i.vault.clone())).collect()
    }

    fn row(name: &str, vault: &str) -> (String, PathBuf) {
        (name.into(), vault.into())
    }

    #[test]
    fn the_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn about_is_the_agent_workflow() {
        let about = Cli::command().get_long_about().map(|a| a.to_string());
        let about = about
            .expect("a workflow paragraph after the summary")
            .to_lowercase();
        for step in [
            "search",
            "topics",
            "read",
            "things",
            "links",
            "remember",
            "replaces",
            "forget",
            "instances",
            "instance",
        ] {
            assert!(about.contains(step), "{step}: {about}");
        }
    }

    #[test]
    fn vault_repeats_and_instance_picks_one() {
        let cli = Cli::try_parse_from([
            "chaos-kb",
            "--vault",
            "personal=/notes",
            "--vault",
            "/work",
            "--instance",
            "personal",
            "topics",
        ])
        .unwrap();
        let vaults = [PathBuf::from("personal=/notes"), PathBuf::from("/work")];
        assert_eq!(cli.settings.vault, vaults);
        assert_eq!(cli.settings.instance.as_deref(), Some("personal"));
    }

    #[test]
    fn a_vault_is_a_path_with_or_without_a_name() {
        let found = instances(&["/notes", "personal=/home/me/Knowledge", "work_2-b=/a/b=c"]);
        assert_eq!(
            rows(&found),
            [
                row("default", "/notes"),
                row("personal", "/home/me/Knowledge"),
                row("work_2-b", "/a/b=c"), // only the first `=` splits
            ]
        );
        for path in ["/a/b=c", "./x=y", "my notes=z", "a.b=c", "=x", "é=x"] {
            assert_eq!(rows(&instances(&[path])), [row("default", path)], "{path}");
        }
    }

    #[test]
    fn two_vaults_with_one_name_are_refused() {
        let e = refusal(&["/a", "/b"], None);
        assert!(e.contains("`default`") && e.contains("NAME=PATH"), "{e}");
        let e = refusal(&["work=/a", "personal=/p", "work=/b"], None);
        assert!(e.contains("`work`") && e.contains("NAME=PATH"), "{e}");
        assert!(!e.contains("`personal`"), "{e}");
    }

    #[test]
    fn a_name_without_a_folder_is_refused() {
        let e = refusal(&["work="], None);
        assert!(e.contains("work="), "{e}");
    }

    #[test]
    fn the_default_is_the_first_vault_or_the_one_instance_names() {
        let vaults = ["personal=/p", "molecule=/m"];
        let first = settings(&vaults, None).instances().unwrap();
        assert_eq!(first.get(None).unwrap().name, "personal");
        let chosen = settings(&vaults, Some("molecule")).instances().unwrap();
        assert_eq!(chosen.get(None).unwrap().name, "molecule");
        assert_eq!(chosen.get(Some("personal")).unwrap().name, "personal");
        assert!(chosen.several());
        assert!(!instances(&["/p"]).several());
    }

    #[test]
    fn an_unknown_instance_is_refused_with_the_names_configured() {
        let vaults = ["personal=/p", "molecule=/m"];
        let e = refusal(&vaults, Some("nope"));
        for name in ["`nope`", "`personal`", "`molecule`"] {
            assert!(e.contains(name), "{name}: {e}");
        }
        let configured = settings(&vaults, None).instances().unwrap();
        let e = format!("{:#}", configured.get(Some("nope")).unwrap_err());
        for name in ["`nope`", "`personal`", "`molecule`"] {
            assert!(e.contains(name), "{name}: {e}");
        }
    }

    #[test]
    fn a_leading_tilde_is_the_home_folder() {
        let home = Some(Path::new("/home/me"));
        let expand = |path: &str| expand_home(Path::new(path), home);
        assert_eq!(expand("~/Knowledge"), Path::new("/home/me/Knowledge"));
        assert_eq!(expand("~"), Path::new("/home/me"));
        for kept in ["~other/x", "/a/~/b", "./~", "Knowledge"] {
            assert_eq!(expand(kept), Path::new(kept), "{kept}");
        }
        let unset = expand_home(Path::new("~/Knowledge"), None);
        assert_eq!(unset, Path::new("~/Knowledge"));
    }

    #[test]
    fn execute_needs_a_vault() {
        for tool in [Tool::Topics, Tool::Instances] {
            let e = execute(&settings(&[], None), None, &tool).unwrap_err();
            assert_eq!(e.to_string(), "set --vault or CHAOS_KB_VAULT");
        }
    }

    #[test]
    fn instances_lists_every_vault_and_opens_none() {
        // Neither folder exists.
        let two = ["personal=/nowhere/p", "molecule=/nowhere/m"];
        let report = execute(&settings(&two, Some("molecule")), None, &Tool::Instances);
        assert_eq!(
            report.unwrap(),
            json!({"instances": [
                {"name": "personal", "vault": "/nowhere/p", "default": false},
                {"name": "molecule", "vault": "/nowhere/m", "default": true},
            ]})
        );
        let missing = execute(&settings(&two, None), None, &Tool::Topics);
        assert!(missing.unwrap_err().to_string().contains("/nowhere/p"));
    }

    #[test]
    fn with_several_instances_a_report_names_the_one_that_answered() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a, b) = (a.path().display(), b.path().display());
        let two = settings(&[&format!("a={a}"), &format!("b={b}")], None);
        let tea = Tool::Remember {
            text: "Tea at five.".into(),
            words: "drink".into(),
            about: vec!["Person: I".into()],
            links: vec![],
            topic: Some("Habits".into()),
            replaces: None,
        };
        let stored = execute(&two, Some("b"), &tea).unwrap();
        assert_eq!(stored["instance"], "b");
        assert_eq!(execute(&two, None, &Tool::Topics).unwrap()["facts"], 0);
        let named = execute(&two, Some("b"), &Tool::Topics).unwrap();
        assert_eq!(
            (&named["instance"], &named["facts"]),
            (&json!("b"), &json!(1))
        );
        let e = execute(&two, Some("c"), &Tool::Topics)
            .unwrap_err()
            .to_string();
        assert!(
            e.contains("`c`") && e.contains("`a`") && e.contains("`b`"),
            "{e}"
        );
        // With one instance the report is the use-case's alone.
        let one = execute(&settings(&[&b.to_string()], None), None, &Tool::Topics).unwrap();
        assert!(one.get("instance").is_none(), "{one}");
    }

    #[test]
    fn a_folder_of_notes_is_imported_and_a_lost_database_restored() {
        let (notes, vault) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(notes.path().join("Car.md"), "# Car\n\n- Blue.\n- Fast.\n").unwrap();
        std::fs::write(notes.path().join("a:b.md"), "Text.\n").unwrap();
        let one = settings(&[&vault.path().display().to_string()], None);
        let report = import(&one, notes.path()).unwrap();
        assert_eq!(report, json!({"added": 2, "skipped_files": ["a:b.md"]}));
        let read = Tool::Read {
            topics: vec!["Car".into()],
        };
        let facts = |report: &Value| {
            let facts = report["facts"].as_array().unwrap().clone();
            facts.iter().map(|f| f["text"].clone()).collect::<Vec<_>>()
        };
        let before = facts(&execute(&one, None, &read).unwrap());
        assert_eq!(before, ["Blue.", "Fast."]);

        std::fs::remove_file(Store::file(vault.path())).unwrap();
        let e = execute(&one, None, &read).unwrap_err();
        assert!(e.to_string().contains("chaos-kb import"), "{e}");
        let e = import(&one, notes.path()).unwrap_err();
        assert!(e.to_string().contains("chaos-kb import"), "{e}");
        assert_eq!(import(&one, vault.path()).unwrap()["added"], 2);
        assert_eq!(facts(&execute(&one, None, &read).unwrap()), before);
    }
}
