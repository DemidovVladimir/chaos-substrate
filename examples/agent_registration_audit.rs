//! Audit a normalized, private inventory of agent MCP registrations.
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Deserialize)]
struct Inventory {
    expected: Vec<Registration>,
    actual: Vec<Registration>,
}

#[derive(Debug, Deserialize)]
struct Registration {
    client: String,
    server: String,
    enabled: bool,
    command: Option<String>,
    args: Vec<String>,
    env_keys: Vec<String>,
}

fn audit(_inventory: &Inventory) -> Vec<String> {
    Vec::new()
}

fn main() -> Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .context("inventory JSON path required")?;
    let inventory: Inventory = serde_json::from_slice(&std::fs::read(Path::new(&path))?)?;
    let violations = audit(&inventory);
    for violation in &violations {
        eprintln!("{violation}");
    }
    println!(
        "{} expected, {} observed, {} violations",
        inventory.expected.len(),
        inventory.actual.len(),
        violations.len()
    );
    ensure!(violations.is_empty(), "agent registration audit failed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registration(client: &str, server: &str, command: &str, args: &[&str]) -> Registration {
        Registration {
            client: client.into(),
            server: server.into(),
            enabled: true,
            command: Some(command.into()),
            args: args.iter().map(|arg| (*arg).into()).collect(),
            env_keys: Vec::new(),
        }
    }

    fn code() -> Registration {
        registration(
            "desktop",
            "chaos-substrate",
            "/installed/chaos",
            &["mcp-proxy", "--socket", "/private/global.sock"],
        )
    }

    fn facts() -> Registration {
        registration(
            "codex",
            "chaos-kb",
            "/installed/chaos-kb",
            &["--vault", "/private/personal", "mcp"],
        )
    }

    #[test]
    fn accepts_matching_registrations_and_disabled_archives() {
        let mut archived = registration("grok", "archived", "remote", &[]);
        archived.enabled = false;
        assert!(audit(&Inventory {
            expected: vec![code(), facts()],
            actual: vec![code(), facts(), archived]
        })
        .is_empty());
    }

    #[test]
    fn rejects_legacy_code_and_broadened_fact_scope() {
        let mut old_code = registration("desktop", "chaos-substrate", "/old/chaos", &["mcp"]);
        old_code.env_keys.push("DATABASE_URL".into());
        let mut widened = facts();
        widened
            .args
            .splice(2..2, ["--vault".into(), "/private/other".into()]);
        let violations = audit(&Inventory {
            expected: vec![code(), facts()],
            actual: vec![old_code, widened],
        });
        assert_eq!(
            violations,
            [
                "desktop/chaos-substrate: command differs",
                "desktop/chaos-substrate: arguments differ",
                "desktop/chaos-substrate: environment keys differ",
                "codex/chaos-kb: arguments differ",
            ]
        );
        assert!(violations
            .iter()
            .all(|v| !v.contains("/private/") && !v.contains("DATABASE_URL")));
    }

    #[test]
    fn rejects_unexpected_enabled_archive_and_missing_registration() {
        let archived = registration("grok", "archived", "remote", &[]);
        let violations = audit(&Inventory {
            expected: vec![code()],
            actual: vec![archived],
        });
        assert_eq!(
            violations,
            [
                "desktop/chaos-substrate: missing",
                "grok/archived: unexpected enabled registration",
            ]
        );
    }

    #[test]
    fn rejects_duplicate_and_disabled_required_registrations() {
        let mut disabled = facts();
        disabled.enabled = false;
        let violations = audit(&Inventory {
            expected: vec![code(), facts()],
            actual: vec![code(), code(), disabled],
        });
        assert_eq!(
            violations,
            [
                "desktop/chaos-substrate: duplicate observation",
                "codex/chaos-kb: disabled",
            ]
        );
    }
}
