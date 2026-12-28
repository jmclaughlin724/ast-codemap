pub mod hook_input;
pub mod lsp;
pub mod mcp;
pub mod release;

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

use anyhow::{Result, anyhow, bail};
use codemap::{
    generated::claude_code_hooks::SyncHookJsonOutput, history::HistoryReport,
    inventory::SyncReport, render::FileContext,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tempfile::TempDir;

pub fn codemap_bin() -> PathBuf {
    std::env::var_os("CODEMAP_TEST_BINARY")
        .or_else(|| std::env::var_os("CARGO_BIN_EXE_codemap"))
        .map_or_else(
            || PathBuf::from(env!("CARGO_BIN_EXE_codemap")),
            PathBuf::from,
        )
}

pub struct Fixture {
    pub repo: TempDir,
    pub home: TempDir,
}

impl Fixture {
    pub fn new() -> Result<Fixture> {
        let f = Fixture {
            repo: TempDir::new()?,
            home: TempDir::new()?,
        };
        std::fs::write(f.home.path().join("empty.gitconfig"), "")?;
        f.git_as("Ada", &["init", "-q", "-b", "main"])?;
        Ok(f)
    }

    pub fn root(&self) -> Result<PathBuf> {
        Ok(dunce::canonicalize(self.repo.path())?)
    }

    pub fn write(&self, rel: &str, text: &str) -> Result<()> {
        let path = self.repo.path().join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, text)?;
        Ok(())
    }

    pub fn isolate<'c>(&self, cmd: &'c mut Command) -> &'c mut Command {
        cmd.current_dir(self.repo.path())
            .env("HOME", self.home.path())
            .env("USERPROFILE", self.home.path())
            .env_remove("XDG_CACHE_HOME")
            .env_remove("CLAUDE_PROJECT_DIR")
            .env_remove("CODEMAP_PROJECT_DIR")
            .env_remove("PLUGIN_ROOT")
            .env(
                "GIT_CONFIG_GLOBAL",
                self.home.path().join("empty.gitconfig"),
            )
            .env("GIT_CONFIG_NOSYSTEM", "1")
    }

    pub fn git_as(&self, author: &str, args: &[&str]) -> Result<()> {
        self.git_in(self.repo.path(), author, args)
    }

    pub fn git_in(&self, dir: &Path, author: &str, args: &[&str]) -> Result<()> {
        let email = format!("{}@example.com", author.to_lowercase());
        let out = self
            .isolate(&mut Command::new("git"))
            .current_dir(dir)
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .env("GIT_AUTHOR_NAME", author)
            .env("GIT_AUTHOR_EMAIL", &email)
            .env("GIT_COMMITTER_NAME", author)
            .env("GIT_COMMITTER_EMAIL", &email)
            .output()?;
        if !out.status.success() {
            bail!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        }
        Ok(())
    }

    pub fn init(&self) -> Result<()> {
        self.init_in(self.repo.path())
    }

    pub fn init_in(&self, dir: &Path) -> Result<()> {
        let out = self.codemap_in(dir, &["init"], "")?;
        if !out.status.success() {
            bail!("codemap init: {}", String::from_utf8_lossy(&out.stderr));
        }
        Ok(())
    }

    pub fn commit_all(&self, author: &str, message: &str) -> Result<()> {
        self.git_as(author, &["add", "-A"])?;
        self.git_as(author, &["commit", "-q", "-m", message])
    }

    pub fn codemap(&self, args: &[&str], stdin: &str) -> Result<Output> {
        self.codemap_in(self.repo.path(), args, stdin)
    }

    pub fn codemap_in(&self, dir: &Path, args: &[&str], stdin: &str) -> Result<Output> {
        let mut child = self
            .isolate(&mut Command::new(codemap_bin()))
            .current_dir(dir)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("missing child stdin"))?
            .write_all(stdin.as_bytes())?;
        Ok(child.wait_with_output()?)
    }

    pub fn json<T: DeserializeOwned>(&self, args: &[&str]) -> Result<T> {
        self.json_in(self.repo.path(), args)
    }

    pub fn json_in<T: DeserializeOwned>(&self, dir: &Path, args: &[&str]) -> Result<T> {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let out = self.codemap_in(dir, &all, "")?;
        if !out.status.success() {
            bail!("codemap {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        }
        Ok(serde_json::from_slice(&out.stdout)?)
    }

    pub fn claude_hook<I: Serialize>(
        &self,
        action: &str,
        input: &I,
    ) -> Result<Option<SyncHookJsonOutput>> {
        let out = self.codemap(&["hook", action], &serde_json::to_string(input)?)?;
        if !out.status.success() {
            bail!("hook {action}: {}", String::from_utf8_lossy(&out.stderr));
        }
        if out.stdout.is_empty() {
            Ok(None)
        } else {
            Ok(Some(serde_json::from_slice(&out.stdout)?))
        }
    }
}

pub fn typescript() -> Result<Fixture> {
    let f = Fixture::new()?;
    f.write(
        "package.json",
        r#"{"name":"fixture","packageManager":"pnpm@9.0.0","scripts":{"test":"vitest"},"exports":{".":"./src/a.ts","./db":"./src/db/query.ts"}}"#,
    )?;
    f.init()?;
    let config = std::fs::read_to_string(f.repo.path().join(".codemap.toml"))?;
    f.write(
        ".codemap.toml",
        &format!(
            "{}\n[[boundaries]]\nname = \"ui-no-db\"\nfrom = [\"src/ui/**\"]\ndeny = [\"src/db/**\"]\n",
            config.replace("boundaries = []\n", "")
        ),
    )?;
    f.write(".gitattributes", "src/gen/** linguist-generated\n")?;
    f.write(".github/CODEOWNERS", "* @org/all\n/src/db/ @org/db\n")?;
    f.write(
        "src/a.ts",
        "import { b } from \"./b\";\nexport const a = (): number => b;\nexport function twice(): number {\n  return a() * 2;\n}\n",
    )?;
    f.write(
        "src/b.ts",
        "import { a } from \"./a\";\nexport const b = 1;\nexport function useA(): number {\n  return a();\n}\n",
    )?;
    f.write(
        "src/t1.ts",
        "import type { T2 } from \"./t2\";\nexport type T1 = { x: T2 };\n",
    )?;
    f.write(
        "src/t2.ts",
        "import type { T1 } from \"./t1\";\nexport type T2 = { y?: T1 };\n",
    )?;
    f.write(
        "src/ui/view.ts",
        "import { query } from \"../db/query\";\nimport { gone } from \"./missing\";\nexport const view = [query, gone];\n",
    )?;
    f.write("src/db/query.ts", "export const query = 1;\n")?;
    f.write(
        "src/a.test.ts",
        "import { a } from \"./a\";\ntest(\"a\", () => { a(); });\n",
    )?;
    f.write("src/gen/schema.ts", "export const schema = {};\n")?;
    f.commit_all("Ada", "initial")?;
    Ok(f)
}

pub fn imports_of(context: &FileContext) -> Vec<&str> {
    context.imports.iter().map(|d| d.path.as_str()).collect()
}

pub fn two_commits_of_src_and_docs(f: &Fixture) -> Result<()> {
    f.write("src/b.ts", "export const b = 1;\n")?;
    f.write(
        "src/a.ts",
        "import { b } from \"./b\";\nexport const a = b;\n",
    )?;
    f.write("docs/d.ts", "export const d = 1;\n")?;
    f.commit_all("Ada", "one")?;
    f.write(
        "src/a.ts",
        "import { b } from \"./b\";\nexport const a = b + 1;\n",
    )?;
    f.commit_all("Ada", "two")
}

#[derive(Deserialize)]
pub struct IndexOutput {
    pub index: SyncReport,
    pub history: HistoryReport,
    #[serde(rename = "database")]
    _database: String,
}

#[cfg(unix)]
pub struct ModeGuard(pub PathBuf);

#[cfg(unix)]
impl Drop for ModeGuard {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        if let Err(err) = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755))
        {
            eprintln!(
                "failed restoring permissions on {}: {err}",
                self.0.display()
            );
        }
    }
}
