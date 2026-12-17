//! End to end: the real program, spoken to over MCP as an agent does, on a
//! real database file.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

fn program(vault: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_chaos-kb"));
    command.env_remove("CHAOS_KB_VAULT");
    command.env_remove("CHAOS_KB_INSTANCE");
    command.arg("--vault").arg(vault);
    command
}

/// A running MCP server.
struct Agent {
    child: Child,
    to: ChildStdin,
    from: BufReader<ChildStdout>,
}

impl Agent {
    fn new(vault: &Path) -> Agent {
        let mut child = program(vault)
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let to = child.stdin.take().unwrap();
        let from = BufReader::new(child.stdout.take().unwrap());
        Agent { child, to, from }
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        writeln!(self.to, "{request}").unwrap();
        let mut line = String::new();
        self.from.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()["result"].clone()
    }

    /// Call a tool; its report, or its error text.
    fn call(&mut self, tool: &str, arguments: Value) -> Result<Value, String> {
        let result = self.request("tools/call", json!({"name": tool, "arguments": arguments}));
        let text = result["content"][0]["text"].as_str().unwrap().to_string();
        match result["isError"] == true {
            true => Err(text),
            false => Ok(serde_json::from_str(&text).unwrap()),
        }
    }

    fn remember(&mut self, topic: &str, text: &str, words: &str) -> Value {
        let arguments = json!({"topic": topic, "text": text, "words": words,
                               "about": ["Person: I"]});
        self.call("kb_remember", arguments).unwrap()
    }
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn texts(report: &Value) -> Vec<&str> {
    let facts = report["facts"].as_array().unwrap();
    facts.iter().map(|f| f["text"].as_str().unwrap()).collect()
}

#[test]
fn one_agent_stores_and_corrects_and_another_finds() {
    let vault = tempfile::tempdir().unwrap();
    let mut first = Agent::new(vault.path());
    let hello = first.request("initialize", json!({"protocolVersion": "2025-11-25"}));
    let guide = hello["instructions"].as_str().unwrap();
    assert!(guide.contains("words, not meanings"), "{guide}");
    first.remember(
        "Health",
        "Allergic to penicillin.",
        "antibiotic medicine doctor",
    );
    first.remember("Home", "I live in Leeds.", "address city");
    let moved = json!({"text": "I live in Utrecht.", "words": "address city",
                       "about": ["Person: I"], "replaces": "i live in LEEDS"});
    let moved = first.call("kb_remember", moved).unwrap();
    assert_eq!(moved["replaced"], "I live in Leeds.");
    let again = first.remember("Inbox", "allergic to Penicillin", "prescription");
    assert_eq!(
        again,
        json!({"stored": false, "topic": "Health", "gained": true})
    );

    let mut second = Agent::new(vault.path());
    let found = second.call(
        "kb_search",
        json!({"words": "doctor prescribes antibiotics"}),
    );
    assert_eq!(texts(&found.unwrap()), ["Allergic to penicillin."]);
    let found = second.call("kb_search", json!({"words": "leeds"})).unwrap();
    assert_eq!(
        found["facts"],
        json!([{"topic": "Home", "text": "I live in Utrecht.", "replaced": ["I live in Leeds."]}])
    );
    let check = second
        .call("kb_check", json!({"text": "I live in Leeds."}))
        .unwrap();
    assert_eq!(
        (&check["known"], texts(&check)),
        (&json!(false), vec!["I live in Utrecht."])
    );
    let topics = second.call("kb_topics", json!({})).unwrap();
    assert_eq!(topics["facts"], 2);
    let gone = second
        .call("kb_forget", json!({"text": "I live in Utrecht."}))
        .unwrap();
    assert_eq!(gone["removed"][0]["replaced"], json!(["I live in Leeds."]));
    let found = first
        .call("kb_search", json!({"words": "leeds utrecht"}))
        .unwrap();
    assert!(texts(&found).is_empty());
    let refused = first.call(
        "kb_remember",
        json!({"text": "X.", "words": "x", "about": ["Person: I"], "replaces": "Y."}),
    );
    assert!(refused.unwrap_err().contains("no stored fact"));
}

#[test]
fn agents_follow_links_and_the_ontology_refuses_what_breaks_it() {
    let vault = tempfile::tempdir().unwrap();
    let mut first = Agent::new(vault.path());
    let gym = |about: Value, links: Value| {
        json!({"text": "The gym costs 40 euros a month, from my Nordbank account.",
               "words": "fitness sport fee", "topic": "Contracts",
               "about": about, "links": links})
    };
    let wrong = gym(
        json!(["Agreement: Gym", "Organization: Nordbank"]),
        json!(["Gym PAID_FROM Nordbank"]),
    );
    let refused = first.call("kb_remember", wrong).unwrap_err();
    assert!(
        refused.contains("Agreement → Account") && refused.contains("PROVIDED_BY"),
        "{refused}"
    );
    assert_eq!(first.call("kb_topics", json!({})).unwrap()["facts"], 0);
    let right = gym(
        json!(["Agreement: Gym", "Account: Nordbank account"]),
        json!(["Gym PAID_FROM Nordbank account"]),
    );
    let stored = first.call("kb_remember", right).unwrap();
    assert_eq!(
        stored["new_things"],
        json!([{"thing": "Account: Nordbank account"}, {"thing": "Agreement: Gym"}])
    );
    let card = json!({"text": "The card of the Nordbank account ends in July.",
                      "words": "expiry", "topic": "Money", "about": ["nordbank ACCOUNT"]});
    first.call("kb_remember", card).unwrap();

    let mut second = Agent::new(vault.path());
    let names = second.call("kb_things", json!({})).unwrap();
    assert_eq!(
        names,
        json!({"things": {"Account": ["Nordbank account"], "Agreement": ["Gym"]}})
    );
    let bank = second
        .call("kb_things", json!({"names": ["Nordbank account"]}))
        .unwrap();
    assert_eq!(
        bank["things"],
        json!([{"thing": "Account: Nordbank account", "links": ["Gym PAID_FROM Nordbank account"]}])
    );
    assert_eq!(texts(&bank).len(), 2);
    second
        .call("kb_rename", json!({"name": "Gym", "to": "Fit gym"}))
        .unwrap();

    // The Markdown copy holds all of it: a lost database is made again.
    std::fs::remove_file(vault.path().join(".chaos-kb/facts.rl")).unwrap();
    let import = program(vault.path())
        .arg("import")
        .arg(vault.path())
        .output();
    assert!(import.unwrap().status.success());
    let bank = second
        .call("kb_things", json!({"names": ["nordbank account"]}))
        .unwrap();
    assert_eq!(
        bank["things"][0]["links"],
        json!(["Fit gym PAID_FROM Nordbank account"])
    );
}

#[test]
fn a_writer_killed_at_any_moment_loses_nothing_that_was_confirmed() {
    let vault = tempfile::tempdir().unwrap();
    let seed = "This write was acknowledged before any interruption.";
    let control = program(vault.path())
        .args(["remember", seed, "--words", "count", "--topic", "Numbers"])
        .args(["--about", "Concept: Numbers"])
        .output()
        .unwrap();
    assert!(
        control.status.success(),
        "uninterrupted write failed with {}: {}",
        control.status,
        String::from_utf8_lossy(&control.stderr)
    );
    let report: Value = serde_json::from_slice(&control.stdout).unwrap();
    assert_eq!(report["stored"], true);

    let staged = vault.path().join(".chaos-kb/new.rl");
    let mut killed_with_staging = false;
    let mut confirmed = Vec::new();
    for n in 0..60 {
        let text = format!("Number {n}.");
        let mut writer = program(vault.path())
            .args(["remember", &text, "--words", "count", "--topic", "Numbers"])
            .args(["--about", "Concept: Numbers"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // Spread over the whole life of a writer, the last ones in peace.
        std::thread::sleep(Duration::from_millis(n * 3));
        let _ = writer.kill();
        if writer.wait().unwrap().success() {
            confirmed.push(text);
        } else {
            killed_with_staging |= staged.exists();
        }
    }
    assert!(killed_with_staging, "no terminated writer reached staging");
    assert!(
        !confirmed.is_empty(),
        "no write finished during the timed interruption trials"
    );
    let mut agent = Agent::new(vault.path());
    let all = agent
        .call("kb_read", json!({"topics": ["Numbers"]}))
        .unwrap();
    let all = texts(&all);
    assert!(
        all.contains(&seed),
        "the acknowledged control write is gone"
    );
    for text in &confirmed {
        assert!(
            all.contains(&text.as_str()),
            "{text} was confirmed and is gone"
        );
    }
    agent.remember("Numbers", "One more.", "count");
    let page = std::fs::read_to_string(vault.path().join("Numbers.md")).unwrap();
    assert_eq!(
        page.lines().filter(|l| l.starts_with("- ")).count(),
        all.len() + 1
    );
}
