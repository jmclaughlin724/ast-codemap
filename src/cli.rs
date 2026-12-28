use std::path::PathBuf;

use clap::{
    Parser, Subcommand,
    builder::{PossibleValuesParser, TypedValueParser},
};
use strum::VariantNames;

use crate::{facts::SymbolKind, hooks};

#[derive(Parser)]
#[command(
    name = "codemap",
    version,
    about = "Repository code map: import graph, ranked skeletons, impact, ownership, co-change, project commands"
)]
pub struct Cli {
    #[arg(
        long,
        global = true,
        value_name = "PATH",
        help = "Any path inside the configured work tree to use (default: the current directory)"
    )]
    pub root: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        help = "Print JSON (the same schema as the MCP tools) instead of text"
    )]
    pub json: bool,
    #[arg(
        long,
        global = true,
        help = "Continue a map, context, symbols, impact, owners, diagnostics or project query using its next_cursor"
    )]
    pub cursor: Option<String>,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    #[command(
        about = "Create shared repository policy in `.codemap.toml` or use --local for private exploration"
    )]
    Init {
        #[arg(
            long,
            help = "Write `.codemap/config.toml` (gitignored) instead of `.codemap.toml`"
        )]
        local: bool,
    },
    #[command(about = "Bring the index and commit history up to date")]
    Index {
        #[arg(long, help = "Drop the index and rebuild it")]
        full: bool,
    },
    #[command(about = "Files ranked by importance with their declaration skeletons")]
    Map {
        #[arg(
            long,
            value_name = "PATH",
            help = "Center the ranking on these files or directories (filters returned files to focus)"
        )]
        focus: Vec<String>,
        #[arg(
            long,
            value_name = "N",
            help = "Maximum number of ranked files to return"
        )]
        limit: Option<usize>,
        #[arg(long, value_name = "N")]
        max_chars: Option<usize>,
    },
    #[command(about = "One file's imports, dependents, tests, owners, co-changes, and definitions")]
    Context {
        path: String,
        #[arg(long, value_name = "N")]
        max_chars: Option<usize>,
    },
    #[command(about = "Definitions whose name contains QUERY")]
    Symbols {
        query: String,
        #[arg(
            long,
            help = "Only definitions of this kind",
            value_parser = PossibleValuesParser::new(SymbolKind::VARIANTS)
                .try_map(|kind| kind.parse::<SymbolKind>()),
        )]
        kind: Option<SymbolKind>,
        #[arg(
            long,
            value_name = "PATH",
            help = "Only definitions in files under this directory (relative to the repository root)"
        )]
        path_prefix: Option<String>,
        #[arg(long, help = "Only exported / public definitions")]
        exported_only: bool,
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long, value_name = "N")]
        max_chars: Option<usize>,
    },
    #[command(
        about = "Files affected by a change, their tests, and reviewers (default: uncommitted changes)"
    )]
    Impact {
        #[arg(
            long,
            value_name = "REV",
            help = "Also include changes since the merge base with this revision"
        )]
        base: Option<String>,
        #[arg(
            help = "Files or directories to inspect. Directories select indexed descendants; skipped paths make impact incomplete."
        )]
        paths: Vec<String>,
        #[arg(long, value_name = "N")]
        max_chars: Option<usize>,
    },
    #[command(about = "Hotspots, CODEOWNERS and commit ownership, and logically coupled files")]
    Owners {
        path_prefix: Option<String>,
        #[arg(long, value_name = "N")]
        max_chars: Option<usize>,
    },
    #[command(about = "Import cycles, boundary violations, unresolved imports, CODEOWNERS errors")]
    Diagnostics {
        path_prefix: Option<String>,
        #[arg(long, value_name = "N")]
        max_chars: Option<usize>,
    },
    #[command(
        about = "Branch, changed files, languages, and manifests with scripts and entry points"
    )]
    Project {
        #[arg(long, value_name = "N")]
        max_chars: Option<usize>,
    },
    #[command(
        about = "Validate proposed edits or working-tree changes for structural, parse, cycle, boundary, duplicate, single-owner, re-export, glob-import, and indirect-import violations, plus pass-through wrappers in JS/TS files (emits LSP Diagnostics with --json)"
    )]
    Check {
        #[arg(
            long,
            help = "Read a JSON array of proposals with path and content fields. Use null to delete or an empty string for an empty file"
        )]
        stdin_json: bool,
        #[arg(
            long,
            value_name = "PATH",
            conflicts_with = "stdin_json",
            help = "Read a JSON array of proposals with path and content fields from a UTF-8 file instead of stdin"
        )]
        proposals_file: Option<PathBuf>,
        #[arg(long, help = "Omit advisory cohesion reviews from the summary output")]
        findings_only: bool,
        #[arg(
            long,
            value_name = "REV",
            help = "Compare the candidate work tree against an immutable git revision instead of only uncommitted changes"
        )]
        base: Option<String>,
        paths: Vec<String>,
    },
    #[command(about = "Serve the MCP tools over stdio")]
    Mcp,
    #[command(
        about = "Serve a file's import problems to editors as Language Server Protocol diagnostics over stdio"
    )]
    Lsp,
    #[command(about = "Handle an agent lifecycle hook event read from stdin")]
    Hook {
        #[arg(
            long,
            value_enum,
            default_value_t = hooks::HookAgent::Claude,
            help = "Agent harness wire format"
        )]
        agent: hooks::HookAgent,
        action: hooks::Action,
    },
}

#[cfg(test)]
mod tests {
    use std::{io::ErrorKind, path::Path};

    use anyhow::{Context, Result, bail};

    use super::Cli;

    #[test]
    fn docs_cli_reference_is_current() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/_generated/_cli.md");
        let mut cli = clap_markdown::help_markdown_custom::<Cli>(
            &clap_markdown::MarkdownOptions::new()
                .title("codemap CLI reference".to_string())
                .show_footer(false),
        )
        .replacen("# codemap CLI reference\n\n", "", 1)
        .replace("\n###### ", "\n### ")
        .replace("\n* ", "\n- ");
        while cli.contains("\n\n\n") {
            cli = cli.replace("\n\n\n", "\n\n");
        }
        let expected = format!("{}\n", cli.trim_end());
        let on_disk = match std::fs::read_to_string(&path) {
            Ok(text) => Some(text),
            Err(err) if err.kind() == ErrorKind::NotFound => None,
            Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
        };
        if on_disk.as_deref() != Some(expected.as_str()) {
            if std::env::var_os("CODEMAP_UPDATE_DOCS").is_some() {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&path, expected)?;
            } else {
                bail!(
                    "stale CLI reference doc {} (rerun with CODEMAP_UPDATE_DOCS=1)",
                    path.display()
                );
            }
        }
        Ok(())
    }
}
