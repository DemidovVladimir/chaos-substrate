//! The MCP tool roster, derived from the clap definition in `entry::cli`:
//! one tool per [`Tool`] subcommand, named `kb_<subcommand>`, described by its
//! doc comment, with a JSON Schema built from its arguments. Calls are turned
//! back into argv and parsed by the same clap definition, so validation lives
//! in exactly one place. Every tool but `instances` also takes `instance`,
//! defined once as the `--instance` setting.

use super::cli::{Cli, INSTANCE, Tool};
use anyhow::{Context, Result, anyhow, bail};
use clap::builder::StyledStr;
use clap::{Arg, ArgAction, CommandFactory, Parser};
use serde_json::{Map, Value, json};

/// Prefix of every MCP tool name.
pub const PREFIX: &str = "kb_";

/// Runs a parsed tool on the instance a call names, or on the default one
/// when it names none: the real knowledge bases in production, stand-ins in
/// tests.
pub type Run<'a> = dyn Fn(Option<&str>, &Tool) -> Result<Value> + 'a;

/// What one MCP call may set: a tool, without the CLI's settings. Left
/// unbuilt, its subcommands hold only their own arguments (no help flag).
#[derive(Parser)]
struct Call {
    #[command(subcommand)]
    tool: Tool,
}

/// Every tool as a `tools/list` entry, in subcommand order.
pub fn tools() -> Vec<Value> {
    Call::command().get_subcommands().map(tool).collect()
}

/// Parse an MCP call (`kb_check`, `{"text": "…"}`) into a [`Tool`] through
/// clap, exactly as the CLI would, and the `instance` it names, if any.
/// `None` when no tool has that name; invalid arguments fail with clap's
/// message.
pub fn command(name: &str, arguments: &Value) -> Option<Result<(Tool, Option<String>)>> {
    let call = Call::command();
    let sub = call.find_subcommand(name.strip_prefix(PREFIX)?)?;
    let parsed = split(sub, arguments).and_then(|(given, instance)| {
        let argv = argv(call.get_name(), sub, &given)?;
        let call =
            Call::try_parse_from(argv).map_err(|e| anyhow!("{}", e.to_string().trim_end()))?;
        Ok((call.tool, instance))
    });
    Some(parsed)
}

/// A call's arguments without `instance`, and the instance it names: that
/// picks the knowledge base, so clap never sees it.
fn split(sub: &clap::Command, arguments: &Value) -> Result<(Map<String, Value>, Option<String>)> {
    let name = sub.get_name();
    let mut given = arguments
        .as_object()
        .with_context(|| format!("{PREFIX}{name} arguments must be a JSON object"))?
        .clone();
    if !takes_instance(sub) {
        return Ok((given, None));
    }
    let instance = match given.remove(INSTANCE) {
        None | Some(Value::Null) => None,
        Some(Value::String(instance)) => Some(instance),
        Some(_) => bail!("`{INSTANCE}` must be a string"),
    };
    Ok((given, instance))
}

/// Whether `sub` opens a knowledge base, and so takes `instance`: every tool
/// but `instances`, which lists them.
fn takes_instance(sub: &clap::Command) -> bool {
    sub.get_name() != "instances"
}

/// The `--instance` setting, whose id and help are also the `instance`
/// argument of every tool that takes it.
fn instance_setting() -> Arg {
    let cli = Cli::command();
    let found = cli.get_arguments().find(|a| a.get_id() == INSTANCE);
    found.expect("the --instance setting").clone()
}

/// The agent workflow guide: the CLI's about text.
pub fn instructions() -> String {
    let cli = Cli::command();
    help(cli.get_long_about(), cli.get_about())
}

/// The Markdown tool reference embedded in README.md between the
/// `<!-- tools:start -->` and `<!-- tools:end -->` markers.
pub fn markdown() -> String {
    let call = Call::command();
    let mut sections: Vec<String> = call
        .get_subcommands()
        .map(|sub| section(call.get_name(), sub))
        .collect();
    sections.push(settings());
    sections.join("\n")
}

