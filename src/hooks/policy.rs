mod check_report;
mod context_notes;
mod divert;
mod edit_gate;
pub(super) mod target_router;

use std::{collections::HashMap, path::PathBuf};

use anyhow::Result;
use serde::Serialize;
use tower_lsp_server::gen_lsp_types::Diagnostic;

use crate::{
    analysis::findings::ProposedFinding, inventory::discovery::Scan, lang::Extractors,
    render::BatchContext, repo::Repo, store::Store,
};

use super::{HookAgent, write_intent::WriteIntent};

#[derive(Default)]
pub struct PreEditOutcome {
    pub deny_reason: Option<String>,
    pub context: Option<String>,
    pub diagnostics: Vec<Diagnostic>,
}

pub struct PostEditCall<'a> {
    pub agent: HookAgent,
    pub session_id: &'a str,
    pub context: &'a str,
    pub tool_id: &'a str,
    pub batch: bool,
}

pub struct PostEditOutcome {
    pub block_reason: Option<String>,
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct CheckReport {
    pub ok: bool,
    pub checked_paths: Vec<String>,
    pub summary: String,
    #[schemars(with = "Vec<serde_json::Map<String, serde_json::Value>>")]
    pub diagnostics: Vec<Diagnostic>,
}

impl std::fmt::Display for CheckReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "{}", self.summary)
    }
}

#[derive(Debug, serde::Deserialize, Serialize, schemars::JsonSchema)]
#[serde(untagged, deny_unknown_fields)]
pub enum ProposedFileArg {
    Write { path: String, content: String },
    Delete { path: String, content: () },
}

pub fn findings_to_lsp_diagnostics(
    repo: &Repo,
    findings: &[ProposedFinding],
    proposed_texts: &HashMap<String, String>,
) -> Result<Vec<Diagnostic>> {
    divert::findings_to_lsp_diagnostics(repo, findings, proposed_texts)
}

pub fn format_findings_summary(header: &str, findings: &[ProposedFinding]) -> String {
    divert::format_findings_summary(header, findings)
}

pub fn format_pre_edit_note_with_batch(
    repo: &Repo,
    store: &Store,
    batch: &BatchContext,
    rel: &str,
    history_only: bool,
) -> Result<Option<String>> {
    context_notes::format_pre_edit_note_with_batch(repo, store, batch, rel, history_only)
}

pub fn pre_edit_notes_batch(
    repo: &Repo,
    store: &mut Store,
    session_id: &str,
    files: &[PathBuf],
    readonly: bool,
) -> Result<Vec<String>> {
    context_notes::pre_edit_notes_batch(repo, store, session_id, files, readonly)
}

pub fn evaluate_invalid_config_pre_edit(message: &str, intent: &WriteIntent) -> PreEditOutcome {
    edit_gate::evaluate_invalid_config_pre_edit(message, intent)
}

pub fn evaluate_pre_edit(
    repo: &Repo,
    store: &mut Store,
    ex: &Extractors,
    session_id: &str,
    intent: &WriteIntent,
    readonly: bool,
) -> Result<PreEditOutcome> {
    edit_gate::evaluate_pre_edit(repo, store, ex, session_id, intent, readonly)
}

pub fn evaluate_post_edit(
    repo: &Repo,
    store: &mut Store,
    ex: &Extractors,
    intent: &WriteIntent,
    call: &PostEditCall<'_>,
    inspect_unnamed: bool,
) -> Result<PostEditOutcome> {
    edit_gate::evaluate_post_edit(repo, store, ex, intent, call, inspect_unnamed)
}

pub fn referenced_repo_files(repo: &Repo, store: &Store, prompt: &str) -> Result<Vec<PathBuf>> {
    context_notes::referenced_repo_files(repo, store, prompt)
}

pub fn evaluate_prompt_context(
    repo: &Repo,
    store: &mut Store,
    ex: &Extractors,
    session_id: &str,
    prompt: &str,
) -> Result<Option<String>> {
    context_notes::evaluate_prompt_context(repo, store, ex, session_id, prompt)
}

pub fn evaluate_subagent_start(
    repo: &Repo,
    store: &mut Store,
    ex: &Extractors,
    agent: HookAgent,
    agent_type: &str,
) -> Result<Option<String>> {
    context_notes::evaluate_subagent_start(repo, store, ex, agent, agent_type)
}

pub fn evaluate_non_write_pre_tool(
    repo: &Repo,
    store: &mut Store,
    ex: &Extractors,
    session_id: &str,
    tool_name: &str,
    tool_input: &serde_json::Value,
) -> Result<Option<String>> {
    context_notes::evaluate_non_write_pre_tool(repo, store, ex, session_id, tool_name, tool_input)
}

pub fn session_start_summary(
    repo: &Repo,
    store: &mut Store,
    ex: &Extractors,
    agent: HookAgent,
) -> Result<(String, Vec<String>)> {
    context_notes::session_start_summary(repo, store, ex, agent)
}

pub fn watch_paths_for_repo(repo: &Repo, scan: &Scan) -> Vec<String> {
    context_notes::watch_paths_for_repo(repo, scan)
}

pub fn check_edits_report(
    repo: &Repo,
    store: &Store,
    ex: &Extractors,
    proposed: Vec<ProposedFileArg>,
    paths: &[String],
    base: Option<&str>,
) -> Result<CheckReport> {
    check_report::check_edits_report(repo, store, ex, proposed, paths, base, false)
}

pub fn check_edits_report_filtered(
    repo: &Repo,
    store: &Store,
    ex: &Extractors,
    proposed: Vec<ProposedFileArg>,
    paths: &[String],
    base: Option<&str>,
    findings_only: bool,
) -> Result<CheckReport> {
    check_report::check_edits_report(repo, store, ex, proposed, paths, base, findings_only)
}

pub fn repo_watch_paths_for_cwd(cwd: &str, ex: &Extractors) -> Result<Vec<String>> {
    context_notes::repo_watch_paths_for_cwd(cwd, ex)
}
