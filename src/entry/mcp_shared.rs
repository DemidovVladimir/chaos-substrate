//! Opt-in, owner-only local transport for shared MCP services.
use super::cli::Services;
use anyhow::{bail, Result};
use std::path::Path;
pub async fn serve(_: Services, _: &Path) -> Result<()> {
    bail!("shared MCP server is missing")
}
pub async fn proxy(_: &Path) -> Result<()> {
    bail!("shared MCP proxy is missing")
}