/// The command line the CLI would get for these arguments: options as
/// `--long=value`, a list as one value per item, positionals after `--` in definition order and a list's items in
/// their own order (so values starting with `-` stay values).
fn argv(bin: &str, sub: &clap::Command, given: &Map<String, Value>) -> Result<Vec<String>> {
    let mut argv = vec![bin.to_string(), sub.get_name().to_string()];
    let mut positionals = Vec::new();
    for (key, value) in given {
        let (position, arg) = sub
            .get_arguments()
            .enumerate()
            .find(|(_, a)| named(a, key))
            .ok_or_else(|| unknown_key(sub, key))?;
        match (Kind::of(arg), value) {
            (_, Value::Null) => {}
            (Kind::List, Value::Array(items)) => {
                for item in items {
                    let text = item
                        .as_str()
                        .with_context(|| format!("`{key}` must be a list of strings"))?;
                    push(arg, position, text.to_string(), &mut argv, &mut positionals)?;
                }
            }
            (_, Value::String(text)) => {
                push(arg, position, text.clone(), &mut argv, &mut positionals)?;
            }
            (kind, _) => bail!("`{key}` must be a {}", kind.name()),
        }
    }
    if !positionals.is_empty() {
        // Stable: a list's items keep their order.
        positionals.sort_by_key(|(position, _)| *position);
        argv.push("--".into());
        argv.extend(positionals.into_iter().map(|(_, text)| text));
    }
    Ok(argv)
}

/// One value of `arg`: an option on `argv`, or a positional for later.
fn push(
    arg: &Arg,
    position: usize,
    text: String,
    argv: &mut Vec<String>,
    positionals: &mut Vec<(usize, String)>,
) -> Result<()> {
    if arg.is_positional() {
        positionals.push((position, text));
    } else {
        argv.push(format!("--{}={text}", long(arg)?));
    }
    Ok(())
}

/// The JSON type of a tool argument, read from its clap action. Only the two
/// types the tools use.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    String,
    /// A `Vec<String>`: an array of strings.
    List,
}

impl Kind {
    fn of(arg: &Arg) -> Kind {
        if matches!(arg.get_action(), ArgAction::Append) {
            Kind::List
        } else {
            Kind::String
        }
    }

    fn name(self) -> &'static str {
        match self {
            Kind::String => "string",
            Kind::List => "array",
        }
    }
}

/// One tool argument, as both the MCP schema and the README table show it.
struct Param {
    id: String,
    /// Other names a call may use; the README lists them, the schema does not.
    aliases: Vec<String>,
    kind: Kind,
    required: bool,
    description: String,
}

/// A tool's arguments, in definition order, then `instance` when it takes
/// one.
fn params(sub: &clap::Command) -> Vec<Param> {
    let mut params: Vec<Param> = sub.get_arguments().map(param).collect();
    if takes_instance(sub) {
        params.push(param(&instance_setting()));
    }
    params
}

fn param(arg: &Arg) -> Param {
    Param {
        id: arg.get_id().to_string(),
        aliases: arg
            .get_all_aliases()
            .unwrap_or_default()
            .into_iter()
            .map(str::to_string)
            .collect(),
        kind: Kind::of(arg),
        required: arg.is_required_set(),
        description: help(arg.get_long_help(), arg.get_help()),
    }
}

/// Whether `key` names `arg`: its id, or one of its aliases (left out of the
/// schema, for callers that guess the name).
fn named(arg: &Arg, key: &str) -> bool {
    arg.get_id() == key
        || arg
            .get_all_aliases()
            .is_some_and(|aliases| aliases.contains(&key))
}

fn unknown_key(sub: &clap::Command, key: &str) -> anyhow::Error {
    let known: Vec<String> = params(sub).iter().map(|p| format!("`{}`", p.id)).collect();
    let takes = if known.is_empty() {
        "none".to_string()
    } else {
        known.join(", ")
    };
    anyhow!(
        "{PREFIX}{} has no argument `{key}`; it takes {takes}",
        sub.get_name()
    )
}

fn long(arg: &Arg) -> Result<&str> {
    arg.get_long()
        .with_context(|| format!("`{}` has no --long flag", arg.get_id()))
}

