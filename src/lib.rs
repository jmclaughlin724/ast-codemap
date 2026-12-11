//! ast-codemap (`codemap` CLI): a repository code map for AI coding agents and the command line.
//!
//! One binary serves four entry points that share these modules: the CLI, an MCP stdio
//! server (`codemap mcp`), a language server (`codemap lsp`), and hook handlers for Claude Code,
//! Codex and Antigravity (`codemap hook [--agent <agent>] <action>`).

pub mod cli;
pub mod generated;
pub mod graph;
pub mod history;
pub mod hooks;
pub mod inventory;
pub mod lsp;
pub mod mcp;
pub mod owners;
pub mod project;
pub mod render;
pub mod repo;
pub mod store;

/// Per-language extraction.
pub mod lang {
    pub mod js;
    pub mod sql;
    pub mod tags;
}

/// Cross-file resolution for languages whose imports are not resolved during extraction.
pub mod resolve {
    pub mod go;
    pub mod python;
    pub mod rust;
    pub mod sql;
}
