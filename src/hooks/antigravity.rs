use std::{
    collections::{BTreeSet, HashMap},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail};

use crate::{
    generated::antigravity_hooks::{
        AntigravityInjectStep, AntigravityInvokeSubagentArgs, AntigravityPostInvocationInput,
        AntigravityPostInvocationOutput, AntigravityPostToolUseInput, AntigravityPostToolUseOutput,
        AntigravityPreInvocationInput, AntigravityPreInvocationOutput,
        AntigravityPreToolUseDecision, AntigravityPreToolUseInput, AntigravityPreToolUseOutput,
        AntigravityRunCommandArgs, AntigravitySessionStartInput, AntigravitySessionStartOutput,
        AntigravitySystemMessage,
    },
    history,
    lang::Extractors,
    project,
    repo::{Config, Repo},
    store::{Store, get_meta},
};

use super::{
    Action, CONTEXT_LIMIT, Configured, HookAgent,
    antigravity_queue::{
        AntigravityPreInvocationState, WorkspaceResolution, antigravity_pre_invocation_file,
        drain_diagnostics, load_pre_invocation_state, queue_diagnostic, queue_hook_error,
        resolve_antigravity_workspace, save_pre_invocation_state,
    },
    bounded_text, clear_hook_seen, configured, is_config_file, parse,
    policy::{
        PostEditCall, evaluate_invalid_config_pre_edit, evaluate_post_edit, evaluate_pre_edit,
        evaluate_prompt_context, session_start_summary,
    },
    write_intent::{IntentProblem, WriteIntent, antigravity_write_intent},
};

fn allow_output() -> AntigravityPreToolUseOutput {
    AntigravityPreToolUseOutput {
        decision: Some(AntigravityPreToolUseDecision::Allow),
        overwrite: serde_json::Map::new(),
        permission_overrides: Vec::new(),
        reason: None,
    }
}

fn deny_output(reason: String) -> AntigravityPreToolUseOutput {
    AntigravityPreToolUseOutput {
        decision: Some(AntigravityPreToolUseDecision::Deny),
        overwrite: serde_json::Map::new(),
        permission_overrides: Vec::new(),
        reason: Some(bounded_text(&reason, CONTEXT_LIMIT)),
    }
}

fn format_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_missing_workspace_notice(
    missing_roots: &[PathBuf],
    active_cwd: Option<&Path>,
) -> Option<(String, String)> {
    if missing_roots.is_empty() {
        return None;
    }
    let listed = format_paths(missing_roots);
    let text = match active_cwd {
        Some(active) => format!(
            "codemap: workspace path(s) do not exist ({listed}); using active workspace {}",
            active.display()
        ),
        None => format!(
            "codemap: workspace path(s) do not exist ({listed}); no active workspace is available"
        ),
    };
    let hash = blake3::hash(text.as_bytes()).to_hex().to_string();
    Some((text, hash))
}

