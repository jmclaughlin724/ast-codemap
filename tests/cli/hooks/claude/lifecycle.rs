use crate::support::Fixture;
use crate::support::IndexOutput;
use crate::support::codemap_bin;
use crate::support::hook_input::claude_session_start;
use crate::support::typescript;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codemap::generated::claude_code_hooks::CwdChangedHookInput;
use codemap::generated::claude_code_hooks::CwdChangedHookInputHookEventName;
use codemap::generated::claude_code_hooks::ExitReason;
use codemap::generated::claude_code_hooks::FileChangedHookInput;
use codemap::generated::claude_code_hooks::FileChangedHookInputEvent;
use codemap::generated::claude_code_hooks::FileChangedHookInputHookEventName;
use codemap::generated::claude_code_hooks::SessionEndHookInput;
use codemap::generated::claude_code_hooks::SessionEndHookInputHookEventName;
use codemap::generated::claude_code_hooks::SessionStartHookSpecificOutputHookEventName;
use codemap::generated::claude_code_hooks::SyncHookJsonOutput;
use codemap::generated::claude_code_hooks::SyncHookJsonOutputHookSpecificOutput;
use std::io::Write;
use std::process::Command;
use std::process::Stdio;
use tempfile::TempDir;

#[test]
fn concurrent_session_start_hooks_share_a_new_index() -> Result<()> {
    for _ in 0..20 {
        let f = typescript()?;
        let input = serde_json::to_string(&claude_session_start(&f.root()?, "s1"))?;
        let mut children = Vec::new();
        for action in ["session-start", "history"] {
            let mut child = f
                .isolate(&mut Command::new(codemap_bin()))
                .args(["hook", action])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            child
                .stdin
                .take()
                .ok_or_else(|| anyhow!("missing stdin"))?
                .write_all(input.as_bytes())?;
            children.push(child);
        }
        let mut outputs = Vec::new();
        for child in children {
            let out = child.wait_with_output()?;
            if !out.status.success() {
                bail!("{}", String::from_utf8_lossy(&out.stderr));
            }
            outputs.push(out.stdout);
        }
        let briefing: SyncHookJsonOutput = serde_json::from_slice(
            outputs
                .first()
                .ok_or_else(|| anyhow!("no session-start output"))?,
        )?;
        let Some(SyncHookJsonOutputHookSpecificOutput::SessionStartHookSpecificOutput(s)) =
            briefing.hook_specific_output
        else {
            bail!("expected SessionStartHookSpecificOutput, got {briefing:?}");
        };
        let context = s.additional_context.unwrap_or_default();
        if !context.contains("codemap indexed 8 source files") {
            bail!("the concurrent session start briefed on a partial index: {context}");
        }
        let after: IndexOutput = f.json(&["index"])?;
        if (after.index.files, after.index.extracted) != (8, 0) {
            bail!(
                "after concurrent hooks the index holds {} files and re-extracted {}",
                after.index.files,
                after.index.extracted
            );
        }
    }
    Ok(())
}

#[test]
fn session_start_hook_describes_the_repo_and_watches_its_configuration() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let out = f
        .claude_hook("session-start", &claude_session_start(&root, "s1"))?
        .ok_or_else(|| anyhow!("missing session-start output"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::SessionStartHookSpecificOutput(s)) =
        out.hook_specific_output
    else {
        bail!("expected SessionStartHookSpecificOutput, got {out:?}");
    };
    if s.hook_event_name != SessionStartHookSpecificOutputHookEventName::SessionStart {
        bail!("unexpected hookEventName: {:?}", s.hook_event_name);
    }
    let context = s.additional_context.as_deref().unwrap_or_default();
    if context.chars().count() > 10_000 {
        bail!("context too long: {}", context.chars().count());
    }
    if !context.contains("codemap indexed 8 source files") {
        bail!("missing count: {context}");
    }
    if !context
        .contains("Import cycles: 1. Boundary violations: 1. Unresolved internal imports: 1.")
    {
        bail!("missing diag counts: {context}");
    }
    let watch: Vec<String> = s.watch_paths.iter().map(|w| w.replace('\\', "/")).collect();
    for rel in [
        ".git/HEAD",
        ".codemap.toml",
        ".github/CODEOWNERS",
        ".gitattributes",
        "package.json",
    ] {
        let expected = root.join(rel).display().to_string().replace('\\', "/");
        if !watch.contains(&expected) {
            bail!("{rel} not in {watch:?}");
        }
    }
    Ok(())
}

