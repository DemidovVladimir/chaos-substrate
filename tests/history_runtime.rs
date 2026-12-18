//! The public CLI and MCP expose compact provenance without a code database.
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn command(config: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_chaos"))
        .arg("--config")
        .arg(config)
        .args(args)
        .env("DATABASE_URL", "postgres://unreachable@127.0.0.1:1/no_db")
        .output()
        .unwrap()
}

#[test]
fn import_and_query_provenance_without_code_graph_or_database_server() {
    let tmp = tempfile::tempdir().unwrap();
    let config = tmp.path().join("settings.toml");
    fs::write(
        &config,
        r#"
[storage]
backend = "relate"
path = "code.rl"
history_path = "provenance.rl"
[embedding]
provider = "ollama"
model = "embeddinggemma"
dimensions = 768
"#,
    )
    .unwrap();
    let sha = "a".repeat(40);
    let parent = "b".repeat(40);
    let date = "2026-01-02T03:04:05Z";
    let commit = |sha: &str, parents: Vec<String>| {
        json!({
            "sha":sha,"parents":parents,"author_name":"Commit Author","committer_name":"Committer",
            "authored_at":date,"committed_at":date,"title":"feat: lab resolver"
        })
    };
    let batch = json!([{
        "repository":{"key":"example/repo","alias":"repo","head":sha,"branch":"main","shallow":false},
        "base_generation":null,"collected_at":date,"full_pulls":true,"full_issues":true,"github_issues_enabled":true,
        "reachable_commits":[sha,parent],
        "commits":[commit(&sha,vec![parent.clone()]),commit(&parent,vec![])],
        "pull_requests":[{
            "number":42,"title":"feat: lab resolver EX-12","state":"merged","is_draft":false,
            "opener":"pr-opener","merger":"merge-actor","created_at":date,"updated_at":date,
            "closed_at":date,"merged_at":date,"base":"main","head":"feature",
            "merge_sha":sha,"url":"https://github.com/example/repo/pull/42",
            "references":[{"kind":"linear_link","workspace":"example","identifier":"EX-12","url":"https://linear.app/example/issue/EX-12/lab"}]
        }],
        "issues":[],"merge_changes":[{"sha":sha,"changes":[{"path":"src/lab.ts","status":"added"}]}]
    }]);
    let source = tmp.path().join("batch.json");
    fs::write(&source, serde_json::to_vec(&batch).unwrap()).unwrap();
    let output = command(&config, &["history-import", source.to_str().unwrap()]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!tmp.path().join("code.rl").exists());
    assert!(tmp.path().join("provenance.rl").is_file());
    let query = json!({"kind":"file","repository":"example/repo","path":"src/lab.ts"});
    let output = command(&config, &["history-query", &query.to_string()]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let hits: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(hits[0]["record"]["number"], 42);
    assert_eq!(hits[0]["record"]["opener"], "pr-opener");
    assert_eq!(hits[0]["record"]["merger"], "merge-actor");
    assert_eq!(hits[0]["evidence"]["kind"], "first_parent_file_change");
    assert_eq!(hits[0]["evidence"]["path"], "src/lab.ts");
    assert_eq!(hits[0]["reachable"], true);
    let mut child = Command::new(env!("CARGO_BIN_EXE_chaos"))
        .arg("--config")
        .arg(&config)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"chaos_history","arguments":{"query":query}}});
    writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["result"]["isError"], false);
    let content: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(hits, content);
}
