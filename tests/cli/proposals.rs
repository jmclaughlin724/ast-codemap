use crate::support::mcp::{
    first_text_content, mcp_call_result, mcp_call_tool_request, mcp_exchange, mcp_init_request,
    mcp_initialized_notification,
};
use crate::support::{Fixture, typescript};
use anyhow::{Result, anyhow, bail};
use codemap::generated::claude_code_tools::FileWriteInput;
use codemap::hooks::policy::ProposedFileArg;
use codemap::mcp::CheckEditsArgs;
use rmcp::model::JsonObject;

#[test]
fn cli_check_rejects_out_of_repository_paths() -> Result<()> {
    let f = typescript()?;
    f.json::<serde_json::Value>(&["index"])?;
    let outside = tempfile::tempdir()?;
    let outside_path = outside.path().join("outside.ts").display().to_string();
    let output = f.codemap(&["check", "--json", &outside_path], "")?;
    if output.status.success()
        || !String::from_utf8_lossy(&output.stderr).contains("outside repository")
    {
        bail!("out-of-repository path was silently accepted: {output:?}");
    }
    Ok(())
}

#[test]
fn cli_check_and_mcp_check_edits_and_hook_evaluate_emit_lsp_diagnostics_and_hook_json() -> Result<()>
{
    let f = typescript()?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let proposed = serde_json::json!([
        {
            "path": "src/ui/check_dup.ts",
            "content": "import { query } from \"../db/query\";\nexport const q = query;\n"
        }
    ]);
    let cli_out = f.codemap(
        &["--json", "check", "--stdin-json"],
        &serde_json::to_string(&proposed)?,
    )?;
    if cli_out.status.success() {
        bail!("codemap check must exit nonzero when violations are found");
    }
    let cli_report: serde_json::Value = serde_json::from_slice(&cli_out.stdout)?;
    if cli_report["ok"] != serde_json::Value::Bool(false)
        || cli_report["diagnostics"][0]["source"] != "codemap"
        || cli_report["diagnostics"][0]["code"] != "codemap/boundary"
    {
        bail!("unexpected codemap check LSP Diagnostic JSON: {cli_report}");
    }

    let check_args: JsonObject = serde_json::from_value(serde_json::json!({
        "repo": root,
        "proposed_files": [
            {
                "path": "src/db/dup_query.ts",
                "content": "export const query = () => [];\n"
            }
        ]
    }))?;
    let eval_args: JsonObject = serde_json::from_value(serde_json::json!({
        "agent": "claude",
        "action": "pre-edit",
        "payload": {
            "hook_event_name": "PreToolUse",
            "session_id": "s-mcp-eval",
            "transcript_path": "/t",
            "cwd": root,
            "tool_name": "Write",
            "tool_use_id": "u-mcp-eval",
            "tool_input": serde_json::to_string(&FileWriteInput {
                file_path: root.join("src/db/dup_eval.ts").display().to_string(),
                content: "export const query = 99;\n".to_string(),
            })?
        }
    }))?;
    let responses = mcp_exchange(
        &f,
        &[
            mcp_init_request(1, "check-edits-test"),
            mcp_initialized_notification(),
            mcp_call_tool_request(2, "check_edits", check_args),
            mcp_call_tool_request(3, "hook_evaluate", eval_args),
        ],
    )?;

    let check_res = mcp_call_result(&responses[1])?;
    let check_val = check_res
        .structured_content
        .clone()
        .ok_or_else(|| anyhow!("missing check_edits structuredContent"))?;
    if check_res.is_error == Some(true)
        || check_val["ok"] != serde_json::Value::Bool(false)
        || check_val["diagnostics"][0]["code"] != "codemap/duplicate-symbol"
        || check_val["diagnostics"][0]["relatedInformation"][0]["location"]["uri"]
            .as_str()
            .is_none_or(|u| !u.ends_with("src/db/query.ts"))
    {
        bail!("MCP check_edits must emit LSP Diagnostic with relatedInformation: {check_val}");
    }

    let eval_res = mcp_call_result(&responses[2])?;
    let eval_val = eval_res
        .structured_content
        .clone()
        .ok_or_else(|| anyhow!("missing hook_evaluate structuredContent"))?;
    let eval_text = serde_json::to_string(&eval_val)?;
    if eval_res.is_error == Some(true)
        || !eval_text.contains("\"deny\"")
        || !eval_text.contains("codemap/duplicate-symbol")
    {
        bail!("MCP hook_evaluate failed to deny stringified PreToolUse duplicate: {eval_text}");
    }
    Ok(())
}