#[test]
fn hooks_do_nothing_outside_a_git_work_tree() -> Result<()> {
    let f = Fixture::new()?;
    let elsewhere = TempDir::new()?;
    let out = f.claude_hook(
        "session-start",
        &claude_session_start(elsewhere.path(), "s1"),
    )?;
    if out.is_some() {
        bail!("hook outside git repo must be silent, got {out:?}");
    }
    Ok(())
}

#[test]
fn session_start_preserves_hubs_and_mcp_guidance_with_many_manifests() -> Result<()> {
    let f = typescript()?;
    for i in 0..30 {
        f.write(
            &format!("fixtures/demo-{i:02}/package.json"),
            &format!(
                r#"{{"name":"demo-{i:02}","scripts":{{"build":"echo {i}","test":"echo {i}"}}}}"#
            ),
        )?;
    }
    f.commit_all("Ada", "add 30 manifests")?;
    let root = f.root()?;
    let out = f
        .claude_hook("session-start", &claude_session_start(&root, "s-fix"))?
        .ok_or_else(|| anyhow!("missing session-start output"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::SessionStartHookSpecificOutput(s)) =
        out.hook_specific_output
    else {
        bail!("expected SessionStartHookSpecificOutput: {out:?}");
    };
    let ctx = s.additional_context.as_deref().unwrap_or_default();
    if ctx.chars().count() > 2_400 {
        bail!(
            "SessionStart must stay <= 2400 chars, got {}: {ctx}",
            ctx.chars().count()
        );
    }
    if !ctx.contains("Most depended-on files:")
        || !ctx.contains("Import cycles: 1.")
        || !ctx.contains("repo_map(")
        || !ctx.contains("coverage_complete")
        || !ctx.contains("selection_complete")
        || !ctx.contains("changed_not_indexed")
        || !ctx.contains("more manifests")
    {
        bail!("SessionStart missing expected sections: {ctx}");
    }
    Ok(())
}

#[test]
fn claude_non_context_hooks_emit_empty_stdout_and_post_edit_fails_nonzero() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;

    let fc_in = FileChangedHookInput {
        agent_id: None,
        agent_type: None,
        context_window: None,
        cwd: root.display().to_string(),
        effort: None,
        event: FileChangedHookInputEvent::Change,
        file_path: root.join(".codemap.toml").display().to_string(),
        hook_event_name: FileChangedHookInputHookEventName::FileChanged,
        model: None,
        permission_mode: None,
        prompt_id: None,
        session_id: "s-empty".to_string(),
        transcript_path: "/tmp/t".to_string(),
    };
    let fc_out = f.codemap(&["hook", "file-changed"], &serde_json::to_string(&fc_in)?)?;
    if !fc_out.status.success() || !fc_out.stdout.is_empty() {
        bail!(
            "Claude FileChanged must exit 0 with empty stdout, got status={:?} stdout={}",
            fc_out.status.code(),
            String::from_utf8_lossy(&fc_out.stdout)
        );
    }

    let hist_out = f.codemap(
        &["hook", "history"],
        &serde_json::to_string(&claude_session_start(&root, "s-empty"))?,
    )?;
    if !hist_out.status.success() || !hist_out.stdout.is_empty() {
        bail!(
            "Claude History must exit 0 with empty stdout, got status={:?} stdout={}",
            hist_out.status.code(),
            String::from_utf8_lossy(&hist_out.stdout)
        );
    }

    let end_in = SessionEndHookInput {
        agent_id: None,
        agent_type: None,
        context_window: None,
        cwd: root.display().to_string(),
        effort: None,
        hook_event_name: SessionEndHookInputHookEventName::SessionEnd,
        model: None,
        permission_mode: None,
        prompt_id: None,
        reason: ExitReason::Other,
        session_id: "s-empty".to_string(),
        transcript_path: "/tmp/t".to_string(),
    };
    let end_out = f.codemap(&["hook", "session-end"], &serde_json::to_string(&end_in)?)?;
    if !end_out.status.success() || !end_out.stdout.is_empty() {
        bail!(
            "Claude SessionEnd must exit 0 with empty stdout, got status={:?} stdout={}",
            end_out.status.code(),
            String::from_utf8_lossy(&end_out.stdout)
        );
    }

    let bad_claude_post = f.codemap(&["hook", "post-edit"], "{not json")?;
    if bad_claude_post.status.success() {
        bail!("Claude post-edit must report malformed input to the host");
    }
    let bad_codex_post = f.codemap(&["hook", "--agent", "codex", "post-edit"], "{not json")?;
    if bad_codex_post.status.success() {
        bail!("Codex post-edit must exit nonzero on invalid input so onFailure: block triggers");
    }
    Ok(())
}