/// What `--help` shows: the long text when there is one, else the short one.
fn help(long: Option<&StyledStr>, short: Option<&StyledStr>) -> String {
    long.or(short).map(ToString::to_string).unwrap_or_default()
}

/// One `tools/list` entry: name, description, and the JSON Schema of the
/// arguments.
fn tool(sub: &clap::Command) -> Value {
    let params = params(sub);
    let mut properties = Map::new();
    for p in &params {
        let mut property = json!({"type": p.kind.name(), "description": p.description});
        if p.kind == Kind::List {
            property["items"] = json!({"type": "string"});
            if p.required {
                property["minItems"] = json!(1);
            }
        }
        properties.insert(p.id.clone(), property);
    }
    let required: Vec<&str> = params
        .iter()
        .filter(|p| p.required)
        .map(|p| p.id.as_str())
        .collect();
    let mut schema =
        json!({"type": "object", "properties": properties, "additionalProperties": false});
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    json!({
        "name": format!("{PREFIX}{}", sub.get_name()),
        "description": help(sub.get_long_about(), sub.get_about()),
        "inputSchema": schema,
    })
}

/// One tool: heading, description, and an args table (required args first,
/// then by name).
fn section(bin: &str, sub: &clap::Command) -> String {
    let name = sub.get_name();
    let about = help(sub.get_long_about(), sub.get_about());
    let mut out = format!(
        "### `{PREFIX}{name}` · `{bin} {name}`\n\n{}\n",
        prose(&about)
    );
    let mut params = params(sub);
    if params.is_empty() {
        return out;
    }
    params.sort_by(|a, b| (!a.required, &a.id).cmp(&(!b.required, &b.id)));
    out.push_str("\n| arg | type | description |\n|---|---|---|\n");
    for p in params {
        let mark = if p.required { " (required)" } else { "" };
        let also: String = p.aliases.iter().map(|a| format!(", or `{a}`")).collect();
        let kind = match p.kind {
            Kind::List => "list of strings",
            kind => kind.name(),
        };
        out.push_str(&format!(
            "| `{}`{mark}{also} | {kind} | {} |\n",
            p.id,
            cell(&p.description)
        ));
    }
    out
}

/// The global settings every command takes, with their environment variables.
fn settings() -> String {
    let mut out = String::from(
        "### Settings\n\n| flag | env var | default | description |\n|---|---|---|---|\n",
    );
    // Unbuilt, the CLI's own arguments are exactly the settings.
    for arg in Cli::command().get_arguments() {
        let flag = arg
            .get_long()
            .map(|l| format!("`--{l}`"))
            .unwrap_or_default();
        let env = arg
            .get_env()
            .map(|e| format!("`{}`", e.to_string_lossy()))
            .unwrap_or_default();
        let default: Vec<String> = arg
            .get_default_values()
            .iter()
            .map(|d| format!("`{}`", d.to_string_lossy()))
            .collect();
        let description = cell(&help(arg.get_long_help(), arg.get_help()));
        out.push_str(&format!(
            "| {flag} | {env} | {} | {description} |\n",
            default.join(", ")
        ));
    }
    out
}

/// Markdown prose: `<` outside code spans escaped, so `<vault>` is not HTML.
fn prose(text: &str) -> String {
    let parts: Vec<String> = text
        .split('`')
        .enumerate()
        .map(|(i, part)| match i % 2 {
            0 => part.replace('<', "&lt;"),
            _ => part.to_string(),
        })
        .collect();
    parts.join("`")
}