#[test]
fn rule_only_proposals_recheck_surviving_callers_and_newly_visible_sources() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    f.write("provider.ts", "export const x = 1;")?;
    f.write("caller.ts", "import './provider';")?;
    f.write(".ignore", "hidden.ts\n")?;
    f.write("hidden.ts", "import './missing';")?;
    for (rule, extra, error_path) in [
        ("hidden.ts\nprovider.ts\n", None, Some("caller.ts")),
        (
            "hidden.ts\nprovider.ts\n",
            Some("other.ts"),
            Some("caller.ts"),
        ),
        ("hidden.ts\nprovider.ts\ncaller.ts\n", None, None),
        ("hidden.ts\nother.ts\n", None, None),
        ("", None, Some("hidden.ts")),
    ] {
        let mut proposal = vec![serde_json::json!({"path":".ignore","content":rule})];
        if let Some(path) = extra {
            proposal.push(serde_json::json!({"path":path,"content":"export const fresh = 1;"}));
        }
        let result = f.codemap(
            &["check", "--stdin-json", "--json"],
            &serde_json::to_string(&proposal)?,
        )?;
        let report: serde_json::Value = serde_json::from_slice(&result.stdout)?;
        assert_eq!(
            result.status.success(),
            error_path.is_none(),
            "{proposal:?}: {report}"
        );
        assert_eq!(report["ok"], error_path.is_none(), "{report}");
        if let Some(file) = error_path {
            assert!(
                report["summary"]
                    .as_str()
                    .is_some_and(|text| text.contains(file)),
                "{report}"
            );
        }
    }
    let bad = f.codemap(
        &["check", "--stdin-json", "--json"],
        r#"[{"path":".ignore","content":"{broken"}]"#,
    )?;
    assert!(!bad.status.success());
    Ok(())
}

#[test]
fn inventory_proposals_track_non_code_targets_and_rule_changes() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    f.write("entry.ts", "export const a = 0;")?;
    let write = |path: &str, content: &str| ProposedFileArg::Write {
        path: path.into(),
        content: content.into(),
    };
    for (rules, allowed) in [("", true), ("data.json\n", false)] {
        let proposal = [
            write("entry.ts", "import './data.json';"),
            write("data.json", "{}"),
            write(".ignore", rules),
        ];
        let result = f.codemap(
            &["check", "--stdin-json", "--json"],
            &serde_json::to_string(&proposal)?,
        )?;
        let report: serde_json::Value = serde_json::from_slice(&result.stdout)?;
        assert_eq!(report["ok"], allowed, "{report}");
        assert_eq!(result.status.success(), allowed);
    }
    f.write(".ignore", "data.json\n")?;
    f.write("data.json", "{}")?;
    let proposal = [
        write("entry.ts", "import './data.json';"),
        ProposedFileArg::Delete {
            path: ".ignore".into(),
            content: (),
        },
    ];
    let result = f.codemap(
        &["check", "--stdin-json", "--json"],
        &serde_json::to_string(&proposal)?,
    )?;
    assert!(result.status.success(), "{result:?}");
    Ok(())
}

