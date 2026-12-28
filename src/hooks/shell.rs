mod bash;
mod bash_builtins;
mod bash_commands;
mod bash_git;
mod bash_words;
mod fs_state;
mod git_and_fs_ops;
mod node_eval;
mod powershell;
mod powershell_commands;
mod python_calls;
mod python_eval;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
};

use anyhow::Result;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellProblem {
    ParseError { shell: &'static str, detail: String },
    DynamicWriteTarget { detail: String },
    UnresolvedEffects { detail: String },
}

impl std::fmt::Display for ShellProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ShellProblem::ParseError { shell, detail } => {
                write!(
                    f,
                    "{shell} command has a syntax error and cannot be statically verified: {detail}"
                )
            }
            ShellProblem::UnresolvedEffects { detail } => {
                write!(f, "cannot verify shell effects: {detail}")
            }
            ShellProblem::DynamicWriteTarget { detail } => {
                write!(
                    f,
                    "shell command uses a runtime-resolved target or command ({detail}); pass a literal path or command instead"
                )
            }
        }
    }
}

#[derive(Default)]
pub struct ShellAnalysis {
    pub read_only: bool,
    pub targets: Vec<PathBuf>,
    pub removed_paths: Vec<PathBuf>,
    pub proposed_contents: Vec<(PathBuf, String)>,
    pub problems: Vec<ShellProblem>,
    live_fs: bool,
    staged: HashMap<PathBuf, (PathBuf, String)>,
    staged_order: Vec<PathBuf>,
    directories: BTreeMap<PathBuf, PathBuf>,
    concealed: HashMap<PathBuf, (PathBuf, PathBuf)>,
    removed_keys: Vec<PathBuf>,
    untracked: HashSet<PathBuf>,
    git_added: HashMap<PathBuf, PathBuf>,
    uncertain_index: bool,
    unresolved_cd: Option<usize>,
    status: fs_state::ExitStatus,
}

pub fn shell_write_analysis(cwd: &str, command: &str) -> Result<ShellAnalysis> {
    let cwd_path = Path::new(cwd);
    let mut analysis = ShellAnalysis::for_cwd(cwd_path);
    let vars = HashMap::new();
    bash::collect_shell_write_analysis(command, cwd_path, &vars, 0, &mut analysis)?;
    analysis.finalize();
    Ok(analysis)
}

pub fn powershell_write_analysis(cwd: &str, command: &str) -> Result<ShellAnalysis> {
    let cwd_path = Path::new(cwd);
    let mut analysis = ShellAnalysis::for_cwd(cwd_path);
    let vars = HashMap::new();
    powershell::collect_ps_write_analysis(command, cwd_path, &vars, 0, &mut analysis)?;
    analysis.finalize();
    Ok(analysis)
}