/// One table cell: prose on a single line, pipes escaped.
fn cell(text: &str) -> String {
    prose(text).replace('|', "\\|").replace('\n', " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str) -> Value {
        tools().into_iter().find(|t| t["name"] == name).expect(name)
    }

    fn call(name: &str, arguments: Value) -> Result<Tool> {
        let parsed = command(name, &arguments).expect("a tool");
        parsed.map(|(tool, _)| tool)
    }

    fn rejection(name: &str, arguments: Value) -> String {
        format!("{:#}", call(name, arguments).unwrap_err())
    }

    fn check(text: &str) -> Tool {
        Tool::Check { text: text.into() }
    }

    fn read(topics: &[&str]) -> Tool {
        Tool::Read {
            topics: topics.iter().map(|t| t.to_string()).collect(),
        }
    }

    #[test]
    fn one_tool_per_subcommand_except_the_commands_for_people() {
        let names: Vec<Value> = tools().into_iter().map(|t| t["name"].clone()).collect();
        assert_eq!(
            names,
            [
                "kb_search",
                "kb_remember",
                "kb_forget",
                "kb_check",
                "kb_things",
                "kb_rename",
                "kb_topics",
                "kb_read",
                "kb_instances"
            ]
        );
        for name in [
            "kb_mcp",
            "kb_dashboard",
            "kb_import",
            "kb_nope",
            "check",
            "",
        ] {
            assert!(command(name, &json!({})).is_none(), "{name}");
        }
    }

    #[test]
    fn descriptions_are_the_cli_help() {
        // Built, every subcommand's help shows the global settings too.
        let mut cli = Cli::command();
        cli.build();
        for t in tools() {
            let name = t["name"].as_str().unwrap();
            let sub = cli.find_subcommand_mut(&name[PREFIX.len()..]).unwrap();
            let help = sub.render_long_help().to_string();
            let description = t["description"].as_str().unwrap();
            assert!(!description.is_empty(), "{name}");
            assert!(help.contains(description), "{name}:\n{help}");
            for (arg, property) in t["inputSchema"]["properties"].as_object().unwrap() {
                let description = property["description"].as_str().unwrap();
                assert!(help.contains(description), "{name}.{arg}");
            }
        }
    }

    #[test]
    fn schemas_have_types_and_required_arguments() {
        let schema = |name| tool(name)["inputSchema"].clone();
        let remember = schema("kb_remember");
        assert_eq!(remember["additionalProperties"], false);
        assert_eq!(remember["required"], json!(["text", "words", "about"]));
        assert_eq!(remember["properties"]["links"]["type"], "array");
        assert_eq!(remember["properties"]["replaces"]["type"], "string");

        let read = schema("kb_read");
        assert_eq!(read["required"], json!(["topics"]));
        let topics = &read["properties"]["topics"];
        assert_eq!(topics["type"], "array");
        assert_eq!(topics["items"], json!({"type": "string"}));
        assert_eq!(topics["minItems"], 1);
        assert!(schema("kb_topics").get("required").is_none());
    }

    #[test]
    fn every_tool_but_instances_takes_the_instance_setting() {
        let description = instance_setting().get_help().unwrap().to_string();
        for t in tools() {
            let properties = &t["inputSchema"]["properties"];
            if t["name"] == "kb_instances" {
                assert_eq!(properties, &json!({}), "{t}");
                continue;
            }
            assert_eq!(
                properties[INSTANCE],
                json!({"type": "string", "description": description}),
                "{t}"
            );
            let required = t["inputSchema"]["required"].as_array().cloned();
            assert!(!required.unwrap_or_default().contains(&json!(INSTANCE)));
        }
    }

    #[test]
    fn the_instance_is_taken_out_before_clap_parses_the_tool() {
        let parsed = |arguments: Value| command("kb_check", &arguments).unwrap();
        assert_eq!(
            parsed(json!({"text": "tea", "instance": "--limit"})).unwrap(),
            (check("tea"), Some("--limit".to_string()))
        );
        for arguments in [
            json!({"text": "tea"}),
            json!({"text": "tea", "instance": null}),
        ] {
            assert_eq!(parsed(arguments).unwrap(), (check("tea"), None));
        }
        let e = rejection("kb_check", json!({"text": "tea", "instance": 3}));
        assert!(e.contains("`instance` must be a string"), "{e}");
        let e = rejection("kb_instances", json!({"instance": "molecule"}));
        assert_eq!(e, "kb_instances has no argument `instance`; it takes none");
        assert_eq!(call("kb_instances", json!({})).unwrap(), Tool::Instances);
    }

    #[test]
    fn calls_parse_like_the_cli() {
        let search = Tool::Search {
            words: "tea drink".into(),
        };
        let words = json!({"words": "tea drink"});
        assert_eq!(call("kb_search", words).unwrap(), search);
        // Values that look like flags stay values, and null means absent.
        let arguments = json!({"text": "-v is verbose", "words": "--loud", "topic": "-x",
                               "about": ["-v", "Service: ls"], "replaces": null});
        assert_eq!(
            call("kb_remember", arguments).unwrap(),
            Tool::Remember {
                text: "-v is verbose".into(),
                words: "--loud".into(),
                about: vec!["-v".into(), "Service: ls".into()],
                links: vec![],
                topic: Some("-x".into()),
                replaces: None,
            }
        );
        assert_eq!(
            call("kb_check", json!({"text": "--help"})).unwrap(),
            check("--help")
        );
        assert_eq!(call("kb_topics", json!({})).unwrap(), Tool::Topics);
    }

    #[test]
    fn a_list_keeps_its_order_and_may_be_one_string() {
        let topics = ["Food", "Car > Oil", "-dash"];
        assert_eq!(
            call("kb_read", json!({"topics": topics})).unwrap(),
            read(&topics)
        );
        // `topic` is the field name in the topics rows.
        assert_eq!(
            call("kb_read", json!({"topic": "Car"})).unwrap(),
            read(&["Car"])
        );
        let e = rejection("kb_read", json!({"topics": ["Food", 7]}));
        assert!(e.contains("`topics`") && e.contains("strings"), "{e}");
        // Without names it lists them all.
        let all = call("kb_things", json!({"names": []})).unwrap();
        assert_eq!(all, Tool::Things { names: vec![] });
        let e = rejection("kb_read", json!({"topics": []}));
        assert!(e.contains("required"), "{e}");
    }

    #[test]
    fn bad_arguments_are_rejected_by_name() {
        let e = rejection("kb_check", json!({"text": "tea", "vault": "/notes"}));
        assert_eq!(
            e,
            "kb_check has no argument `vault`; it takes `text`, `instance`"
        );
        let e = rejection("kb_remember", json!({"text": "Tea at five."}));
        for missing in ["required", "--words", "--about"] {
            assert!(e.contains(missing), "{missing}: {e}");
        }
        // Agents cut the list short and missed facts, so it has a fixed length.
        let e = rejection("kb_search", json!({"words": "tea", "limit": 5}));
        assert!(e.contains("no argument `limit`"), "{e}");
        for text in [json!(["tea"]), json!(5)] {
            let e = rejection("kb_check", json!({"text": text}));
            assert!(e.contains("`text` must be a string"), "{e}");
        }
        assert!(rejection("kb_check", json!(["tea"])).contains("object"));
    }

    #[test]
    fn prose_escapes_angle_brackets_only_outside_code() {
        assert_eq!(prose("a <b> `<c>` <d>"), "a &lt;b> `<c>` &lt;d>");
    }

    #[test]
    fn markdown_has_one_section_per_tool_and_the_settings() {
        let md = markdown();
        for t in tools() {
            let name = t["name"].as_str().unwrap();
            let heading = format!("### `{name}` · `chaos-kb {}`", &name[PREFIX.len()..]);
            assert!(md.contains(&heading), "{heading}\n{md}");
            assert!(md.contains(t["description"].as_str().unwrap()), "{md}");
        }
        assert!(md.contains("| `words` (required) |"), "{md}");
        assert!(md.contains("| `--vault` | `CHAOS_KB_VAULT` |"), "{md}");
        let instances = md.split_once("### `kb_instances`").unwrap().1;
        let instances = instances.split_once("### ").unwrap().0;
        assert!(!instances.contains("| arg |"), "{instances}");
    }

    #[test]
    fn readme_embeds_the_generated_reference() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/README.md");
        let readme = std::fs::read_to_string(path).unwrap();
        let block = readme
            .split_once("<!-- tools:start -->")
            .and_then(|(_, rest)| rest.split_once("<!-- tools:end -->"))
            .map(|(block, _)| block.trim())
            .expect("README.md has the tools markers");
        let expected = markdown();
        assert!(
            block == expected.trim(),
            "README.md is stale; put this between the markers:\n\n{expected}"
        );
    }
}