#[test]
fn inventory_import_eligibility_matches_disk_and_proposals() -> Result<()> {
    for (target, ignored, propose_target) in [
        ("provider.ts", true, false),
        ("new.ts", true, true),
        ("new.ts", false, true),
        ("provider.ts", false, false),
    ] {
        let f = Fixture::new()?;
        f.write("entry.ts", "export const x = 1;\n")?;
        let provider = "export const y = 2;\n";
        if !propose_target {
            f.write(target, provider)?;
        }
        if ignored {
            f.write(".ignore", &format!("{target}\n"))?;
        }
        f.init()?;
        let content = format!("import './{target}';\nexport const x = 1;\n");
        let mut proposed_files = vec![ProposedFileArg::Write {
            path: "entry.ts".into(),
            content: content.clone(),
        }];
        if propose_target {
            proposed_files.push(ProposedFileArg::Write {
                path: target.into(),
                content: provider.into(),
            });
        }
        let cli = f.codemap(
            &["check", "--stdin-json", "--json"],
            &serde_json::to_string(&proposed_files)?,
        )?;
        let report: serde_json::Value = serde_json::from_slice(&cli.stdout)?;
        if !propose_target {
            let root = f.root()?;
            let event = serde_json::json!({
                "cwd": root, "session_id":"intent", "transcript_path":"/t", "permission_mode":"default",
                "hook_event_name":"PreToolUse", "tool_name":"Write", "tool_use_id":"write-1",
                "tool_input":{"file_path":root.join("entry.ts"),"content":content}
            });
            let result = f.codemap(&["hook", "pre-edit"], &event.to_string())?;
            if !result.status.success() {
                bail!(
                    "pre-edit failed: {}",
                    String::from_utf8_lossy(&result.stderr)
                );
            }
            let verdict: serde_json::Value = if result.stdout.is_empty() {
                serde_json::Value::Null
            } else {
                serde_json::from_slice(&result.stdout)?
            };
            assert_eq!(
                verdict["hookSpecificOutput"]["permissionDecision"] == "deny",
                ignored
            );
        }
        let args = CheckEditsArgs {
            proposed_files,
            paths: Vec::new(),
            base: None,
            repo: None,
        };
        let responses = mcp_exchange(
            &f,
            &[
                mcp_init_request(1, "eligibility"),
                mcp_initialized_notification(),
                mcp_call_tool_request(
                    2,
                    "check_edits",
                    serde_json::from_value(serde_json::to_value(args)?)?,
                ),
            ],
        )?;
        assert_eq!(
            mcp_call_result(&responses[1])?.structured_content.as_ref(),
            Some(&report)
        );
        if propose_target {
            f.write(target, provider)?;
        }
        f.write("entry.ts", &content)?;
        let disk = f.codemap(&["check", "--json", "entry.ts"], "")?;
        let actual: serde_json::Value = serde_json::from_slice(&disk.stdout)?;
        assert_eq!(disk.status.success(), !ignored);
        assert_eq!(
            cli.status.success(),
            disk.status.success(),
            "{target} ignored={ignored}"
        );
        assert_eq!(report["diagnostics"], actual["diagnostics"]);
    }
    Ok(())
}

#[test]
fn deletion_proposals_share_cli_and_mcp_verdicts_without_disk_changes() -> Result<()> {
    let f = Fixture::new()?;
    let source = "export const old = 123;\n";
    let caller = "import { old } from './old';\nconsole.log(old);\n";
    f.write("old.ts", source)?;
    f.write("caller.ts", caller)?;
    f.init()?;
    let root = f.root()?;
    if root.join("OLD.ts").try_exists()? {
        let alias = f.codemap(
            &["check", "--json", "--stdin-json"],
            r#"[{"path":"OLD.ts","content":null}]"#,
        )?;
        assert!(
            !alias.status.success(),
            "an alternate spelling cannot hide a surviving caller"
        );
        let duplicate = f.codemap(
            &["check", "--json", "--stdin-json"],
            r#"[{"path":"old.ts","content":""},{"path":"OLD.ts","content":""}]"#,
        )?;
        assert!(!duplicate.status.success(), "two names refer to one entry");
    }
    for (destination, update, expected) in [
        (None, false, false),
        (Some("new.ts"), false, false),
        (Some("new.ts"), true, true),
        (Some("old/index.ts"), false, true),
    ] {
        let mut proposed_files = vec![ProposedFileArg::Delete {
            path: "old.ts".into(),
            content: (),
        }];
        if let Some(path) = destination {
            proposed_files.push(ProposedFileArg::Write {
                path: path.into(),
                content: source.into(),
            });
        }
        if update {
            proposed_files.push(ProposedFileArg::Write {
                path: "caller.ts".into(),
                content: caller.replace("./old", "./new"),
            });
            proposed_files.push(ProposedFileArg::Write {
                path: "empty.ts".into(),
                content: String::new(),
            });
        }
        let count = proposed_files.len();
        let cli = f.codemap(
            &["check", "--json", "--stdin-json"],
            &serde_json::to_string(&proposed_files)?,
        )?;
        let report: serde_json::Value = serde_json::from_slice(&cli.stdout)?;
        let args = CheckEditsArgs {
            proposed_files,
            paths: Vec::new(),
            base: None,
            repo: None,
        };
        let responses = mcp_exchange(
            &f,
            &[
                mcp_init_request(1, "proposal-test"),
                mcp_initialized_notification(),
                mcp_call_tool_request(
                    2,
                    "check_edits",
                    serde_json::from_value(serde_json::to_value(args)?)?,
                ),
            ],
        )?;
        let result = mcp_call_result(&responses[1])?;
        if result.is_error == Some(true)
            || result.structured_content.as_ref() != Some(&report)
            || cli.status.success() != expected
            || report["ok"] != expected
            || report["checked_paths"].as_array().map(Vec::len) != Some(count)
            || report["diagnostics"].as_array().map(Vec::is_empty) != Some(expected)
            || (!expected && report["diagnostics"][0]["code"] != "codemap/unresolved-import")
        {
            bail!("inconsistent proposal verdict: {cli:?} {result:?}");
        }
        if std::fs::read_to_string(root.join("old.ts"))? != source
            || std::fs::read_to_string(root.join("caller.ts"))? != caller
            || root.join("new.ts").try_exists()?
            || root.join("old/index.ts").try_exists()?
            || root.join("empty.ts").try_exists()?
        {
            bail!("proposal changed disk");
        }
    }
    Ok(())
}

