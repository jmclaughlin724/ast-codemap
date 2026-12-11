//! The `codemap` command line, shared by the binary and the generated CLI reference
//! (`docs/_generated/_cli.md`, written with clap-markdown from this definition).

use std::path::PathBuf;

use clap::{
    Parser, Subcommand,
    builder::{PossibleValuesParser, TypedValueParser},
};
use strum::VariantNames;

use crate::{hooks, inventory::SymbolKind};

#[derive(Parser)]
#[command(
    name = "codemap",
    version,
    about = "Repository code map: import graph, ranked skeletons, impact, ownership, co-change, project commands"
)]
pub struct Cli {
    /// Any path inside the git work tree to use (default: the current directory).
    #[arg(long, global = true, value_name = "PATH")]
    pub root: Option<PathBuf>,
    /// Print JSON (the same schema as the MCP tools) instead of text.
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Write `.codemap.toml` with every setting at its recommended value.
    Init {
        /// Write `.codemap/config.toml` (gitignored) instead of `.codemap.toml`.
        #[arg(long)]
        local: bool,
    },
    /// Bring the index and commit history up to date.
    Index {
        /// Drop the index and rebuild it.
        #[arg(long)]
        full: bool,
    },
    /// Files ranked by importance with their declaration skeletons.
    Map {
        /// Center the ranking on these files or directories (filters returned files to focus).
        #[arg(long, value_name = "PATH")]
        focus: Vec<String>,
        /// Maximum number of ranked files to return.
        #[arg(long, value_name = "N")]
        limit: Option<usize>,
        #[arg(long, value_name = "N")]
        max_chars: Option<usize>,
    },
    /// One file's imports, dependents, tests, owners, co-changes, and definitions.
    Context {
        path: String,
        #[arg(long, value_name = "N")]
        max_chars: Option<usize>,
    },
    /// Definitions whose name contains QUERY.
    Symbols {
        query: String,
        /// Only definitions of this kind.
        #[arg(
            long,
            value_parser = PossibleValuesParser::new(SymbolKind::VARIANTS)
                .try_map(|kind| kind.parse::<SymbolKind>()),
        )]
        kind: Option<SymbolKind>,
        /// Only definitions in files under this directory (relative to the repository root).
        #[arg(long, value_name = "PATH")]
        path_prefix: Option<String>,
        /// Only exported / public definitions.
        #[arg(long)]
        exported_only: bool,
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long, value_name = "N")]
        max_chars: Option<usize>,
    },
    /// Files affected by a change, their tests, and reviewers (default: uncommitted changes).
    Impact {
        /// Also include changes since the merge base with this revision.
        #[arg(long, value_name = "REV")]
        base: Option<String>,
        paths: Vec<String>,
        #[arg(long, value_name = "N")]
        max_chars: Option<usize>,
    },
    /// Hotspots, CODEOWNERS and commit ownership, and logically coupled files.
    Owners {
        path_prefix: Option<String>,
        #[arg(long, value_name = "N")]
        max_chars: Option<usize>,
    },
    /// Import cycles, boundary violations, unresolved imports, CODEOWNERS errors.
    Diagnostics {
        path_prefix: Option<String>,
        #[arg(long, value_name = "N")]
        max_chars: Option<usize>,
    },
    /// Branch, changed files, languages, and manifests with scripts and entry points.
    Project {
        #[arg(long, value_name = "N")]
        max_chars: Option<usize>,
    },
    /// Serve the MCP tools over stdio.
    Mcp,
    /// Serve a file's import problems to editors as Language Server Protocol diagnostics over stdio.
    Lsp,
    /// Handle an agent lifecycle hook event read from stdin.
    Hook {
        /// Agent harness wire format.
        #[arg(long, value_enum, default_value_t = hooks::HookAgent::Claude)]
        agent: hooks::HookAgent,
        action: hooks::Action,
    },
}
