//! `codemap` command line: queries print text (or `--json`), `mcp` serves MCP over stdio, and
//! `hook <action>` handles a Claude Code hook event on stdin.

use std::{
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

use anyhow::{Context, Result, anyhow};
use clap::{Parser, Subcommand};
use codemap::{
    history, hooks,
    inventory::{self, Extractors},
    mcp,
    render::{self, Ctx},
    repo::{self, Repo},
    store::Store,
};
use serde::Serialize;

#[derive(Parser)]
#[command(
    name = "codemap",
    version,
    about = "Repository code map: import graph, ranked skeletons, impact, ownership, co-change, project commands"
)]
struct Cli {
    /// Any path inside the git work tree to use (default: the current directory).
    #[arg(long, global = true, value_name = "PATH")]
    root: Option<PathBuf>,
    /// Print JSON (the same schema as the MCP tools) instead of text.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Write `.codemap.toml` with every setting at its recommended value.
    Init,
    /// Bring the index and commit history up to date.
    Index {
        /// Drop the index and rebuild it.
        #[arg(long)]
        full: bool,
    },
    /// Files ranked by importance with their declaration skeletons.
    Map {
        /// Center the ranking on these files or directories.
        #[arg(long, value_name = "PATH")]
        focus: Vec<String>,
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
        #[arg(long)]
        kind: Option<String>,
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
    /// Handle a Claude Code hook event read from stdin.
    Hook { action: hooks::Action },
}

#[derive(Serialize)]
struct IndexOutput {
    index: inventory::SyncReport,
    history: history::HistoryReport,
    database: String,
}

fn emit<T: Serialize + std::fmt::Display>(json: bool, value: &T) -> Result<()> {
    let mut out = io::stdout().lock();
    if json {
        serde_json::to_writer_pretty(&mut out, value).map_err(io::Error::from)?;
        writeln!(out)?;
    } else {
        write!(out, "{value}")?;
    }
    out.flush()?;
    Ok(())
}

impl std::fmt::Display for IndexOutput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(
            f,
            "{} files indexed ({} extracted, {} removed); {} commits added to history",
            self.index.files, self.index.extracted, self.index.removed, self.history.commits
        )?;
        for n in &self.index.notes {
            writeln!(f, "note: {n}")?;
        }
        writeln!(f, "index: {}", self.database)
    }
}

fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Mcp => return mcp::serve(),
        Command::Hook { action } => {
            return hooks::run(action, &mut io::stdin().lock(), &mut io::stdout().lock());
        }
        _ => {}
    }
    let start = match &cli.root {
        Some(r) => r.clone(),
        None => std::env::current_dir().context("reading the working directory")?,
    };
    if let Command::Init = cli.command {
        let path = repo::init(&start)?;
        println!("wrote {}", path.display());
        return Ok(());
    }
    let repo = Repo::discover(&start)?
        .ok_or_else(|| anyhow!("{} is not inside a git work tree", start.display()))?;
    let mut store = Store::open(&repo.db_path)?;
    let extractors = Extractors::new()?;
    if let Command::Index { full: true } = cli.command {
        inventory::reset(&mut store)?;
    }
    let index = inventory::sync(&repo, &mut store, &extractors)?;
    let needs_history = matches!(
        cli.command,
        Command::Index { .. } | Command::Context { .. } | Command::Owners { .. }
    );
    let history = if needs_history {
        history::update(&repo, &mut store)?
    } else {
        history::HistoryReport::default()
    };
    let ctx = Ctx {
        repo: &repo,
        store: &store,
    };
    let json = cli.json;
    match cli.command {
        Command::Index { .. } => emit(
            json,
            &IndexOutput {
                index,
                history,
                database: repo.db_path.display().to_string(),
            },
        ),
        Command::Map { focus, max_chars } => {
            emit(json, &render::repo_map(&ctx, &focus, max_chars)?)
        }
        Command::Context { path, max_chars } => {
            emit(json, &render::file_context(&ctx, &path, max_chars)?)
        }
        Command::Symbols {
            query,
            kind,
            limit,
            max_chars,
        } => emit(
            json,
            &render::symbol_search(&ctx, &query, kind.as_deref(), limit, max_chars)?,
        ),
        Command::Impact {
            base,
            paths,
            max_chars,
        } => emit(
            json,
            &render::impact(&ctx, &paths, base.as_deref(), max_chars)?,
        ),
        Command::Owners {
            path_prefix,
            max_chars,
        } => emit(
            json,
            &render::ownership(&ctx, path_prefix.as_deref(), max_chars)?,
        ),
        Command::Diagnostics {
            path_prefix,
            max_chars,
        } => emit(
            json,
            &render::diagnostics(&ctx, path_prefix.as_deref(), max_chars)?,
        ),
        Command::Project { max_chars } => emit(json, &render::project_info(&ctx, max_chars)?),
        Command::Init | Command::Mcp | Command::Hook { .. } => Ok(()),
    }
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        // A closed stdout (`codemap map | head`) ends the output, not the command.
        Err(e)
            if e.downcast_ref::<io::Error>()
                .is_some_and(|io| io.kind() == io::ErrorKind::BrokenPipe) =>
        {
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("codemap: {e:#}");
            ExitCode::FAILURE
        }
    }
}
