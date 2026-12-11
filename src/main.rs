//! `codemap` command line: queries print text (or `--json`), `mcp` serves MCP over stdio, `lsp`
//! serves Language Server Protocol diagnostics over stdio, and `hook <action>` handles an agent
//! lifecycle hook event on stdin.

use std::{
    io::{self, Write},
    process::ExitCode,
};

use anyhow::{Context, Result, anyhow};
use clap::Parser;
use codemap::{
    cli::{Cli, Command},
    history, hooks,
    inventory::{self, Extractors},
    lsp, mcp,
    render::{self, Ctx},
    repo::{self, Repo},
    store::Store,
};
use serde::Serialize;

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
    // First, so the identity names the binary this process started from, even if the file is
    // replaced while a long-running server runs (`inventory::extractor_identity`).
    inventory::extractor_identity()?;
    match cli.command {
        Command::Mcp => return mcp::serve(),
        Command::Lsp => return lsp::serve(),
        Command::Hook { agent, action } => {
            return hooks::run(
                agent,
                action,
                &mut io::stdin().lock(),
                &mut io::stdout().lock(),
            );
        }
        _ => {}
    }
    let start = match &cli.root {
        Some(r) => r.clone(),
        None => std::env::current_dir().context("reading the working directory")?,
    };
    if let Command::Init { local } = cli.command {
        let path = repo::init(&start, local)?;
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
    let (index, _) = inventory::sync(&repo, &mut store, &extractors)?;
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
        Command::Map {
            focus,
            limit,
            max_chars,
        } => emit(json, &render::repo_map(&ctx, &focus, limit, max_chars)?),
        Command::Context { path, max_chars } => {
            emit(json, &render::file_context(&ctx, &path, max_chars)?)
        }
        Command::Symbols {
            query,
            kind,
            path_prefix,
            exported_only,
            limit,
            max_chars,
        } => emit(
            json,
            &render::symbol_search(
                &ctx,
                &query,
                kind.as_deref(),
                path_prefix.as_deref(),
                exported_only,
                limit,
                max_chars,
            )?,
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
            &render::diagnostics(&ctx, None, path_prefix.as_deref(), max_chars)?,
        ),
        Command::Project { max_chars } => emit(json, &render::project_info(&ctx, max_chars)?),
        Command::Init { .. } | Command::Mcp | Command::Lsp | Command::Hook { .. } => Ok(()),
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
