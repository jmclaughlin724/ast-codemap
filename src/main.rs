use std::{
    io::{self, Read, Write},
    process::ExitCode,
};

use anyhow::{Context, Result};
use clap::Parser;
use codemap::{
    cli::{Cli, Command},
    history, hooks, inventory,
    lang::Extractors,
    lsp, mcp,
    render::{self, Ctx},
    repo::{self, Repo},
    store::Store,
};
use serde::Serialize;

#[derive(Debug)]
struct CheckFailed;

impl std::fmt::Display for CheckFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "codemap check reported problems")
    }
}

impl std::error::Error for CheckFailed {}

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

fn run() -> Result<()> {
    let cli = Cli::parse();
    if cli.cursor.is_some()
        && matches!(
            cli.command,
            Command::Check { .. }
                | Command::Init { .. }
                | Command::Index { .. }
                | Command::Mcp
                | Command::Lsp
                | Command::Hook { .. }
        )
    {
        anyhow::bail!("--cursor requires a paged query");
    }
    if matches!(cli.command, Command::Mcp | Command::Lsp) {
        inventory::extractor_identity()?;
    }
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
    let mut repo = Repo::require(&start)?;
    repo.query_cursor = cli.cursor;
    let mut store = Store::open(&repo.db_path)?;
    let extractors = Extractors::new()?;
    let (index, history) = if let Command::Index { full: true } = cli.command {
        inventory::rebuild(&repo, &mut store, &extractors)?
    } else {
        let (index, _) = inventory::sync(&repo, &mut store, &extractors)?;
        let history = match cli.command {
            Command::Index { .. } | Command::Context { .. } | Command::Owners { .. } => {
                history::update(&repo, &mut store)?
            }
            _ => history::HistoryReport::default(),
        };
        (index, history)
    };
    let _snapshot = if matches!(cli.command, Command::Index { .. }) {
        None
    } else {
        Some(store.conn().unchecked_transaction()?)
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
                kind,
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
        Command::Check {
            stdin_json,
            proposals_file,
            findings_only,
            base,
            paths,
        } => {
            let proposed: Vec<hooks::policy::ProposedFileArg> =
                if let Some(proposal_path) = proposals_file {
                    let raw = std::fs::read_to_string(&proposal_path).with_context(|| {
                        format!("reading proposed edits from {}", proposal_path.display())
                    })?;
                    let edits: Vec<hooks::policy::ProposedFileArg> = serde_json::from_str(&raw)
                        .with_context(|| {
                            format!(
                                "parsing proposed edits JSON array from {}",
                                proposal_path.display()
                            )
                        })?;
                    if edits.is_empty() {
                        anyhow::bail!("--proposals-file requires a nonempty proposal");
                    }
                    edits
                } else if stdin_json {
                    let mut raw = String::new();
                    io::stdin()
                        .lock()
                        .read_to_string(&mut raw)
                        .context("reading proposed edits from stdin")?;
                    let edits: Vec<hooks::policy::ProposedFileArg> =
                        serde_json::from_str(&raw).context("parsing proposed edits JSON array")?;
                    if edits.is_empty() {
                        anyhow::bail!("--stdin-json requires a nonempty proposal");
                    }
                    edits
                } else {
                    Vec::new()
                };
            let report = hooks::policy::check_edits_report_filtered(
                &repo,
                &store,
                &extractors,
                proposed,
                &paths,
                base.as_deref(),
                findings_only,
            )?;
            emit(json, &report)?;
            if !report.ok {
                return Err(CheckFailed.into());
            }
            Ok(())
        }
        Command::Init { .. } | Command::Mcp | Command::Lsp | Command::Hook { .. } => Ok(()),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e)
            if e.downcast_ref::<io::Error>()
                .is_some_and(|io| io.kind() == io::ErrorKind::BrokenPipe) =>
        {
            ExitCode::SUCCESS
        }
        Err(e) if e.downcast_ref::<CheckFailed>().is_some() => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("codemap: {e:#}");
            ExitCode::FAILURE
        }
    }
}
