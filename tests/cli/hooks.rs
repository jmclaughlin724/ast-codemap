mod antigravity;
mod claude;
mod codex;

use crate::support::Fixture;
use anyhow::{Result, bail};
use serde_json::{Value, json};

#[test]
fn removal_selection_checks_the_final_overlay_in_every_host() -> Result<()> {
    let f = Fixture::new()?;
    f.init()?;
    f.write("src/value.ts", "export const value = 1;")?;
    f.write("src-2/unused.ts", "export const unused = 2;")?;
    f.write(
        "caller.ts",
        "import { value } from './src/value'; export const answer = value + 1;",
    )?;
    f.write("pkg/provider.ts", "export const v = 4;")?;
    f.write("pkg-2/unused.ts", "export const other = 1;")?;
    f.write("tree/api.ts", "export const endpoint = 1;")?;
    f.write("tree/clients/user.ts", "import '../api';")?;
    f.write("resource.ts", "export const asset = 1;")?;
    f.write("migrate/entry.ts", "import '../resource';")?;
    f.write("excluded/.ignore", "ignored.ts\n")?;
    f.write("excluded/ignored.ts", "import './not-present';")?;
    f.write(".ignore", "container/hidden/\n")?;
    f.write(
        "nested/lib/item.ts",
        "import './data.json'; export const item = 3;",
    )?;
    f.write("nested/lib/data.json", "{}")?;
    f.write("ignored/opaque.ts", "export const hidden = 1;")?;
    f.write("ignored/caller.ts", "export const existing = 1;")?;
    f.write(".gitignore", "/ignored/\n")?;
    f.write("container/nested/existing.ts", "export const prior = 1;")?;
    f.write(
        "nested/main.ts",
        "import { item } from './lib/item'; export const total = item + 1;",
    )?;
    f.commit_all("Ada", "fixture")?;
    f.write(
        "pkg/local.ts",
        "import { v } from './provider'; export const result = v + 1;",
    )?;
    let root = f.root()?;
    std::os::unix::fs::symlink(root.join("src"), root.join("link"))?;
    let _: Value = f.json(&["index"])?;
    for host in ["claude", "codex", "antigravity", "hermes"] {
        for (step, (command, expected)) in [
            ("pwd", false),
            ("rm tree/api.ts tree/clients", true),
            ("rm -r tree/api.ts tree/clients", false),
            ("unlink tree/clients", true),
            ("git rm --cached tree/clients/user.ts && git rm -r tree", true),
            ("git rm --cached tree/clients/user.ts && git rm -rn tree", false),
            ("git rm -n --cached tree/clients/user.ts && git rm -r tree", false),
            ("git add pkg/local.ts && git rm -r pkg", true),
            ("rm src/value.ts; false && rm caller.ts", true),
            ("rm src/value.ts && rm absent.ts && rm caller.ts", true),
            ("rm src/value.ts; rm && rm caller.ts", true),
            ("rm src/value.ts; mv && rm caller.ts", true),
            ("rm src/value.ts; mkdir absent/sub && rm caller.ts", true),
            ("rm src/value.ts; mkdir -p absent/sub && rm caller.ts", false),
            ("rm src/value.ts; cd absent && rm ../caller.ts", true),
            ("cd absent; rm src/value.ts", true),
            ("cd absent && rm src/value.ts", false),
            ("cd \"$where\" && pwd", false),
            ("rm src/value.ts; cd \"$where\" && rm caller.ts", true),
            ("cd \"$where\"; rm src-2/unused.ts", true),
            ("rm src/value.ts && rm -f absent.ts && rm caller.ts", false),
            ("rm src/value.ts && mv absent.ts another.ts && rm caller.ts", true),
            ("mv ignored/opaque.ts visible.ts", true),
            (r#"python3 -c "import os; os.unlink('src/value.ts')""#, true),
            ("false && rm caller.ts; mv src/value.ts replacement.ts", true),
            ("rm src/value.ts && false && echo 'export const value = 3;' > src/value.ts", true),
            ("rm src/value.ts; test -f absent && rm caller.ts", true),
            ("false && rm src/value.ts", false),
            ("! false && rm src/value.ts", true),
            ("! true || rm src/value.ts", true),
            ("! true && rm src/value.ts", false),
            ("rm src/value.ts; [ -f absent ] && rm caller.ts", true),
            ("echo '{broken' > .ignore", true),
            (r#"python3 -c "from pathlib import Path; p=Path('src/value.ts'); p.rename('other.ts')""#, true),
            (r#"python3 -c "from pathlib import Path; p=Path('src/value.ts'); p.unlink()""#, true),
            (r#"python3 -c "print('ab'.replace('src/value.ts','unused.ts'))""#, false),
            ("true && rm src/value.ts", true),
            ("(false && rm caller.ts); rm src/value.ts", true),
            ("mv src-2 temp && mv caller.ts temp", true),
            ("mkdir output && mv caller.ts output", true),
            ("mv migrate container/hidden && rm .ignore", true),
            ("rm .ignore && mv migrate container/hidden", true),
            ("mv excluded renamed", false),
            ("echo 'src/value.ts' > .ignore", true),
            (r#"python3 -c "from pathlib import Path; dst='else.ts'; Path('src/value.ts').rename(dst)""#, true),
            (r#"python3 -c "from pathlib import Path; Path('src/value.ts').replace('else.ts')""#, true),
            (r#"python3 -c "from pathlib import Path; Path('src-2/unused.ts').rename('other.ts')""#, false),
            ("rm src/value.ts", true),
            ("unlink ./src/value.ts", true),
            ("rm src/VALUE.ts", root.join("src/VALUE.ts").try_exists()?),
            ("echo 'export const value = 2;' > src/value.ts && rm src-2/../src/value.ts", true),
            ("cd src && rm ./value.ts", true),
            ("rm -rf -- src", true),
            ("rm -r src-2 src", true),
            ("git rm -r -- src", true),
            ("git rm -r -- pkg", true),
            ("git -C pkg rm -- provider.ts", true),
            ("git rm -r -- pkg-2 pkg", true),
            ("git rm -r -- pkg-2", false),
            ("git rm -r --cached pkg", false),
            ("git rm -rn -- pkg", false),
            ("rm -r pkg", false),
            ("rm src/value.ts || echo 'export const value = 3;' > src/value.ts", true),
            ("rm src/value.ts || rm caller.ts", true),
            ("rm src/value.ts && echo 'export const value = 3;' > src/value.ts", false),
            ("mv src renamed && echo 'import { value } from \"./renamed/value\"; export const answer = value + 1;' > caller.ts", false),
            ("mv src renamed", true),
            ("mv nested moved", false),
            ("mv nested intermediate && mv intermediate final && echo 'import \"./final/main\";' > entry.ts", false),
            ("mv nested intermediate && mv nested again", true),
            ("mv nested container", true),
            ("mv nested link", true),
            ("mv ignored visible", true),
            ("! rm src/value.ts && echo 'export const value = 3;' > src/value.ts", true),
            ("! test -e unused && echo ok", false),
            ("mv nested nested/lib", true),
            ("mv nested renamed && echo 'import { total } from \"./renamed/main\"; export const y=total+1;' > entry.ts", false),
            ("mv nested renamed && echo 'import { total } from \"./nested/main\"; export const y=total+1;' > entry.ts", true),
            ("mv src link", true),
            ("git rm --sparse -r pkg", true),
            ("git -C src rm -n -- value.ts", false),
            ("if test -f caller.ts; then rm src/value.ts; else echo 'export const value = 4;' > src/value.ts; fi", true),
            ("if test -f caller.ts; then echo ok; fi", false),
            ("pwd || echo failed", false),
            ("git rm --cached src/value.ts", false),
            ("git rm --dry-run src/value.ts", false),
            ("git rm --pathspec-from-file=targets", true),
            ("git -C \"$where\" rm src/value.ts", true),
            ("git rm 'src/*.ts'", true),
            ("git mv src/value.ts \"$dest\"", true),
            ("git mv -n src/value.ts other.ts", false),
            ("rm -r .", true),
            ("rm \"$target\"", true),
            ("rm -r src-2", false),
            ("rm link", false),
            ("rm src/value.ts && printf 'export const value = 2;' > src/value.ts", false),
            ("printf 'export const value = 2;' > src/value.ts && rm src/value.ts", true),
            ("rm -r src && mkdir src && echo 'export const value = 2;' > src/value.ts", false),
            ("mv src/value.ts replacement.ts", true),
            ("mv src/value.ts replacement.ts && echo 'import { value } from \"./replacement\"; export const answer = value + 1;' > caller.ts", false),
            ("rm src/value.ts caller.ts", false),
            ("rm src/value.ts && mv src-2/unused.ts absent/new.ts && rm caller.ts", true),
            ("rm src/value.ts && cp src-2/unused.ts absent/new.ts && rm caller.ts", true),
            ("rm src/value.ts && echo x > absent/new.ts && rm caller.ts", true),
            ("rm src/value.ts && echo x | tee absent/new.ts && rm caller.ts", true),
            ("rm src/value.ts && mv -n caller.ts ignored/caller.ts", true),
            ("rm src/value.ts && mv --no-clobber caller.ts ignored/caller.ts", true),
            ("rm src/value.ts && mv -fn caller.ts ignored/caller.ts", true),
            ("rm src/value.ts && mv -nf caller.ts ignored/caller.ts", false),
            ("rm src/value.ts && mv -n caller.ts ignored/fresh.ts", false),
            ("rm src/value.ts && mv -i caller.ts ignored/caller.ts", true),
            ("rm src/value.ts && git mv caller.ts ignored/caller.ts", true),
            ("rm src/value.ts && git mv -f caller.ts ignored/caller.ts", false),
            ("rm src/value.ts && git rm -f --cached src-2/unused.ts && git rm -f src-2/unused.ts caller.ts", true),
            ("rm src/value.ts && git rm -f --cached src-2/unused.ts && git rm -f --ignore-unmatch src-2/unused.ts caller.ts", false),
            ("rm src/value.ts && git rm -rf --cached pkg-2 && git rm -rf pkg-2 caller.ts", true),
            ("rm src/value.ts && echo '// mod' >> caller.ts && git rm caller.ts", true),
            (r#"python3 -c "from pathlib import Path; p = Path('src/value.ts'); q = p; q.rename('new.ts')""#, true),
            (r#"python3 -c "from pathlib import Path; p = q = Path('src/value.ts'); q.unlink()""#, true),
            (r#"python3 -c "from pathlib import Path; d = Path('src'); (d / 'value.ts').unlink()""#, true),
            (r#"python3 -c "from pathlib import Path as P; P('src/value.ts').unlink()""#, true),
            (r#"python3 -c "from os import unlink; unlink('src/value.ts')""#, true),
            (r#"python3 -c "import shutil; shutil.rmtree('src')""#, true),
            (r#"python3 -c "from pathlib import Path; p, q = Path('src/value.ts'), Path('src-2/unused.ts'); q.rename('ok.ts')""#, false),
            (r#"python3 -c "from pathlib import Path; dst = 'else.ts'; Path('src-2/unused.ts').rename(dst)""#, false),
        ].into_iter().enumerate() {
            let id = format!("{host}-{step}");
            let payload = match host {
                "hermes" => json!({"cwd":root,"session_id":id,"tool_name":"terminal","args":{"command":command}}),
                "antigravity" => json!({"cwd":root,"conversationId":id,"stepIdx":step,"artifactDirectoryPath":f.home.path(),"hookEventName":"PreToolUse","toolCall":{"id":id,"name":"run_command","args":{"CommandLine":command}}}),
                _ => {
                    let mut event = json!({"cwd":root,"session_id":id,"transcript_path":"/t","permission_mode":"default","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":command},"tool_use_id":id});
                    if host == "codex" {
                        event["turn_id"] = json!(id);
                        event["model"] = json!("test");
                    }
                    event
                }
            };
            let result = f.codemap(&["hook", "--agent", host, "pre-edit"], &payload.to_string())?;
            if !result.status.success() {
                bail!("{host} {command}: {}", String::from_utf8_lossy(&result.stderr));
            }
            let output: Value = if result.stdout.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&result.stdout)?
            };
            let denied = match host {
                "hermes" => output["action"] == "block",
                "antigravity" => output["decision"] == "deny",
                _ => output["hookSpecificOutput"]["permissionDecision"] == "deny",
            };
            assert_eq!(denied, expected, "{host} {command}: {output}");
            if command == "rm src/value.ts" {
                assert!(output.to_string().contains("caller.ts"), "{host}: {output}");
            }
        }
    }
    assert!(root.join("src/value.ts").exists());
    Ok(())
}