#[test]
fn proposals_reject_missing_content_aliases_and_collisions() -> Result<()> {
    let f = Fixture::new()?;
    f.write("a.ts", "export const a = 1;")?;
    f.init()?;
    std::os::unix::fs::symlink(f.root()?, f.root()?.join("redirect"))?;
    std::os::unix::fs::symlink("absent", f.root()?.join("dangling"))?;
    for bad in [
        "[]",
        r#"[{"path":"redirect/a.ts","content":""}]"#,
        r#"[{"path":"dangling/new.ts","content":""}]"#,
        r#"[{"path":"a.ts"}]"#,
        r#"[{"path":"missing.ts","content":null}]"#,
        r#"[{"path":"a.ts","content":null},{"path":"./a.ts","content":""}]"#,
        r#"[{"path":"a.ts","content":""},{"path":"a.ts","content":""}]"#,
        r#"[{"path":"new.ts","content":""},{"path":"new.ts/file.ts","content":""}]"#,
        r#"[{"path":"new.ts","content":""},{"path":"NEW.ts","content":""}]"#,
        r#"[{"path":"dir/thing.ts","content":""},{"path":"dir/THING.ts","content":""}]"#,
        r#"[{"path":"temp","content":""},{"path":"TEMP/in.ts","content":""}]"#,
        r#"[{"path":"TEMP/in.ts","content":""},{"path":"temp","content":""}]"#,
        r#"[{"path":"dir/a.ts","content":""},{"path":"DIR/b.ts","content":""}]"#,
        r#"[{"path":"caf\u00e9.ts","content":""},{"path":"cafe\u0301.ts","content":""}]"#,
        r#"[{"path":"a.ts/child.ts","content":""}]"#,
        r#"[{"path":"a.ts","content":"","delete":true}]"#,
        r#"[{"path":"a.ts","content":null}"#,
    ] {
        let out = f.codemap(&["check", "--stdin-json", "--json"], bad)?;
        if out.status.code() != Some(1) || !out.stdout.is_empty() || out.stderr.is_empty() {
            bail!("invalid overlay produced a verdict: {bad} {out:?}");
        }
    }
    let valid_pair = r#"[{"path":"new.ts","content":"export const newVal = 1;"},{"path":"newer.ts","content":"export const newerVal = 2;"}]"#;
    let valid_cli = f.codemap(&["check", "--stdin-json", "--json"], valid_pair)?;
    if !valid_cli.status.success() {
        bail!("distinct new files should be accepted: {valid_cli:?}");
    }
    for (overlay, expected_err) in [
        (
            r#"[{"path":"a.ts","content":null},{"path":"./a.ts","content":""}]"#,
            "duplicate proposed path",
        ),
        (
            r#"[{"path":"new.ts","content":""},{"path":"NEW.ts","content":""}]"#,
            "duplicate proposed path",
        ),
        (
            r#"[{"path":"dir/thing.ts","content":""},{"path":"dir/THING.ts","content":""}]"#,
            "duplicate proposed path",
        ),
        (
            r#"[{"path":"temp","content":""},{"path":"TEMP/in.ts","content":""}]"#,
            "collides with parent",
        ),
    ] {
        let mut args = JsonObject::new();
        args.insert("proposed_files".into(), serde_json::from_str(overlay)?);
        let responses = mcp_exchange(
            &f,
            &[
                mcp_init_request(1, "collision"),
                mcp_initialized_notification(),
                mcp_call_tool_request(2, "check_edits", args),
            ],
        )?;
        let error = mcp_call_result(&responses[1])?;
        if error.is_error != Some(true)
            || !first_text_content(error)?.contains(expected_err)
            || std::fs::read_to_string(f.root()?.join("a.ts"))? != "export const a = 1;"
        {
            bail!("collision not rejected for {overlay}: {error:?}");
        }
    }
    let mixed = f.codemap(
        &["check", "--stdin-json", "a.ts"],
        r#"[{"path":"a.ts","content":null}]"#,
    )?;
    if mixed.status.success()
        || !String::from_utf8_lossy(&mixed.stderr).contains("working-tree paths")
    {
        bail!("mixed checks ignored input: {mixed:?}");
    }
    Ok(())
}