pub fn python_write_analysis(cwd: &str, code: &str) -> Result<ShellAnalysis> {
    let cwd_path = Path::new(cwd);
    let mut analysis = ShellAnalysis::for_cwd(cwd_path);
    python_eval::python_eval_write_analysis(code, cwd_path, &mut analysis)?;
    analysis.finalize();
    Ok(analysis)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use anyhow::{Result, bail};

    use super::{ShellProblem, powershell_write_analysis, shell_write_analysis};

    #[test]
    fn powershell_removal_modifiers_preserve_survivors() -> Result<()> {
        for cmd in [
            "Remove-Item -Path caller.ts -WhatIf",
            "Rename-Item -Path caller.ts -NewName next.ts -WhatIf",
        ] {
            let plan = powershell_write_analysis("/r", cmd)?;
            assert!(
                plan.removed_paths.is_empty() && plan.proposed_contents.is_empty(),
                "{cmd}"
            );
            assert!(plan.problems.is_empty(), "{cmd}");
        }
        for flag in ["-Include", "-Exclude", "-Filter", "-Stream"] {
            let cmd = format!("Remove-Item -Path caller.ts {flag} pattern");
            let plan = powershell_write_analysis("/r", &cmd)?;
            assert!(
                plan.removed_paths.is_empty() && !plan.problems.is_empty(),
                "{cmd}"
            );
        }
        Ok(())
    }

    #[test]
    fn shell_removals_observe_ordered_writes_and_moves() -> Result<()> {
        let old = PathBuf::from("/r/src/old.ts");
        let new = PathBuf::from("/r/src/new.ts");
        for cmd in [
            "printf body > src/old.ts && mv src/old.ts src/new.ts",
            "printf body > src/old.ts && git mv -- src/old.ts src/new.ts",
            r#"node -e "fs.writeFileSync('src/old.ts','body'); fs.renameSync('src/old.ts','src/new.ts')""#,
            r#"python3 -c "Path('src/old.ts').write_text('body'); Path('src/old.ts').rename('src/new.ts')""#,
        ] {
            let change = shell_write_analysis("/r", cmd)?;
            assert_eq!(change.removed_paths, std::slice::from_ref(&old), "{cmd}");
            assert_eq!(
                change.proposed_contents,
                [(new.clone(), "body".to_owned())],
                "{cmd}"
            );
        }
        let ps = powershell_write_analysis(
            "/r",
            "Set-Content -Path src/old.ts -Value 'body'; Remove-Item -Path src/old.ts",
        )?;
        assert_eq!(ps.removed_paths, [old]);
        assert!(ps.proposed_contents.is_empty());
        Ok(())
    }

    #[test]
    fn shell_extractors_close_escape_hatches_and_skip_reads() -> Result<()> {
        for (cmd, expected) in [
            ("echo x > src/a.ts", vec!["/r/src/a.ts"]),
            (
                "echo 'export const x = 1;' | tee -a src/b.ts src/c.ts",
                vec!["/r/src/b.ts", "/r/src/c.ts"],
            ),
            ("sed -i '' 's/a/b/' src/a.ts", vec!["/r/src/a.ts"]),
            ("sed -i.bak -e 's/a/b/' src/a.ts", vec!["/r/src/a.ts"]),
            (
                "mv src/old.ts src/new.ts",
                vec!["/r/src/old.ts", "/r/src/new.ts"],
            ),
            ("cp src/src.ts src/dst.ts", vec!["/r/src/dst.ts"]),
            ("rm -f src/gone.ts", vec!["/r/src/gone.ts"]),
            (
                "git mv src/a.ts src/b.ts",
                vec!["/r/src/a.ts", "/r/src/b.ts"],
            ),
            ("cd src && echo y >> sub/mod.ts", vec!["/r/src/sub/mod.ts"]),
            (
                "git apply << 'EOF'\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1 +1 @@\n-a\n+b\nEOF",
                vec!["/r/src/a.ts"],
            ),
            (
                r#"node -e "fs.writeFileSync('src/a.ts', 'x')""#,
                vec!["/r/src/a.ts"],
            ),
            (
                r#"python3 -c "open('src/a.ts', 'w').write('x')""#,
                vec!["/r/src/a.ts"],
            ),
            (r#"f=src/a.ts; echo x >> "$f""#, vec!["/r/src/a.ts"]),
            (
                r#"dir=src; name=mod; echo x > "$dir/$name.ts""#,
                vec!["/r/src/mod.ts"],
            ),
            ("ln -sf src/a.ts src/link.ts", vec!["/r/src/link.ts"]),
            (
                "curl -fsSL -o src/gen.ts https://example.com/gen.ts",
                vec!["/r/src/gen.ts"],
            ),
            (
                "wget -O src/gen.ts https://example.com/gen.ts",
                vec!["/r/src/gen.ts"],
            ),
        ] {
            let analysis = shell_write_analysis("/r", cmd)?;
            let want: Vec<PathBuf> = expected.into_iter().map(PathBuf::from).collect();
            if analysis.targets != want || !analysis.problems.is_empty() {
                bail!(
                    "shell_write_analysis({cmd:?}) targets={:?} problems={:?}, want {want:?}",
                    analysis.targets,
                    analysis.problems
                );
            }
        }

        let compound = shell_write_analysis("/r", "cd src && echo 'const x = 1;' > ui/a.ts")?;
        if compound.proposed_contents
            != [(
                PathBuf::from("/r/src/ui/a.ts"),
                "const x = 1;\n".to_string(),
            )]
        {
            bail!(
                "&& redirected_statement lost proposed content: {:?}",
                compound.proposed_contents
            );
        }

        let piped_tee = shell_write_analysis("/r", "echo 'const x = 1;' | tee src/ui/a.ts")?;
        if piped_tee.proposed_contents
            != [(
                PathBuf::from("/r/src/ui/a.ts"),
                "const x = 1;\n".to_string(),
            )]
        {
            bail!(
                "piped tee lost proposed content: {:?}",
                piped_tee.proposed_contents
            );
        }

        let chained = shell_write_analysis("/r", "echo 'a' > src/a.ts && echo 'b' >> src/a.ts")?;
        if chained.proposed_contents != [(PathBuf::from("/r/src/a.ts"), "a\nb\n".to_string())] {
            bail!(
                "sequential > and >> did not compose in overlay: {:?}",
                chained.proposed_contents
            );
        }

        let node_inline = shell_write_analysis(
            "/r",
            r#"node -e "fs.writeFileSync('src/a.ts', 'export const x = 1;')""#,
        )?;
        if node_inline.proposed_contents
            != [(
                PathBuf::from("/r/src/a.ts"),
                "export const x = 1;".to_string(),
            )]
        {
            bail!(
                "node -e writeFileSync lost proposed content: {:?}",
                node_inline.proposed_contents
            );
        }

        let py_inline =
            shell_write_analysis("/r", r#"python3 -c "Path('src/a.py').write_text('x = 1')""#)?;
        if py_inline.proposed_contents != [(PathBuf::from("/r/src/a.py"), "x = 1".to_string())] {
            bail!(
                "python3 -c Path.write_text lost proposed content: {:?}",
                py_inline.proposed_contents
            );
        }

        let dyn_redir = shell_write_analysis("/r", "echo x > $OUT_FILE")?;
        if !dyn_redir
            .problems
            .iter()
            .any(|p| matches!(p, ShellProblem::DynamicWriteTarget { .. }))
        {
            bail!(
                "dynamic redirect target must be flagged: {:?}",
                dyn_redir.problems
            );
        }

        let dyn_eval = shell_write_analysis("/r", r#"sh -c "$CMD""#)?;
        if !dyn_eval
            .problems
            .iter()
            .any(|p| matches!(p, ShellProblem::DynamicWriteTarget { .. }))
        {
            bail!("dynamic sh -c must be flagged: {:?}", dyn_eval.problems);
        }

        let bad_syntax = shell_write_analysis("/r", "echo 'unterminated > src/a.ts")?;
        if !bad_syntax
            .problems
            .iter()
            .any(|p| matches!(p, ShellProblem::ParseError { .. }))
        {
            bail!(
                "malformed bash syntax must be flagged: {:?}",
                bad_syntax.problems
            );
        }

        for dynamic_cmd in [
            "cat <<EOF > src/a.ts\nexport function $FN() {}\nEOF",
            "echo x | base64 -d > src/a.ts",
            "cat missing | tee -a src/a.ts",
            r#"node -e "$CODE""#,
            r#"python3 -c "$PY_CODE""#,
            r#"node -e 'require("fs").writeFileSync("src/" + "a.ts", "x")'"#,
            r#"node -e 'require("fs").writeFileSync("src/a.ts", ["x"].join(""))'"#,
        ] {
            let dyn_got = shell_write_analysis("/r", dynamic_cmd)?;
            if !dyn_got
                .problems
                .iter()
                .any(|p| matches!(p, ShellProblem::DynamicWriteTarget { .. }))
            {
                bail!(
                    "dynamic/opaque command {dynamic_cmd:?} must be flagged: {:?}",
                    dyn_got.problems
                );
            }
        }

        let herestring = shell_write_analysis("/r", "cat <<< 'export const a = 1;' > src/a.ts")?;
        if herestring.proposed_contents
            != [(
                PathBuf::from("/r/src/a.ts"),
                "export const a = 1;\n".to_string(),
            )]
        {
            bail!(
                "here-string lost proposed content: {:?}",
                herestring.proposed_contents
            );
        }
        let printf_nl = shell_write_analysis("/r", r#"printf 'export const a = 1;\n' > src/a.ts"#)?;
        if printf_nl.proposed_contents
            != [(
                PathBuf::from("/r/src/a.ts"),
                "export const a = 1;\n".to_string(),
            )]
        {
            bail!(
                "printf with escapes lost proposed content: {:?}",
                printf_nl.proposed_contents
            );
        }
        let echo_e = shell_write_analysis(
            "/r",
            r#"echo -e 'export const a = 1;\nexport const b = 2;' > src/a.ts"#,
        )?;
        if echo_e.proposed_contents
            != [(
                PathBuf::from("/r/src/a.ts"),
                "export const a = 1;\nexport const b = 2;\n".to_string(),
            )]
        {
            bail!(
                "echo -e lost proposed content: {:?}",
                echo_e.proposed_contents
            );
        }
        let py_with = shell_write_analysis(
            "/r",
            r#"python3 -c 'with open("src/a.ts", "w") as f: f.write("export const a = 1;")'"#,
        )?;
        if py_with.proposed_contents
            != [(
                PathBuf::from("/r/src/a.ts"),
                "export const a = 1;".to_string(),
            )]
        {
            bail!(
                "python with open() lost proposed content: {:?}",
                py_with.proposed_contents
            );
        }
        let mv_plain = shell_write_analysis("/r", "mv src/old.ts src/new.ts")?;
        if mv_plain.removed_paths != [PathBuf::from("/r/src/old.ts")] {
            bail!(
                "plain mv must mark source in removed_paths: {:?}",
                mv_plain.removed_paths
            );
        }
        let ps_dotnet = powershell_write_analysis(
            "/r",
            "[System.IO.File]::WriteAllText('src/a.ts', 'export const a = 1;')",
        )?;
        if ps_dotnet.proposed_contents
            != [(
                PathBuf::from("/r/src/a.ts"),
                "export const a = 1;".to_string(),
            )]
        {
            bail!(
                "PowerShell [System.IO.File]::WriteAllText lost proposed content: {:?}",
                ps_dotnet.proposed_contents
            );
        }

        for readonly in [
            "git status",
            "git diff src/a.ts",
            "npm test",
            "cargo test",
            "cat src/a.ts",
            "sed 's/a/b/' src/a.ts",
            "echo hi > /dev/null",
            r#"node -e "console.log('src/a.ts')""#,
            r#"python3 -c "print(open('src/a.ts').read())""#,
        ] {
            let got = shell_write_analysis("/r", readonly)?;
            if !got.targets.is_empty() || !got.problems.is_empty() {
                bail!(
                    "read-only command {readonly:?} unexpectedly matched targets={:?} problems={:?}",
                    got.targets,
                    got.problems
                );
            }
        }

        let ps = powershell_write_analysis("/r", "Set-Content -Path src/a.ts -Value 'x'")?;
        if ps.targets != [PathBuf::from("/r/src/a.ts")]
            || ps.proposed_contents != [(PathBuf::from("/r/src/a.ts"), "x".to_string())]
        {
            bail!(
                "unexpected PowerShell write analysis: {:?} {:?}",
                ps.targets,
                ps.proposed_contents
            );
        }
        let ps_pipe = powershell_write_analysis("/r", "'export const a = 1;' | Out-File src/a.ts")?;
        if ps_pipe.proposed_contents
            != [(
                PathBuf::from("/r/src/a.ts"),
                "export const a = 1;".to_string(),
            )]
        {
            bail!(
                "PowerShell | Out-File lost proposed content: {:?}",
                ps_pipe.proposed_contents
            );
        }
        let ps_var = powershell_write_analysis(
            "/r",
            "$f = 'src/a.ts'; Push-Location src; 'hi' > b.ts; Pop-Location; Set-Content -Path $f -Value 'y'",
        )?;
        if ps_var.targets != [PathBuf::from("/r/src/b.ts"), PathBuf::from("/r/src/a.ts")] {
            bail!(
                "unexpected PowerShell variable/location targets: {:?}",
                ps_var.targets
            );
        }
        if !powershell_write_analysis("/r", "Get-Content src/a.ts")?
            .targets
            .is_empty()
        {
            bail!("read-only PowerShell cmdlet unexpectedly matched targets");
        }
        Ok(())
    }
}