#[test]
fn claude_file_changed_filters_paths_and_cwd_changed_skips_same_repo() -> Result<()> {
    let f = typescript()?;
    f.write(".gitignore", "node_modules/\ntarget/\n")?;
    f.write("src/sub/inner.ts", "export const inner = 1;\n")?;
    f.commit_all("Ada", "ignore build output")?;
    let root = f.root()?;
    let file_changed = |path: &std::path::Path| -> Result<std::process::Output> {
        let input = FileChangedHookInput {
            agent_id: None,
            agent_type: None,
            context_window: None,
            cwd: root.display().to_string(),
            effort: None,
            event: FileChangedHookInputEvent::Change,
            file_path: path.display().to_string(),
            hook_event_name: FileChangedHookInputHookEventName::FileChanged,
            model: None,
            permission_mode: None,
            prompt_id: None,
            session_id: "s-filter".to_string(),
            transcript_path: "/tmp/t".to_string(),
        };
        f.codemap(&["hook", "file-changed"], &serde_json::to_string(&input)?)
    };
    let cwd_changed =
        |old: &std::path::Path, new: &std::path::Path| -> Result<std::process::Output> {
            let input = CwdChangedHookInput {
                agent_id: None,
                agent_type: None,
                context_window: None,
                cwd: new.display().to_string(),
                effort: None,
                hook_event_name: CwdChangedHookInputHookEventName::CwdChanged,
                model: None,
                new_cwd: new.display().to_string(),
                old_cwd: old.display().to_string(),
                permission_mode: None,
                prompt_id: None,
                session_id: "s-filter".to_string(),
                transcript_path: "/tmp/t".to_string(),
            };
            f.codemap(&["hook", "cwd-changed"], &serde_json::to_string(&input)?)
        };
    let expect_silent = |label: &str, out: &std::process::Output| -> Result<()> {
        if !out.status.success() || !out.stdout.is_empty() {
            bail!(
                "{label} must exit 0 with empty stdout, got status={:?} stdout={} stderr={}",
                out.status.code(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
        }
        Ok(())
    };

    let session = f
        .claude_hook("session-start", &claude_session_start(&root, "s-filter"))?
        .ok_or_else(|| anyhow!("missing session-start output"))?;
    let Some(SyncHookJsonOutputHookSpecificOutput::SessionStartHookSpecificOutput(s)) =
        session.hook_specific_output
    else {
        bail!("expected SessionStartHookSpecificOutput, got {session:?}");
    };
    if s.watch_paths.is_empty() {
        bail!("SessionStart must watch the repository configuration");
    }
    for path in &s.watch_paths {
        if std::path::Path::new(path).is_dir() {
            bail!("SessionStart watchPaths must list files only, got directory {path}");
        }
    }
    let baseline: IndexOutput = f.json(&["index"])?;
    if baseline.index.files == 0 {
        bail!("the fixture index must hold source files before FileChanged runs");
    }

    f.write("node_modules/pkg/package.json", "{\"name\":\"pkg\"}\n")?;
    f.write("target/debug/out.ts", "export const out = 1;\n")?;
    f.write(".ignore", "vendor/\n")?;
    f.write("vendor/package.json", "{}")?;
    f.write("src/.ignore", "hidden/\n")?;
    f.write("src/hidden/tsconfig.json", "{}")?;
    for (n, unrelated) in [
        "src/a.ts",
        "target/debug/out.ts",
        "node_modules/pkg/package.json",
        "vendor/package.json",
        "src/hidden/tsconfig.json",
    ]
    .iter()
    .enumerate()
    {
        let fresh = format!("src/fresh_{n}.ts");
        f.write(&fresh, "export const fresh = 1;\n")?;
        expect_silent(
            &format!("FileChanged on {unrelated}"),
            &file_changed(&root.join(unrelated))?,
        )?;
        let after: IndexOutput = f.json(&["index"])?;
        if after.index.extracted == 0 {
            bail!("FileChanged on {unrelated} synced the index, so {fresh} was already extracted");
        }
    }

    f.write(
        "package.json",
        r#"{"name":"fixture","packageManager":"pnpm@9.0.0","scripts":{"test":"vitest","lint":"oxlint"}}"#,
    )?;
    f.commit_all("Ada", "add lint script")?;
    f.write("src/fresh_pkg.ts", "export const freshPkg = 1;\n")?;
    expect_silent(
        "FileChanged on package.json",
        &file_changed(&root.join("package.json"))?,
    )?;
    let after_pkg: IndexOutput = f.json(&["index"])?;
    if after_pkg.index.extracted != 0 {
        bail!("FileChanged on package.json must sync the inventory before the next index");
    }
    if after_pkg.history.commits != 1 {
        bail!(
            "FileChanged on package.json must leave history for HEAD, but the next index added {} commits",
            after_pkg.history.commits
        );
    }

    f.write("src/fresh_cfg.ts", "export const freshCfg = 1;\n")?;
    expect_silent(
        "FileChanged on .codemap.toml",
        &file_changed(&root.join(".codemap.toml"))?,
    )?;
    let after_cfg: IndexOutput = f.json(&["index"])?;
    if after_cfg.index.extracted != 0 {
        bail!("FileChanged on .codemap.toml must sync the inventory before the next index");
    }

    f.write("src/fresh_head.ts", "export const freshHead = 1;\n")?;
    f.commit_all("Ada", "head moves")?;
    expect_silent(
        "FileChanged on .git/HEAD",
        &file_changed(&root.join(".git/HEAD"))?,
    )?;
    let after_head: IndexOutput = f.json(&["index"])?;
    if after_head.index.extracted != 0 || after_head.history.commits != 0 {
        bail!(
            "FileChanged on .git/HEAD must sync the inventory and history, but the next index extracted {} files and added {} commits",
            after_head.index.extracted,
            after_head.history.commits
        );
    }

    expect_silent(
        "CwdChanged within one repository",
        &cwd_changed(&root, &root.join("src/sub"))?,
    )?;
    let outside = TempDir::new()?;
    let outside_too = TempDir::new()?;
    expect_silent(
        "CwdChanged between unconfigured directories",
        &cwd_changed(outside.path(), outside_too.path())?,
    )?;
    let entered = cwd_changed(outside.path(), &root)?;
    if !entered.status.success() {
        bail!(
            "CwdChanged into the repository failed: {}",
            String::from_utf8_lossy(&entered.stderr)
        );
    }
    let entered_out: SyncHookJsonOutput = serde_json::from_slice(&entered.stdout)?;
    let Some(SyncHookJsonOutputHookSpecificOutput::CwdChangedHookSpecificOutput(c)) =
        entered_out.hook_specific_output
    else {
        bail!("CwdChanged into the repository must return watchPaths, got {entered_out:?}");
    };
    if c.watch_paths.is_empty() {
        bail!("CwdChanged into the repository must watch its configuration");
    }
    for path in &c.watch_paths {
        if std::path::Path::new(path).is_dir() {
            bail!("CwdChanged watchPaths must list files only, got directory {path}");
        }
    }
    Ok(())
}

#[test]
fn prompt_context_reaches_a_session_once_and_ignores_prose_words() -> Result<()> {
    let f = typescript()?;
    let root = f.root()?;
    let _: IndexOutput = f.json(&["index"])?;
    let context = |payload: serde_json::Value| -> Result<String> {
        let reply = f.claude_hook("user-prompt-submit", &payload)?;
        let Some(reply) = reply else {
            return Ok(String::new());
        };
        let Some(SyncHookJsonOutputHookSpecificOutput::UserPromptSubmitHookSpecificOutput(out)) =
            reply.hook_specific_output
        else {
            bail!("expected UserPromptSubmit context");
        };
        Ok(out.additional_context.unwrap_or_default())
    };
    let prompt = "Query src/a.ts and Twice check useA";
    let submit = |session: &str| {
        serde_json::json!({
            "session_id": session, "transcript_path": "/t", "cwd": root,
            "hook_event_name": "UserPromptSubmit", "prompt": prompt
        })
    };
    let mut child = submit("s1");
    child["agent_id"] = "child".into();
    let first = context(submit("s1"))?;
    if !first.contains("codemap context for src/a.ts:") || !first.contains("`useA` -> src/b.ts") {
        bail!("missing path or symbol context: {first}");
    }
    if first.contains("`twice`") || first.contains("`query`") {
        bail!("capitalized prose matched an exported symbol: {first}");
    }
    if context(child.clone())? != first {
        bail!("a delegated prompt must have an independent context");
    }
    for payload in [submit("s1"), child] {
        if !context(payload)?.is_empty() {
            bail!("prompt context repeated within the same window");
        }
    }
    let other = context(submit("s2"))?;
    if !other.contains("codemap context for src/a.ts:") || !other.contains("`useA` -> src/b.ts") {
        bail!("another session must receive its own context: {other}");
    }
    f.claude_hook(
        "pre-compact",
        &serde_json::json!({
            "session_id": "s1", "transcript_path": "/t", "cwd": root,
            "hook_event_name": "PreCompact", "trigger": "auto", "custom_instructions": null
        }),
    )?;
    let after = context(submit("s1"))?;
    if !after.contains("codemap context for src/a.ts:") || !after.contains("`useA` -> src/b.ts") {
        bail!("compaction must allow the context to be delivered again: {after}");
    }
    Ok(())
}