fn nearest_existing_dir(path: &Path) -> Result<Option<PathBuf>> {
    let mut cur = Some(path);
    while let Some(candidate) = cur {
        match std::fs::metadata(candidate) {
            Ok(meta) if meta.is_dir() => return Ok(Some(candidate.to_path_buf())),
            Ok(_) if candidate == path => {
                cur = candidate.parent();
            }
            Ok(_) => {
                bail!(
                    "ancestor {} of {} is not a directory",
                    candidate.display(),
                    path.display()
                );
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {
                cur = candidate.parent();
            }
            Err(err) => {
                return Err(err)
                    .with_context(|| format!("inspecting target path {}", candidate.display()));
            }
        }
    }
    Ok(None)
}

fn repo_config_stamp(repo_root: &Path) -> Result<Option<String>> {
    let Some(cfg) = Config::find_path(repo_root)? else {
        return Ok(None);
    };
    let meta = std::fs::metadata(&cfg)
        .with_context(|| format!("reading metadata of {}", cfg.display()))?;
    let mtime = meta
        .modified()
        .with_context(|| format!("reading modified time of {}", cfg.display()))?
        .duration_since(std::time::UNIX_EPOCH)
        .with_context(|| format!("computing modified timestamp of {}", cfg.display()))?
        .as_nanos();
    Ok(Some(format!("{}:{}:{mtime}", cfg.display(), meta.len())))
}

fn repo_head_stamp(repo: &Repo) -> Result<Option<String>> {
    let git = project::git_state(repo)?;
    Ok(Some(format!(
        "{}:{}",
        git.branch.unwrap_or_default(),
        git.head.unwrap_or_default()
    )))
}

fn antigravity_session_start(raw: &str, ex: &Extractors) -> Result<Option<String>> {
    let input: AntigravitySessionStartInput = parse(raw)?;
    match resolve_antigravity_workspace(&input.cwd, &input.workspace_paths)? {
        WorkspaceResolution::Empty => Ok(None),
        WorkspaceResolution::AllMissing { missing_roots } => {
            let Some((notice, notice_hash)) = format_missing_workspace_notice(&missing_roots, None)
            else {
                return Ok(None);
            };
            let state = AntigravityPreInvocationState {
                last_initial_num_steps: Some(0.0),
                last_head: None,
                last_config_stamp: None,
                last_session_briefing_injected: false,
                last_user_input_hash: None,
                last_invalid_config_hash: None,
                last_missing_workspace_hash: Some(notice_hash),
            };
            save_pre_invocation_state(
                input.artifact_directory_path.as_deref(),
                input.conversation_id.as_deref(),
                None,
                &state,
            )?;
            Ok(Some(bounded_text(&notice, CONTEXT_LIMIT)))
        }
        WorkspaceResolution::Active { cwd, missing_roots } => {
            let missing_notice = format_missing_workspace_notice(&missing_roots, Some(&cwd));
            let missing_hash = missing_notice.as_ref().map(|(_, h)| h.clone());
            Ok(match configured(&cwd)? {
                Configured::None => {
                    if let Some((notice, _)) = missing_notice {
                        let state = AntigravityPreInvocationState {
                            last_initial_num_steps: Some(0.0),
                            last_head: None,
                            last_config_stamp: None,
                            last_session_briefing_injected: false,
                            last_user_input_hash: None,
                            last_invalid_config_hash: None,
                            last_missing_workspace_hash: missing_hash,
                        };
                        save_pre_invocation_state(
                            input.artifact_directory_path.as_deref(),
                            input.conversation_id.as_deref(),
                            None,
                            &state,
                        )?;
                        Some(bounded_text(&notice, CONTEXT_LIMIT))
                    } else {
                        None
                    }
                }
                Configured::InvalidConfig { message, .. } => {
                    let mut parts = vec![format!("codemap configuration error: {message}")];
                    if let Some((notice, _)) = missing_notice {
                        parts.push(notice);
                    }
                    let text = bounded_text(&parts.join("\n"), CONTEXT_LIMIT);
                    let mut store = if antigravity_pre_invocation_file(
                        input.artifact_directory_path.as_deref(),
                    )
                    .is_some()
                    {
                        None
                    } else {
                        crate::repo::discover_writable_db(&cwd)?
                            .map(|db_path| Store::open(&db_path))
                            .transpose()?
                    };
                    let state = AntigravityPreInvocationState {
                        last_initial_num_steps: Some(0.0),
                        last_head: None,
                        last_config_stamp: None,
                        last_session_briefing_injected: true,
                        last_user_input_hash: None,
                        last_invalid_config_hash: Some(
                            blake3::hash(message.as_bytes()).to_hex().to_string(),
                        ),
                        last_missing_workspace_hash: missing_hash,
                    };
                    save_pre_invocation_state(
                        input.artifact_directory_path.as_deref(),
                        input.conversation_id.as_deref(),
                        store.as_mut(),
                        &state,
                    )?;
                    Some(text)
                }
                Configured::Repo(repo) => {
                    let mut store = Store::open(&repo.db_path)?;
                    let (mut text, _watch) =
                        session_start_summary(&repo, &mut store, ex, HookAgent::Antigravity)?;
                    if get_meta(store.conn(), "history_head")?.is_some()
                        && let Err(e) = history::update(&repo, &mut store)
                    {
                        text.push_str(&format!(
                            "\ncodemap could not update the commit history: {e:#}"
                        ));
                    }
                    if let Some((notice, _)) = missing_notice {
                        text.push('\n');
                        text.push_str(&notice);
                    }
                    let state = AntigravityPreInvocationState {
                        last_initial_num_steps: Some(0.0),
                        last_head: repo_head_stamp(&repo)?,
                        last_config_stamp: repo_config_stamp(&repo.root)?,
                        last_session_briefing_injected: true,
                        last_user_input_hash: None,
                        last_invalid_config_hash: None,
                        last_missing_workspace_hash: missing_hash,
                    };
                    save_pre_invocation_state(
                        input.artifact_directory_path.as_deref(),
                        input.conversation_id.as_deref(),
                        Some(&mut store),
                        &state,
                    )?;
                    Some(bounded_text(&text, CONTEXT_LIMIT))
                }
            })
        }
    }
}

fn antigravity_pre_invocation(raw: &str, ex: &Extractors) -> Result<Option<String>> {
    let input: AntigravityPreInvocationInput = parse(raw)?;
    let resolution = resolve_antigravity_workspace(&input.cwd, &input.workspace_paths)?;
    let queued = drain_diagnostics(
        resolution.active_cwd(),
        &input.workspace_paths,
        input.artifact_directory_path.as_deref(),
        input.conversation_id.as_deref(),
    )?;
    if input.invocation_num != 0.0 {
        return Ok(queued);
    }
    let mut parts = Vec::new();
    if let Some(q) = queued {
        parts.push(q);
    }
    match resolution {
        WorkspaceResolution::Empty => {}
        WorkspaceResolution::AllMissing { missing_roots } => {
            let mut state = load_pre_invocation_state(
                input.artifact_directory_path.as_deref(),
                input.conversation_id.as_deref(),
                None,
            )?;
            let compacted = state
                .last_initial_num_steps
                .is_some_and(|prev| input.initial_num_steps < prev);
            if let Some((notice, notice_hash)) =
                format_missing_workspace_notice(&missing_roots, None)
            {
                if compacted
                    || state.last_missing_workspace_hash.as_deref() != Some(notice_hash.as_str())
                {
                    parts.push(notice);
                }
                state.last_missing_workspace_hash = Some(notice_hash);
            }
            state.last_initial_num_steps = Some(input.initial_num_steps);
            save_pre_invocation_state(
                input.artifact_directory_path.as_deref(),
                input.conversation_id.as_deref(),
                None,
                &state,
            )?;
        }
        WorkspaceResolution::Active { cwd, missing_roots } => {
            let missing_notice = format_missing_workspace_notice(&missing_roots, Some(&cwd));
            match configured(&cwd)? {
                Configured::None => {
                    if missing_notice.is_some()
                        || antigravity_pre_invocation_file(input.artifact_directory_path.as_deref())
                            .is_some()
                    {
                        let mut state = load_pre_invocation_state(
                            input.artifact_directory_path.as_deref(),
                            input.conversation_id.as_deref(),
                            None,
                        )?;
                        let compacted = state
                            .last_initial_num_steps
                            .is_some_and(|prev| input.initial_num_steps < prev);
                        let should_save =
                            missing_notice.is_some() || state.last_missing_workspace_hash.is_some();
                        if let Some((notice, notice_hash)) = missing_notice {
                            if compacted
                                || state.last_missing_workspace_hash.as_deref()
                                    != Some(notice_hash.as_str())
                            {
                                parts.push(notice);
                            }
                            state.last_missing_workspace_hash = Some(notice_hash);
                        } else {
                            state.last_missing_workspace_hash = None;
                        }
                        if should_save {
                            state.last_initial_num_steps = Some(input.initial_num_steps);
                            save_pre_invocation_state(
                                input.artifact_directory_path.as_deref(),
                                input.conversation_id.as_deref(),
                                None,
                                &state,
                            )?;
                        }
                    }
                }
                Configured::InvalidConfig { message, .. } => {
                    let mut store = if antigravity_pre_invocation_file(
                        input.artifact_directory_path.as_deref(),
                    )
                    .is_some()
                    {
                        None
                    } else {
                        crate::repo::discover_writable_db(&cwd)?
                            .map(|db_path| Store::open(&db_path))
                            .transpose()?
                    };
                    let mut state = load_pre_invocation_state(
                        input.artifact_directory_path.as_deref(),
                        input.conversation_id.as_deref(),
                        store.as_ref(),
                    )?;
                    let err_hash = blake3::hash(message.as_bytes()).to_hex().to_string();
                    let compacted = state
                        .last_initial_num_steps
                        .is_some_and(|prev| input.initial_num_steps < prev);
                    if compacted
                        || state.last_invalid_config_hash.as_deref() != Some(err_hash.as_str())
                    {
                        parts.push(bounded_text(
                            &format!("codemap configuration error: {message}"),
                            CONTEXT_LIMIT,
                        ));
                    }
                    if let Some((notice, notice_hash)) = missing_notice {
                        if compacted
                            || state.last_missing_workspace_hash.as_deref()
                                != Some(notice_hash.as_str())
                        {
                            parts.push(notice);
                        }
                        state.last_missing_workspace_hash = Some(notice_hash);
                    } else {
                        state.last_missing_workspace_hash = None;
                    }
                    state.last_initial_num_steps = Some(input.initial_num_steps);
                    state.last_invalid_config_hash = Some(err_hash);
                    save_pre_invocation_state(
                        input.artifact_directory_path.as_deref(),
                        input.conversation_id.as_deref(),
                        store.as_mut(),
                        &state,
                    )?;
                }
                Configured::Repo(repo) => {
                    let mut store = Store::open(&repo.db_path)?;
                    let mut state = load_pre_invocation_state(
                        input.artifact_directory_path.as_deref(),
                        input.conversation_id.as_deref(),
                        Some(&store),
                    )?;
                    let head_stamp = repo_head_stamp(&repo)?;
                    let cfg_stamp = repo_config_stamp(&repo.root)?;
                    let compacted = state
                        .last_initial_num_steps
                        .is_some_and(|prev| input.initial_num_steps < prev);
                    let session_id = input
                        .conversation_id
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("default");
                    if compacted {
                        clear_hook_seen(&mut store, session_id)?;
                    }
                    let state_changed = !state.last_session_briefing_injected
                        || compacted
                        || state.last_head != head_stamp
                        || state.last_config_stamp != cfg_stamp;
                    if state_changed {
                        let (summary, _watch) =
                            session_start_summary(&repo, &mut store, ex, HookAgent::Antigravity)?;
                        parts.push(summary);
                        state.last_session_briefing_injected = true;
                        state.last_head = head_stamp;
                        state.last_config_stamp = cfg_stamp;
                    }
                    if let Some((notice, notice_hash)) = missing_notice {
                        if compacted
                            || state.last_missing_workspace_hash.as_deref()
                                != Some(notice_hash.as_str())
                        {
                            parts.push(notice);
                        }
                        state.last_missing_workspace_hash = Some(notice_hash);
                    } else {
                        state.last_missing_workspace_hash = None;
                    }
                    state.last_invalid_config_hash = None;
                    state.last_initial_num_steps = Some(input.initial_num_steps);
                    if let Some(prompt) = input.last_user_input.as_deref().filter(|s| !s.is_empty())
                    {
                        let prompt_hash = blake3::hash(prompt.as_bytes()).to_hex().to_string();
                        if compacted
                            || state.last_user_input_hash.as_deref() != Some(prompt_hash.as_str())
                        {
                            if let Some(prompt_ctx) =
                                evaluate_prompt_context(&repo, &mut store, ex, session_id, prompt)?
                            {
                                parts.push(prompt_ctx);
                            }
                            state.last_user_input_hash = Some(prompt_hash);
                        }
                    }
                    save_pre_invocation_state(
                        input.artifact_directory_path.as_deref(),
                        input.conversation_id.as_deref(),
                        Some(&mut store),
                        &state,
                    )?;
                }
            }
        }
    }
    if parts.is_empty() {
        return Ok(None);
    }
    Ok(Some(bounded_text(&parts.join("\n"), CONTEXT_LIMIT)))
}

#[derive(Clone, Copy)]
enum TargetBucketKey {
    Repo(usize),
    Invalid(usize),
    None,
}

struct TargetGroups {
    dir_cache: HashMap<PathBuf, TargetBucketKey>,
    repo_index: HashMap<PathBuf, usize>,
    invalid_index: HashMap<PathBuf, usize>,
    repos: Vec<(Box<Repo>, WriteIntent)>,
    invalids: Vec<(PathBuf, String, WriteIntent)>,
    unconfigured_proposed: Vec<(PathBuf, String)>,
}

impl TargetGroups {
    fn new() -> Self {
        Self {
            dir_cache: HashMap::new(),
            repo_index: HashMap::new(),
            invalid_index: HashMap::new(),
            repos: Vec::new(),
            invalids: Vec::new(),
            unconfigured_proposed: Vec::new(),
        }
    }

    fn classify_dir(&mut self, dir: &Path) -> Result<TargetBucketKey> {
        if let Some(&cached) = self.dir_cache.get(dir) {
            return Ok(cached);
        }
        let key = match configured(dir)? {
            Configured::None => TargetBucketKey::None,
            Configured::InvalidConfig { config, message } => {
                let dedup = config.unwrap_or_else(|| dir.to_path_buf());
                let idx = if let Some(&existing) = self.invalid_index.get(&dedup) {
                    existing
                } else {
                    let idx = self.invalids.len();
                    self.invalids
                        .push((dir.to_path_buf(), message, WriteIntent::default()));
                    self.invalid_index.insert(dedup, idx);
                    idx
                };
                TargetBucketKey::Invalid(idx)
            }
            Configured::Repo(repo) => {
                let idx = if let Some(&existing) = self.repo_index.get(&repo.root) {
                    existing
                } else {
                    let idx = self.repos.len();
                    self.repo_index.insert(repo.root.clone(), idx);
                    self.repos.push((repo, WriteIntent::default()));
                    idx
                };
                TargetBucketKey::Repo(idx)
            }
        };
        self.dir_cache.insert(dir.to_path_buf(), key);
        Ok(key)
    }

    fn classify_target(&mut self, path: &Path) -> Result<TargetBucketKey> {
        let Some(dir) = nearest_existing_dir(path)? else {
            return Ok(TargetBucketKey::None);
        };
        self.classify_dir(&dir)
    }
}

fn evaluate_configured_pre_edit(
    dir: &Path,
    intent: &WriteIntent,
    ex: &Extractors,
    session_id: &str,
    artifact_dir: Option<&str>,
    conversation_id: Option<&str>,
) -> Result<AntigravityPreToolUseOutput> {
    match configured(dir)? {
        Configured::None => {
            for (file, text) in &intent.proposed_contents {
                if is_config_file(file)
                    && let Err(e) = Config::parse(file, text)
                {
                    return Ok(deny_output(format!(
                        "codemap: proposed {} is invalid: {e:#}",
                        file.display()
                    )));
                }
            }
            Ok(allow_output())
        }
        Configured::InvalidConfig { message, .. } => {
            let outcome = evaluate_invalid_config_pre_edit(&message, intent);
            Ok(match outcome.deny_reason {
                Some(reason) => deny_output(reason),
                None => allow_output(),
            })
        }
        Configured::Repo(repo) => {
            let mut store = Store::open(&repo.db_path)?;
            let outcome = evaluate_pre_edit(&repo, &mut store, ex, session_id, intent, false)?;
            if let Some(reason) = outcome.deny_reason {
                let full_reason = match outcome.context {
                    Some(divert) => format!("{reason}\n{divert}"),
                    None => reason,
                };
                return Ok(deny_output(full_reason));
            }
            if let Some(note) = outcome.context {
                queue_diagnostic(
                    artifact_dir,
                    conversation_id,
                    Some(&repo.root),
                    Some(&mut store),
                    &note,
                )?;
            }
            Ok(allow_output())
        }
    }
}

fn antigravity_pre_edit(raw: &str, ex: &Extractors) -> Result<AntigravityPreToolUseOutput> {
    let input: AntigravityPreToolUseInput = parse(raw)?;
    let resolution = resolve_antigravity_workspace(&input.cwd, &input.workspace_paths)?;
    if matches!(resolution, WorkspaceResolution::Empty) {
        return Ok(deny_output(
            "codemap: Antigravity PreToolUse input is missing cwd/workspacePaths".to_string(),
        ));
    }
    if input.tool_call.name == "invoke_subagent" {
        let decoded: AntigravityInvokeSubagentArgs =
            serde_json::from_value(serde_json::Value::Object(input.tool_call.args))
                .context("parsing invoke_subagent tool arguments")?;
        if decoded.subagents.is_empty()
            || decoded.subagents.iter().any(|agent| {
                agent.type_name.trim().is_empty()
                    || agent.role.trim().is_empty()
                    || agent.prompt.trim().is_empty()
            })
        {
            return Ok(deny_output(
                "codemap: invoke_subagent requires nonempty Subagents with TypeName, Role and Prompt".to_string(),
            ));
        }
        let Some(active_cwd) = resolution.active_cwd() else {
            return Ok(allow_output());
        };
        return match configured(active_cwd)? {
            Configured::None => Ok(allow_output()),
            Configured::InvalidConfig { message, .. } => Ok(deny_output(format!(
                "codemap: .codemap.toml is invalid ({message}); fix the configuration file before invoking subagents"
            ))),
            Configured::Repo(repo) => {
                let mut store = Store::open(&repo.db_path)?;
                let prompt = decoded
                    .subagents
                    .iter()
                    .flat_map(|agent| [agent.role.as_str(), agent.prompt.as_str()])
                    .collect::<Vec<_>>()
                    .join("\n");
                let session_id = input
                    .conversation_id
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("default");
                if let Some(note) =
                    evaluate_prompt_context(&repo, &mut store, ex, session_id, &prompt)?
                {
                    queue_diagnostic(
                        input.artifact_directory_path.as_deref(),
                        input.conversation_id.as_deref(),
                        Some(&repo.root),
                        Some(&mut store),
                        &note,
                    )?;
                }
                Ok(allow_output())
            }
        };
    }
    if let WorkspaceResolution::AllMissing { missing_roots } = &resolution
        && input.tool_call.name == "run_command"
    {
        if input.tool_call.args.is_empty() {
            bail!("Antigravity run_command hook payload has empty args");
        }
        let _decoded: AntigravityRunCommandArgs =
            serde_json::from_value(serde_json::Value::Object(input.tool_call.args.clone()))?;
        return Ok(deny_output(format!(
            "codemap: cannot validate run_command because workspace directory does not exist ({})",
            format_paths(missing_roots)
        )));
    }
    let cwd_for_intent = match resolution.active_cwd() {
        Some(dir) => dir
            .to_str()
            .ok_or_else(|| anyhow!("workspace path {} is not valid UTF-8", dir.display()))?,
        None => "",
    };
    let intent = antigravity_write_intent(cwd_for_intent, &input.tool_call, true)?;
    if let WorkspaceResolution::AllMissing { missing_roots } = &resolution {
        let relative_target = intent
            .targets
            .iter()
            .chain(intent.removed_paths.iter())
            .chain(intent.proposed_contents.iter().map(|(p, _)| p))
            .find(|p| !p.is_absolute());
        if let Some(rel) = relative_target {
            return Ok(deny_output(format!(
                "codemap: cannot validate relative path {} because workspace directory does not exist ({})",
                rel.display(),
                format_paths(missing_roots)
            )));
        }
    }
    let session_id = input
        .conversation_id
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("default");
    let has_any_path = !intent.targets.is_empty()
        || !intent.removed_paths.is_empty()
        || !intent.proposed_contents.is_empty();
    if !has_any_path {
        if let Some(active_cwd) = resolution.active_cwd() {
            return evaluate_configured_pre_edit(
                active_cwd,
                &intent,
                ex,
                session_id,
                input.artifact_directory_path.as_deref(),
                input.conversation_id.as_deref(),
            );
        }
        if !intent.problems.is_empty() {
            let detail = intent
                .problems
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ");
            return Ok(deny_output(format!("codemap: {detail}")));
        }
        return Ok(allow_output());
    }
    let mut groups = TargetGroups::new();
    let direct_file = intent.direct_file.clone();
    for path in &intent.targets {
        match groups.classify_target(path)? {
            TargetBucketKey::Repo(idx) => {
                let bucket = &mut groups.repos[idx].1;
                if direct_file.as_ref() == Some(path) {
                    bucket.direct_file = Some(path.clone());
                }
                bucket.targets.push(path.clone());
            }
            TargetBucketKey::Invalid(idx) => {
                let bucket = &mut groups.invalids[idx].2;
                if direct_file.as_ref() == Some(path) {
                    bucket.direct_file = Some(path.clone());
                }
                bucket.targets.push(path.clone());
            }
            TargetBucketKey::None => {}
        }
    }
    for path in &intent.removed_paths {
        match groups.classify_target(path)? {
            TargetBucketKey::Repo(idx) => {
                groups.repos[idx].1.removed_paths.push(path.clone());
            }
            TargetBucketKey::Invalid(idx) => {
                groups.invalids[idx].2.removed_paths.push(path.clone());
            }
            TargetBucketKey::None => {}
        }
    }
    for (path, text) in &intent.proposed_contents {
        match groups.classify_target(path)? {
            TargetBucketKey::Repo(idx) => {
                groups.repos[idx]
                    .1
                    .proposed_contents
                    .push((path.clone(), text.clone()));
            }
            TargetBucketKey::Invalid(idx) => {
                groups.invalids[idx]
                    .2
                    .proposed_contents
                    .push((path.clone(), text.clone()));
            }
            TargetBucketKey::None => {
                groups
                    .unconfigured_proposed
                    .push((path.clone(), text.clone()));
            }
        }
    }
    for problem in &intent.problems {
        match problem {
            IntentProblem::InvalidEdit { path, .. } => match groups.classify_target(path)? {
                TargetBucketKey::Repo(idx) => groups.repos[idx].1.problems.push(problem.clone()),
                TargetBucketKey::Invalid(idx) => {
                    groups.invalids[idx].2.problems.push(problem.clone());
                }
                TargetBucketKey::None => {}
            },
            IntentProblem::Shell(_) => {
                for (_, bucket) in &mut groups.repos {
                    bucket.problems.push(problem.clone());
                }
                for (_, _, bucket) in &mut groups.invalids {
                    bucket.problems.push(problem.clone());
                }
            }
        }
    }
    for (_, message, bucket) in &groups.invalids {
        let outcome = evaluate_invalid_config_pre_edit(message, bucket);
        if let Some(reason) = outcome.deny_reason {
            return Ok(deny_output(reason));
        }
    }
    for (repo, bucket) in &groups.repos {
        let mut store = Store::open(&repo.db_path)?;
        let outcome = evaluate_pre_edit(repo, &mut store, ex, session_id, bucket, false)?;
        if let Some(reason) = outcome.deny_reason {
            let full_reason = match outcome.context {
                Some(divert) => format!("{reason}\n{divert}"),
                None => reason,
            };
            return Ok(deny_output(full_reason));
        }
        if let Some(note) = outcome.context {
            queue_diagnostic(
                input.artifact_directory_path.as_deref(),
                input.conversation_id.as_deref(),
                Some(&repo.root),
                Some(&mut store),
                &note,
            )?;
        }
    }
    for (file, text) in &groups.unconfigured_proposed {
        if is_config_file(file)
            && let Err(e) = Config::parse(file, text)
        {
            return Ok(deny_output(format!(
                "codemap: proposed {} is invalid: {e:#}",
                file.display()
            )));
        }
    }
    if groups.repos.is_empty()
        && groups.invalids.is_empty()
        && !intent.problems.is_empty()
        && let Some(active_cwd) = resolution.active_cwd()
    {
        return evaluate_configured_pre_edit(
            active_cwd,
            &intent,
            ex,
            session_id,
            input.artifact_directory_path.as_deref(),
            input.conversation_id.as_deref(),
        );
    }
    Ok(allow_output())
}

fn antigravity_post_edit(raw: &str, ex: &Extractors) -> Result<Option<String>> {
    let input: AntigravityPostToolUseInput = parse(raw)?;
    let resolution = resolve_antigravity_workspace(&input.cwd, &input.workspace_paths)?;
    if matches!(resolution, WorkspaceResolution::Empty) {
        return Ok(None);
    }
    if matches!(resolution, WorkspaceResolution::AllMissing { .. })
        && input.tool_call.name == "run_command"
    {
        return Ok(None);
    }
    let cwd_for_intent = match resolution.active_cwd() {
        Some(dir) => dir
            .to_str()
            .ok_or_else(|| anyhow!("workspace path {} is not valid UTF-8", dir.display()))?,
        None => "",
    };
    let intent = antigravity_write_intent(cwd_for_intent, &input.tool_call, false)?;
    let mut groups = TargetGroups::new();
    for path in &intent.targets {
        if resolution.active_cwd().is_none() && !path.is_absolute() {
            continue;
        }
        match groups.classify_target(path)? {
            TargetBucketKey::Repo(idx) => {
                groups.repos[idx].1.targets.push(path.clone());
            }
            TargetBucketKey::Invalid(idx) => {
                groups.invalids[idx].2.targets.push(path.clone());
            }
            TargetBucketKey::None => {}
        }
    }
    for (path, text) in &intent.proposed_contents {
        if let TargetBucketKey::Repo(idx) = groups.classify_target(path)? {
            groups.repos[idx]
                .1
                .proposed_contents
                .push((path.clone(), text.clone()));
        }
    }
    if intent.direct_file.is_none()
        && let Some(active_cwd) = resolution.active_cwd()
    {
        groups.classify_dir(active_cwd)?;
    }
    let mut messages = Vec::new();
    let mut seen_messages = BTreeSet::new();
    for (dir, message, _) in &groups.invalids {
        let text = bounded_text(
            &format!("codemap configuration error: {message}"),
            CONTEXT_LIMIT,
        );
        let mut store = if input
            .artifact_directory_path
            .as_deref()
            .is_some_and(|s| !s.is_empty())
        {
            None
        } else {
            crate::repo::discover_writable_db(dir)?
                .map(|db_path| Store::open(&db_path))
                .transpose()?
        };
        queue_diagnostic(
            input.artifact_directory_path.as_deref(),
            input.conversation_id.as_deref(),
            Some(dir),
            store.as_mut(),
            &text,
        )?;
        if seen_messages.insert(text.clone()) {
            messages.push(text);
        }
    }
    for (repo, bucket) in &groups.repos {
        let mut store = Store::open(&repo.db_path)?;
        let session_id = input.conversation_id.as_deref().unwrap_or("");
        let outcome = evaluate_post_edit(
            repo,
            &mut store,
            ex,
            bucket,
            &PostEditCall {
                agent: HookAgent::Antigravity,
                session_id,
                context: session_id,
                tool_id: &input.tool_call.id,
                batch: false,
            },
            !intent.read_only && intent.direct_file.is_none(),
        )?;
        if let Some(text) = outcome.block_reason {
            queue_diagnostic(
                input.artifact_directory_path.as_deref(),
                input.conversation_id.as_deref(),
                Some(&repo.root),
                Some(&mut store),
                &text,
            )?;
            if seen_messages.insert(text.clone()) {
                messages.push(text);
            }
        }
    }
    if messages.is_empty() {
        return Ok(None);
    }
    Ok(Some(bounded_text(&messages.join("\n"), CONTEXT_LIMIT)))
}

fn antigravity_post_invocation(raw: &str) -> Result<Option<String>> {
    let input: AntigravityPostInvocationInput = parse(raw)?;
    let resolution = resolve_antigravity_workspace(&input.cwd, &input.workspace_paths)?;
    drain_diagnostics(
        resolution.active_cwd(),
        &input.workspace_paths,
        input.artifact_directory_path.as_deref(),
        input.conversation_id.as_deref(),
    )
}

pub(crate) fn run(
    action: Action,
    raw: Result<&str>,
    ex: &Extractors,
    stdout: &mut impl Write,
) -> Result<()> {
    match action {
        Action::SessionStart => {
            let text = raw
                .and_then(|r| antigravity_session_start(r, ex))
                .unwrap_or_else(|e| Some(format!("codemap hook failed: {e:#}")));
            let output = AntigravitySessionStartOutput {
                inject_steps: text
                    .into_iter()
                    .map(|system_message| {
                        AntigravityInjectStep::SystemMessage(AntigravitySystemMessage {
                            metadata: serde_json::Map::new(),
                            system_message,
                        })
                    })
                    .collect(),
            };
            serde_json::to_writer(&mut *stdout, &output)?;
        }
        Action::PreInvocation => {
            let text = raw
                .and_then(|r| antigravity_pre_invocation(r, ex))
                .unwrap_or_else(|e| Some(format!("codemap hook failed: {e:#}")));
            let output = AntigravityPreInvocationOutput {
                inject_steps: text
                    .into_iter()
                    .map(|system_message| {
                        AntigravityInjectStep::SystemMessage(AntigravitySystemMessage {
                            metadata: serde_json::Map::new(),
                            system_message,
                        })
                    })
                    .collect(),
                termination_behavior: None,
            };
            serde_json::to_writer(&mut *stdout, &output)?;
        }
        Action::PreEdit => {
            let raw_ok = raw.as_ref().ok().copied();
            let output = match raw.and_then(|r| antigravity_pre_edit(r, ex)) {
                Ok(out) => out,
                Err(e) => {
                    let msg = format!("codemap hook failed: {e:#}");
                    writeln!(std::io::stderr(), "{msg}")?;
                    if let Err(q_err) = queue_hook_error(raw_ok, &msg) {
                        writeln!(
                            std::io::stderr(),
                            "codemap could not queue pre-edit error: {q_err:#}"
                        )?;
                    }
                    deny_output(msg)
                }
            };
            serde_json::to_writer(&mut *stdout, &output)?;
        }
        Action::PostEdit => {
            let raw_ok = raw.as_ref().ok().copied();
            match raw.and_then(|r| antigravity_post_edit(r, ex)) {
                Ok(None) => {}
                Ok(Some(text)) => writeln!(std::io::stderr(), "{text}")?,
                Err(e) => {
                    let msg = format!("codemap hook failed: {e:#}");
                    writeln!(std::io::stderr(), "{msg}")?;
                    if let Err(q_err) = queue_hook_error(raw_ok, &msg) {
                        writeln!(
                            std::io::stderr(),
                            "codemap could not queue post-edit error: {q_err:#}"
                        )?;
                    }
                }
            }
            let output = AntigravityPostToolUseOutput {
                overwrite_result: None,
            };
            serde_json::to_writer(&mut *stdout, &output)?;
        }
        Action::PostInvocation => {
            let text = raw
                .and_then(antigravity_post_invocation)
                .unwrap_or_else(|e| Some(format!("codemap hook failed: {e:#}")));
            let output = AntigravityPostInvocationOutput {
                inject_steps: text
                    .into_iter()
                    .map(|system_message| {
                        AntigravityInjectStep::SystemMessage(AntigravitySystemMessage {
                            metadata: serde_json::Map::new(),
                            system_message,
                        })
                    })
                    .collect(),
                termination_behavior: None,
            };
            serde_json::to_writer(&mut *stdout, &output)?;
        }
        Action::History
        | Action::UserPromptSubmit
        | Action::SubagentStart
        | Action::PreSkillShellCommand
        | Action::PostToolUseFailure
        | Action::PostToolBatch
        | Action::PreCompact
        | Action::PostCompact
        | Action::CwdChanged
        | Action::DirectoryAdded
        | Action::FileChanged
        | Action::SessionEnd => {
            let msg = format!(
                "codemap hook --agent antigravity handles session-start, pre-invocation, pre-edit, post-edit and post-invocation, not {action:?}"
            );
            writeln!(std::io::stderr(), "{msg}")?;
            let output = AntigravityPostToolUseOutput {
                overwrite_result: None,
            };
            serde_json::to_writer(&mut *stdout, &output)?;
        }
    }
    stdout.flush()?;
    Ok(())
}