#[test]
fn proposals_file_reads_valid_batches_and_rejects_invalid_or_conflicting_flags() -> Result<()> {
    let f = Fixture::new()?;
    let source = "export const old = 123;\n";
    let caller = "import { old } from './old';\nconsole.log(old);\n";
    f.write("old.ts", source)?;
    f.write("caller.ts", caller)?;
    f.init()?;
    let root = f.root()?;
    let outside = tempfile::tempdir()?;

    let valid_file = outside.path().join("valid.json");
    let valid_batch = vec![
        ProposedFileArg::Delete {
            path: "old.ts".into(),
            content: (),
        },
        ProposedFileArg::Write {
            path: "new.ts".into(),
            content: source.into(),
        },
        ProposedFileArg::Write {
            path: "caller.ts".into(),
            content: caller.replace("./old", "./new"),
        },
    ];
    std::fs::write(&valid_file, serde_json::to_string(&valid_batch)?)?;
    let valid_arg = valid_file.display().to_string();
    let valid_out = f.codemap(&["check", "--json", "--proposals-file", &valid_arg], "")?;
    if !valid_out.status.success() {
        bail!(
            "--proposals-file failed on valid batch: {}",
            String::from_utf8_lossy(&valid_out.stderr)
        );
    }
    let valid_report: serde_json::Value = serde_json::from_slice(&valid_out.stdout)?;
    if valid_report["ok"] != true
        || valid_report["checked_paths"].as_array().map(Vec::len) != Some(3)
        || std::fs::read_to_string(root.join("old.ts"))? != source
        || root.join("new.ts").try_exists()?
    {
        bail!("unexpected --proposals-file result: {valid_report}");
    }

    let empty_file = outside.path().join("empty.json");
    std::fs::write(&empty_file, "[]")?;
    let empty_arg = empty_file.display().to_string();
    let empty_out = f.codemap(&["check", "--json", "--proposals-file", &empty_arg], "")?;
    if empty_out.status.success()
        || !String::from_utf8_lossy(&empty_out.stderr)
            .contains("--proposals-file requires a nonempty proposal")
    {
        bail!("empty --proposals-file must fail: {empty_out:?}");
    }

    let malformed_file = outside.path().join("malformed.json");
    std::fs::write(&malformed_file, r#"[{"path":"old.ts","content":null}"#)?;
    let malformed_arg = malformed_file.display().to_string();
    let malformed_out = f.codemap(&["check", "--json", "--proposals-file", &malformed_arg], "")?;
    if malformed_out.status.success()
        || !String::from_utf8_lossy(&malformed_out.stderr)
            .contains("parsing proposed edits JSON array")
    {
        bail!("malformed --proposals-file must fail: {malformed_out:?}");
    }

    let missing_arg = outside.path().join("missing.json").display().to_string();
    let missing_out = f.codemap(&["check", "--json", "--proposals-file", &missing_arg], "")?;
    if missing_out.status.success()
        || !String::from_utf8_lossy(&missing_out.stderr).contains("reading proposed edits from")
    {
        bail!("missing --proposals-file must fail: {missing_out:?}");
    }

    let conflict_out = f.codemap(
        &["check", "--stdin-json", "--proposals-file", &valid_arg],
        "[]",
    )?;
    let conflict_err = String::from_utf8_lossy(&conflict_out.stderr);
    if conflict_out.status.success()
        || !conflict_err.contains("--stdin-json")
        || !conflict_err.contains("--proposals-file")
    {
        bail!("--stdin-json and --proposals-file must conflict: {conflict_out:?}");
    }
    Ok(())
}

#[test]
fn findings_only_omits_advisories_while_preserving_structural_findings_and_diagnostics()
-> Result<()> {
    let f = Fixture::new()?;
    let api = "export function left() { return 1 }\nexport function right() { return 2 }\n";
    f.write("api.ts", api)?;
    f.write("left.ts", "import { left } from './api';\nleft();\n")?;
    f.write("right.ts", "import { right } from './api';\nright();\n")?;
    f.init()?;
    let outside = tempfile::tempdir()?;

    let clean_file = outside.path().join("clean.json");
    std::fs::write(
        &clean_file,
        serde_json::to_string(&[ProposedFileArg::Write {
            path: "api.ts".into(),
            content: api.into(),
        }])?,
    )?;
    let clean_arg = clean_file.display().to_string();
    let with_advisory = f.codemap(&["check", "--json", "--proposals-file", &clean_arg], "")?;
    let with_advisory_report: serde_json::Value = serde_json::from_slice(&with_advisory.stdout)?;
    if !with_advisory.status.success()
        || !with_advisory_report["summary"]
            .as_str()
            .is_some_and(|s| s.contains("advisory "))
    {
        bail!("expected advisory review without --findings-only: {with_advisory_report}");
    }

    let quiet_clean = f.codemap(
        &[
            "check",
            "--json",
            "--findings-only",
            "--proposals-file",
            &clean_arg,
        ],
        "",
    )?;
    let quiet_clean_report: serde_json::Value = serde_json::from_slice(&quiet_clean.stdout)?;
    if !quiet_clean.status.success()
        || quiet_clean_report["ok"] != true
        || quiet_clean_report["summary"] != "codemap check: ok (1 proposed files)"
    {
        bail!("--findings-only must omit advisories on ok check: {quiet_clean_report}");
    }

    let broken_file = outside.path().join("broken.json");
    std::fs::write(
        &broken_file,
        serde_json::to_string(&[
            ProposedFileArg::Write {
                path: "api.ts".into(),
                content: api.into(),
            },
            ProposedFileArg::Write {
                path: "broken.ts".into(),
                content: "import { missing } from './nope';\nexport const x = missing;\n".into(),
            },
        ])?,
    )?;
    let broken_arg = broken_file.display().to_string();
    let quiet_broken = f.codemap(
        &[
            "check",
            "--json",
            "--findings-only",
            "--proposals-file",
            &broken_arg,
        ],
        "",
    )?;
    let quiet_broken_report: serde_json::Value = serde_json::from_slice(&quiet_broken.stdout)?;
    let quiet_summary = quiet_broken_report["summary"]
        .as_str()
        .ok_or_else(|| anyhow!("missing summary"))?;
    if quiet_broken.status.success()
        || quiet_broken_report["ok"] != false
        || quiet_summary.contains("advisory ")
        || !quiet_summary.contains("codemap check found problems:")
        || !quiet_summary.contains("./nope")
        || quiet_broken_report["diagnostics"][0]["code"] != "codemap/unresolved-import"
    {
        bail!(
            "--findings-only must preserve structural findings and diagnostics while omitting advisories: {quiet_broken_report}"
        );
    }

    let tree_default: serde_json::Value = f.json(&["check", "api.ts"])?;
    let tree_quiet: serde_json::Value = f.json(&["check", "--findings-only", "api.ts"])?;
    if !tree_default["summary"]
        .as_str()
        .is_some_and(|s| s.contains("advisory "))
        || tree_quiet["summary"] != "codemap check: ok (1 paths)"
    {
        bail!("--findings-only working-tree mismatch: default={tree_default}, quiet={tree_quiet}");
    }
    Ok(())
}
