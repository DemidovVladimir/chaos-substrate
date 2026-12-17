//! Wiring: the CLI, the MCP server, the dashboard, and the tool roster they
//! share.

mod backup;
pub mod cli;
pub mod dashboard;
pub mod mcp;
mod mcp_http;
pub mod tools;
