use crate::support::Fixture;
use crate::support::typescript;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codemap::generated::antigravity_hooks::AntigravityPreToolUseDecision;
use codemap::generated::antigravity_hooks::AntigravityPreToolUseOutput;
use codemap::generated::claude_code_hooks::SyncHookJsonOutputHookSpecificOutput;
use codemap::render::BoundaryViolation;
use codemap::render::Diagnostics;
use codemap::render::FileContext;
use codemap::render::Impact;
use codemap::render::ProjectInfo;
use codemap::render::UnresolvedImport;

#[test]
fn reexport_impact_matches_consumed_and_exposed_names() -> Result<()> {
    for (rename, import, other) in [
        ("{ A as B }", "{ B }", "{ A }"),
        ("{ A as default }", "B", "{ A }"),
        ("*", "{ A }", "{ Z }"),
    ] {
        let f = Fixture::new()?;
        f.init()?;
        f.write("owner.ts", "export const A = 1;")?;
        f.write("first.ts", "export { A } from './owner';")?;
        f.write("second.ts", &format!("export {rename} from './first';"))?;
        f.write("user.ts", &format!("import {import} from './second';"))?;
        f.write("other.ts", &format!("import {other} from './second';"))?;
        f.write("unused.ts", "export { Z } from './first';")?;
        let impact = || f.json::<Impact>(&["impact", "owner.ts"]);
        let reached = impact()?;
        let names: Vec<_> = reached.dependents.iter().map(|d| d.path.as_str()).collect();
        assert!(names.contains(&"user.ts"), "{rename}: {names:?}");
        assert!(!names.contains(&"unused.ts"));
        if rename != "*" {
            assert!(!names.contains(&"other.ts"));
        }
        f.json::<crate::support::IndexOutput>(&["index", "--full"])?;
        assert_eq!(impact()?, reached);
    }
    Ok(())
}

#[test]
fn jsx_composition_matches_proposed_and_persisted_alias_diagnostics() -> Result<()> {
    use codemap::hooks::policy::ProposedFileArg;

    let f = Fixture::new()?;
    f.init()?;
    let path = "button.tsx";
    for (body, allowed) in [
        (
            "export function Button(p) { return p.hidden ? null : <Base data-slot='button' {...p} />; }",
            true,
        ),
        (
            "export const { name: Button } = p => <Base {...p} />;",
            false,
        ),
        (
            "export function Button({disabled, children}) { return <Base disabled={disabled}>{children}</Base>; }",
            true,
        ),
        (
            "export function Button(p) { return <Base disabled={other.disabled} />; }",
            false,
        ),
        (
            "export const Button = p => false && <Base {...p} />;",
            false,
        ),
        (
            "export const Button = p => true ? null : <Base {...p} />;",
            false,
        ),
        (
            "export function Button(p) { return null; return <Base {...p} />; }",
            false,
        ),
        (
            "export function Button(p) { if (p.hidden) return null; return <Base {...p} />; }",
            true,
        ),
    ] {
        let source = format!("import {{ Button as Base }} from 'external-controls';\n{body}");
        let request = serde_json::to_string(&[ProposedFileArg::Write {
            path: path.into(),
            content: source.clone(),
        }])?;
        let proposed = f.codemap(&["check", "--json", "--stdin-json"], &request)?;
        f.write(path, &source)?;
        let checked = f.codemap(&["check", "--json", path], "")?;
        for response in [proposed, checked] {
            let report: serde_json::Value = serde_json::from_slice(&response.stdout)?;
            assert_eq!(response.status.success(), allowed, "{source}: {report}");
            assert_eq!(report["ok"], allowed, "{source}: {report}");
            if !allowed {
                assert_eq!(report["diagnostics"][0]["code"], "codemap/alias");
            }
        }
        let report: Diagnostics = f.json(&["diagnostics"])?;
        assert!(
            report.page.coverage_complete && !report.truncated && report.parse_errors.is_empty()
        );
        assert_eq!(report.indirections.len(), usize::from(!allowed), "{source}");
        if let Some(finding) = report.indirections.first() {
            assert_eq!(finding.path, path);
            assert_eq!(finding.kind, "alias");
            assert_eq!(finding.name, "Button");
        }
    }
    Ok(())
}

#[test]
fn typescript_diagnostics_distinguish_load_time_cycles_boundaries_and_unresolved_imports()
-> Result<()> {
    let f = typescript()?;
    let d: Diagnostics = f.json(&["diagnostics"])?;
    if d.import_cycles != vec![vec!["src/a.ts".to_string(), "src/b.ts".to_string()]] {
        bail!(
            "type-only t1 <-> t2 is not a load-time cycle: {:?}",
            d.import_cycles
        );
    }
    if d.boundary_violations
        != vec![BoundaryViolation {
            rule: "ui-no-db".to_string(),
            from: "src/ui/view.ts".to_string(),
            to: "src/db/query.ts".to_string(),
            line: 1,
            chain: Vec::new(),
        }]
    {
        bail!(
            "unexpected boundary_violations: {:?}",
            d.boundary_violations
        );
    }
    if d.unresolved_imports
        != vec![UnresolvedImport {
            path: "src/ui/view.ts".to_string(),
            specifier: "./missing".to_string(),
            line: 2,
        }]
    {
        bail!("unexpected unresolved_imports: {:?}", d.unresolved_imports);
    }
    if !d.codeowners_errors.is_empty() {
        bail!("unexpected codeowners_errors: {:?}", d.codeowners_errors);
    }
    Ok(())
}

#[test]
fn incremental_js_sync_and_mcp_stay_accurate_on_file_create_and_delete() -> Result<()> {
    let f = Fixture::new()?;
    f.write("a.ts", "import { b } from './b';\nexport const a = b;\n")?;
    f.write("x.ts", "import { c } from './c';\nexport const x = c;\n")?;
    f.write("c.ts", "export const c = 1;\n")?;
    f.init()?;
    f.commit_all("Ada", "t0")?;

    let d0: Diagnostics = f.json(&["diagnostics"])?;
    if d0.unresolved_imports
        != vec![UnresolvedImport {
            path: "a.ts".to_string(),
            specifier: "./b".to_string(),
            line: 1,
        }]
    {
        bail!("unexpected initial unresolved: {:?}", d0.unresolved_imports);
    }

    f.write("b.ts", "export const b = 2;\n")?;
    std::fs::remove_file(f.repo.path().join("c.ts"))?;

    let d1: Diagnostics = f.json(&["diagnostics"])?;
    if d1.unresolved_imports
        != vec![UnresolvedImport {
            path: "x.ts".to_string(),
            specifier: "./c".to_string(),
            line: 1,
        }]
    {
        bail!("unexpected updated unresolved: {:?}", d1.unresolved_imports);
    }
    let b: FileContext = f.json(&["context", "b.ts"])?;
    if b.dependents.first().map(|d| d.path.as_str()) != Some("a.ts") {
        bail!("unexpected b dependents: {:?}", b.dependents);
    }
    let x: FileContext = f.json(&["context", "x.ts"])?;
    if !x.imports.is_empty() {
        bail!("unexpected x imports: {:?}", x.imports);
    }
    if x.unresolved_imports
        != vec![UnresolvedImport {
            path: "x.ts".to_string(),
            specifier: "./c".to_string(),
            line: 1,
        }]
    {
        bail!("unexpected x unresolved: {:?}", x.unresolved_imports);
    }
    Ok(())
}

#[test]
fn javascript_files_oxc_cannot_fully_read_are_reported_without_failing_the_sync() -> Result<()> {
    let f = Fixture::new()?;
    f.write("src/ok.ts", "export const ok = 1;\n")?;
    f.write("src/Legacy.JS", "export const legacy = 1;\n")?;
    f.write(
        "src/fatal.js",
        "// @flow\nexport type T = {| a: number |};\n",
    )?;
    f.write("src/recovered.js", "// @flow\nexport const n = 1_000_;\n")?;
    f.write(
        "src/separator.js",
        "export const n = 1_000_;\nexport const ok = 1;\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let d: Diagnostics = f.json(&["diagnostics"])?;
    let unparsed: Vec<(&str, &str)> = d
        .unparsed_files
        .iter()
        .map(|u| (u.path.as_str(), u.reason.as_str()))
        .collect();
    if unparsed.len() != 3
        || !unparsed.contains(&("src/fatal.js", "flow"))
        || !unparsed.contains(&("src/recovered.js", "flow"))
        || !unparsed.iter().any(|(path, reason)| {
            *path == "src/Legacy.JS" && reason.starts_with("Unknown file extension")
        })
    {
        bail!("unexpected unparsed_files: {unparsed:?}");
    }
    let recovered: Vec<(&str, u32)> = d
        .parse_errors
        .iter()
        .map(|r| (r.path.as_str(), r.line))
        .collect();
    if recovered != [("src/separator.js", 1)] {
        bail!("expected the recovered error in src/separator.js: {recovered:?}");
    }
    let ctx: FileContext = f.json(&["context", "src/separator.js"])?;
    if !ctx.parsed {
        bail!("src/separator.js must stay indexed: {ctx:?}");
    }
    Ok(())
}

#[test]
fn workspace_exports_limit_the_subpaths_an_import_reaches() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "packages/ui/package.json",
        r#"{"name":"@acme/ui","exports":{".":"./src/index.ts"}}"#,
    )?;
    f.write("packages/ui/src/index.ts", "export const token = 1;\n")?;
    f.write(
        "packages/ui/internal/secret.ts",
        "export const secret = 2;\n",
    )?;
    f.write("packages/open/package.json", r#"{"name":"@acme/open"}"#)?;
    f.write("packages/open/lib/util.ts", "export const util = 3;\n")?;
    f.write("packages/app/package.json", r#"{"name":"@acme/app"}"#)?;
    f.write(
        "packages/app/src/main.ts",
        "import { token } from '@acme/ui';\nimport { secret } from '@acme/ui/internal/secret';\nimport { util } from '@acme/open/lib/util';\nexport const all = [token, secret, util];\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let ctx: FileContext = f.json(&["context", "packages/app/src/main.ts"])?;
    let imports: Vec<&str> = ctx.imports.iter().map(|d| d.path.as_str()).collect();
    if !imports.contains(&"packages/ui/src/index.ts")
        || !imports.contains(&"packages/open/lib/util.ts")
        || imports.contains(&"packages/ui/internal/secret.ts")
    {
        bail!("unexpected workspace imports: {imports:?}");
    }
    Ok(())
}

#[test]
fn a_tsconfig_the_resolver_cannot_load_is_an_index_note() -> Result<()> {
    let f = Fixture::new()?;
    f.write("tsconfig.json", r#"{"extends":"./missing.json"}"#)?;
    f.write("src/a.ts", "export const a = 1;\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let d: Diagnostics = f.json(&["diagnostics"])?;
    if !d
        .page
        .index_notes
        .iter()
        .any(|n| n.starts_with("tsconfig files the resolver could not load: tsconfig.json"))
    {
        bail!(
            "expected a note for tsconfig.json: {:?}",
            d.page.index_notes
        );
    }
    Ok(())
}

#[test]
fn a_package_json_that_does_not_parse_is_an_index_note() -> Result<()> {
    let f = Fixture::new()?;
    f.write("packages/broken/package.json", "{ not json")?;
    f.write("packages/broken/src/a.ts", "export const a = 1;\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let d: Diagnostics = f.json(&["diagnostics"])?;
    if !d.page.index_notes.iter().any(|n| {
        n.starts_with("package.json files that could not be read: packages/broken/package.json")
    }) {
        bail!(
            "expected a note for packages/broken/package.json: {:?}",
            d.page.index_notes
        );
    }
    Ok(())
}

#[test]
fn js_workspace_packages_resolve_without_node_modules_in_impact() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "packages/shared/package.json",
        r#"{"name":"@acme/shared","exports":{".":"./src/index.ts"}}"#,
    )?;
    f.write("packages/shared/src/index.ts", "export const token = 42;\n")?;
    f.write("packages/app/package.json", r#"{"name":"@acme/app"}"#)?;
    f.write(
        "packages/app/src/main.ts",
        "import { token } from '@acme/shared';\nexport const run = () => token;\n",
    )?;
    f.write(
        "packages/app/src/main.test.ts",
        "import { run } from './main';\ntest('run', () => { run(); });\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let imp: Impact = f.json(&["impact", "packages/shared/src/index.ts"])?;
    if imp.total_dependents != 2
        || imp.direct_dependents != 1
        || imp.total_tests != 1
        || imp.tests != vec!["packages/app/src/main.test.ts".to_string()]
    {
        bail!("unexpected workspace impact: {imp:?}");
    }
    Ok(())
}

#[test]
fn jest_default_test_match_marks_tests_in_packages_that_depend_on_jest() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "packages/rules/package.json",
        r#"{"name":"rules","devDependencies":{"jest":"^30.0.0"}}"#,
    )?;
    f.write("packages/rules/src/rule.ts", "export const rule = 1;\n")?;
    f.write(
        "packages/rules/__tests__/shared-utils.ts",
        "export function testRule(name: string, rule: number): void {\n  void name;\n  void rule;\n}\n",
    )?;
    f.write(
        "packages/rules/__tests__/Rule-test.ts",
        "import { rule } from '../src/rule';\nimport { testRule } from './shared-utils';\ntestRule('rule', rule);\n",
    )?;
    f.write("packages/plain/package.json", r#"{"name":"plain"}"#)?;
    f.write("packages/plain/src/value.ts", "export const value = 1;\n")?;
    f.write(
        "packages/plain/__tests__/uses-value.ts",
        "import { value } from '../src/value';\nexport const twice = value * 2;\n",
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let with_jest: Impact = f.json(&["impact", "packages/rules/src/rule.ts"])?;
    if with_jest.tests != vec!["packages/rules/__tests__/Rule-test.ts".to_string()] {
        bail!("unexpected tests in a jest package: {with_jest:?}");
    }
    let without_jest: Impact = f.json(&["impact", "packages/plain/src/value.ts"])?;
    if without_jest.total_dependents != 1 || !without_jest.tests.is_empty() {
        bail!("a package without jest gained tests: {without_jest:?}");
    }
    Ok(())
}

#[test]
fn jest_extglob_repetition_static_config_and_dynamic_config_note() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "packages/extglob/package.json",
        r#"{"name":"extglob","devDependencies":{"jest":"^30.0.0"}}"#,
    )?;
    f.write("packages/extglob/src/util.ts", "export const u = 1;\n")?;
    f.write(
        "packages/extglob/src/util.spectest.ts",
        "import { u } from './util';\nexport const run = u;\n",
    )?;
    f.write(
        "packages/custom/package.json",
        r#"{"name":"custom","devDependencies":{"jest":"^30.0.0"},"jest":{"roots":["<rootDir>/checks"],"testMatch":["<rootDir>/checks/**/*.check.ts"],"testPathIgnorePatterns":["/ignored/"]}}"#,
    )?;
    f.write("packages/custom/src/lib.ts", "export const v = 2;\n")?;
    f.write(
        "packages/custom/checks/lib.check.ts",
        "import { v } from '../src/lib';\nexport const ok = v;\n",
    )?;
    f.write(
        "packages/custom/checks/ignored/skip.check.ts",
        "import { v } from '../../src/lib';\nexport const skip = v;\n",
    )?;
    f.write(
        "packages/custom/src/lib.test.ts",
        "import { v } from './lib';\nexport const notSelected = v;\n",
    )?;
    f.write(
        "packages/jsoncfg/package.json",
        r#"{"name":"jsoncfg","devDependencies":{"jest":"^30.0.0"}}"#,
    )?;
    f.write(
        "packages/jsoncfg/jest.config.json",
        r#"{"testRegex":"\\.verify\\.ts$"}"#,
    )?;
    f.write("packages/jsoncfg/src/core.ts", "export const c = 3;\n")?;
    f.write(
        "packages/jsoncfg/src/core.verify.ts",
        "import { c } from './core';\nexport const verified = c;\n",
    )?;
    f.write(
        "packages/dynamic/package.json",
        r#"{"name":"dynamic","devDependencies":{"jest":"^30.0.0"}}"#,
    )?;
    f.write(
        "packages/dynamic/jest.config.js",
        "module.exports = { testMatch: ['**/*.spec.ts'] };\n",
    )?;
    f.write("packages/dynamic/src/d.ts", "export const d = 4;\n")?;
    f.init()?;
    f.commit_all("Ada", "initial")?;

    let extglob: Impact = f.json(&["impact", "packages/extglob/src/util.ts"])?;
    if extglob.tests != vec!["packages/extglob/src/util.spectest.ts".to_string()] {
        bail!("expected +(spec|test) repetition match: {extglob:?}");
    }
    let custom: Impact = f.json(&["impact", "packages/custom/src/lib.ts"])?;
    if custom.tests != vec!["packages/custom/checks/lib.check.ts".to_string()] {
        bail!("expected package.json jest testMatch/roots/ignore match: {custom:?}");
    }
    let jsoncfg: Impact = f.json(&["impact", "packages/jsoncfg/src/core.ts"])?;
    if jsoncfg.tests != vec!["packages/jsoncfg/src/core.verify.ts".to_string()] {
        bail!("expected jest.config.json testRegex match: {jsoncfg:?}");
    }
    let diag: Diagnostics = f.json(&["diagnostics"])?;
    if !diag.page.index_notes.iter().any(|n| {
        n.contains("packages/dynamic/jest.config.js") && n.contains("cannot be read statically")
    }) {
        bail!(
            "expected index note for dynamic jest.config.js: {:?}",
            diag.page.index_notes
        );
    }
    Ok(())
}

#[test]
fn js_workspace_with_empty_member_package_json_is_discovered() -> Result<()> {
    let f = Fixture::new()?;
    let root = f.root()?;
    f.write(
        "package.json",
        "{\"name\":\"root\",\"workspaces\":[\"packages/*\"]}\n",
    )?;
    f.write(
        "packages/shared/package.json",
        "{\"name\":\"@demo/shared\",\"main\":\"./index.ts\"}\n",
    )?;
    f.write("packages/app/src/index.ts", "export const ready = true;\n")?;
    f.init()?;
    let idx = f.codemap(&["index"], "")?;
    if !idx.status.success() {
        bail!("index failed: {}", String::from_utf8_lossy(&idx.stderr));
    }

    let shared_src = "export const token = 'ok';\n";
    let app_src = "import { token } from '@demo/shared';\nexport const out = `${token}!`;\n";
    f.write("packages/shared/index.ts", shared_src)?;
    f.write("packages/app/src/index.ts", app_src)?;
    let post = serde_json::json!({
        "hookEventName": "PostToolUse",
        "cwd": root,
        "conversationId": "conv-ws",
        "stepIdx": 1,
        "result": "ok",
        "toolCall": {
            "id": "call-shared",
            "name": "write_file",
            "args": {
                "Path": root.join("packages/shared/index.ts"),
                "Content": shared_src
            }
        }
    });
    let out1 = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&post)?,
    )?;
    if !out1.status.success() || !out1.stderr.is_empty() {
        bail!(
            "post-edit shared failed or emitted stderr: status={} stderr={}",
            out1.status,
            String::from_utf8_lossy(&out1.stderr)
        );
    }
    let post2 = serde_json::json!({
        "hookEventName": "PostToolUse",
        "cwd": root,
        "conversationId": "conv-ws",
        "stepIdx": 2,
        "result": "ok",
        "toolCall": {
            "id": "call-app",
            "name": "edit_file",
            "args": {
                "Path": root.join("packages/app/src/index.ts"),
                "Target": "export const ready = true;",
                "Replacement": app_src
            }
        }
    });
    let out2 = f.codemap(
        &["hook", "--agent", "antigravity", "post-edit"],
        &serde_json::to_string(&post2)?,
    )?;
    if !out2.status.success() || !out2.stderr.is_empty() {
        bail!(
            "post-edit app failed or emitted stderr: status={} stderr={}",
            out2.status,
            String::from_utf8_lossy(&out2.stderr)
        );
    }
    let db_path = root
        .join(".codemap")
        .join(format!("index-v{}.sqlite3", codemap::store::SCHEMA_VERSION));
    {
        let store = codemap::store::Store::open(&db_path)?;
        let target: Option<String> = store.conn().query_row(
            "SELECT i.target FROM imports i JOIN files f ON f.id = i.src WHERE f.path = 'packages/app/src/index.ts' AND i.specifier = '@demo/shared'",
            [],
            |r| r.get(0),
        )?;
        if target.as_deref() != Some("packages/shared/index.ts") {
            bail!(
                "Antigravity post-edit did not resolve @demo/shared in SQLite before subsequent query: {target:?}"
            );
        }
    }
    let ctx: FileContext = f.json(&["context", "packages/app/src/index.ts"])?;
    if !ctx
        .imports
        .iter()
        .any(|d| d.path == "packages/shared/index.ts")
    {
        bail!(
            "workspace member @demo/shared not resolved via build_js_workspaces_from_db: {:?}",
            ctx.imports
        );
    }
    Ok(())
}

#[test]
fn ts_import_type_propagates_to_impact_but_excluded_from_cycles() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "src/a.ts",
        "import type { B } from './b';\nexport type A = { b?: B };\n",
    )?;
    f.write(
        "src/b.ts",
        "import { type A } from './a';\nexport type B = { a?: A };\n",
    )?;
    f.init()?;
    let diag: Diagnostics = f.json(&["diagnostics"])?;
    if !diag.import_cycles.is_empty() {
        bail!(
            "type-only imports must be excluded from cycles: {:?}",
            diag.import_cycles
        );
    }
    let imp: Impact = f.json(&["impact", "src/b.ts"])?;
    if imp.total_dependents != 1 || !imp.dependents.iter().any(|d| d.path == "src/a.ts") {
        bail!(
            "type-only imports must still propagate into impact blast radius: {:?}",
            imp
        );
    }
    Ok(())
}

#[test]
fn package_json_bin_string_inside_scripts_does_not_trigger_bin_error() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "package.json",
        "{\"workspaces\":{\"packages\":[\"packages/*\"]},\"scripts\":{\"build\":\"echo \\\"bin\\\"\"}\n}\n",
    )?;
    f.write("packages/a/index.ts", "export const a = 1;\n")?;
    f.commit_all("Ada", "init")?;
    f.init()?;
    let info: ProjectInfo = f.json(&["project"])?;
    let pkg = info
        .manifests
        .iter()
        .find(|m| m.path == "package.json")
        .ok_or_else(|| anyhow!("missing package.json manifest"))?;
    if pkg.error.is_some() {
        bail!(
            "package.json without top-level bin should not invoke deno_package_json: {:?}",
            pkg.error
        );
    }
    Ok(())
}

#[test]
fn nextjs_app_router_exports_and_route_props_avoid_false_duplicate_blocks() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "src/app/api/realtime/channel/route.ts",
        concat!(
            "export const dynamic = \"force-dynamic\";\n",
            "export const runtime = \"nodejs\";\n",
            "export const revalidate = 0;\n",
            "export async function GET(): Promise<Response> { return new Response(\"ok\"); }\n",
        ),
    )?;
    f.write(
        "src/app/(blank)/pages/misc/forbidden-403/page.tsx",
        concat!(
            "export const dynamic = \"force-dynamic\";\n",
            "export const metadata = { title: \"Forbidden\", robots: { index: false, follow: false } };\n",
            "export default function ForbiddenPage() { return null; }\n",
        ),
    )?;
    f.write(
        "src/app/(marketing)/blog/[slug]/page.tsx",
        concat!(
            "type Props = { readonly params: Promise<{ readonly slug: string }> };\n",
            "export const dynamicParams = false;\n",
            "export async function generateStaticParams() { return []; }\n",
            "export async function generateMetadata({ params }: Props) { return { title: (await params).slug }; }\n",
            "export default async function BlogPostPage({ params }: Props) { return (await params).slug; }\n",
        ),
    )?;
    f.write(
        "src/app/(sites)/l/[slug]/opengraph-image.tsx",
        concat!(
            "export const alt = \"Shared Property Co-Branded Financing Preview Card\";\n",
            "export const size = { width: 1200, height: 630 };\n",
            "export const contentType = \"image/png\";\n",
            "type OpenGraphProps = {\n",
            "  readonly params: Promise<{ readonly slug: string }>;\n",
            "};\n",
            "export default async function OpenGraphImage({ params }: OpenGraphProps) { return (await params).slug; }\n",
        ),
    )?;
    f.write(
        "src/lib/domain-types.ts",
        concat!(
            "export type BorrowerLoanSummary = {\n",
            "  readonly loanId: string;\n",
            "  readonly borrowerFullName: string;\n",
            "  readonly propertyStreetAddress: string;\n",
            "  readonly principalAmountCents: number;\n",
            "  readonly annualPercentageRateBps: number;\n",
            "};\n",
            "export const metadata = { schemaVersion: 1 };\n",
            "export function computeDebtRatio(debt: number, income: number): number {\n",
            "  if (income <= 0) { return 0; }\n",
            "  return Math.round((debt / income) * 10_000) / 100;\n",
            "}\n",
        ),
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let new_route_content = concat!(
        "export const dynamic = \"force-dynamic\";\n",
        "export const revalidate = 0;\n",
        "export const metadata = { title: \"Forbidden\", robots: { index: false, follow: false } };\n",
        "type EmbedProps = {\n",
        "  readonly params: Promise<{ readonly slug: string }>;\n",
        "  readonly searchParams: Promise<{ readonly theme?: string }>;\n",
        "};\n",
        "export async function generateMetadata({ params }: EmbedProps) { return { title: (await params).slug }; }\n",
        "export default async function EmbedPage({ params }: EmbedProps) { return (await params).slug; }\n",
    );
    let agy_pre = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "c-next-route",
            "stepIdx": 1,
            "toolCall": {
                "id": "call-next-1",
                "name": "write_file",
                "args": {
                    "Path": "src/app/(blank)/embed/l/[slug]/page.tsx",
                    "Content": new_route_content
                }
            }
        }))?,
    )?;
    let agy_pre_out: AntigravityPreToolUseOutput = serde_json::from_slice(&agy_pre.stdout)?;
    if agy_pre_out.decision != Some(AntigravityPreToolUseDecision::Allow) {
        bail!("Next.js route exports/Props must be allowed: {agy_pre_out:?}");
    }

    f.write("src/app/(blank)/embed/l/[slug]/page.tsx", new_route_content)?;
    f.write(
        "src/app/(sites)/l/[slug]/twitter-image.tsx",
        concat!(
            "export const alt = \"Shared Property Co-Branded Financing Preview Card\";\n",
            "export const size = { width: 1200, height: 630 };\n",
            "export const contentType = \"image/png\";\n",
            "type TwitterProps = { readonly params: Promise<{ readonly slug: string }> };\n",
            "export default async function TwitterImage({ params }: TwitterProps) { return (await params).slug; }\n",
        ),
    )?;
    let check = f.codemap(&["--json", "check"], "")?;
    if !check.status.success() {
        bail!(
            "codemap check falsely flagged Next.js route conventions: {}",
            String::from_utf8_lossy(&check.stdout)
        );
    }

    let dup_domain_type = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "c-next-route",
            "stepIdx": 2,
            "toolCall": {
                "id": "call-next-2",
                "name": "write_file",
                "args": {
                    "Path": "src/lib/copied-summary.ts",
                    "Content": concat!(
                        "export type CopiedLoanSummary = {\n",
                        "  readonly loanId: string;\n",
                        "  readonly borrowerFullName: string;\n",
                        "  readonly propertyStreetAddress: string;\n",
                        "  readonly principalAmountCents: number;\n",
                        "  readonly annualPercentageRateBps: number;\n",
                        "};\n",
                    )
                }
            }
        }))?,
    )?;
    let dup_type_out: AntigravityPreToolUseOutput =
        serde_json::from_slice(&dup_domain_type.stdout)?;
    if dup_type_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !dup_type_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("codemap/duplicate-body")
    {
        bail!("substantial duplicated domain type must still be denied: {dup_type_out:?}");
    }

    let dup_lib_meta = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "c-next-route",
            "stepIdx": 3,
            "toolCall": {
                "id": "call-next-3",
                "name": "write_file",
                "args": {
                    "Path": "src/lib/other-meta.ts",
                    "Content": "export const metadata = { schemaVersion: 2 };\n"
                }
            }
        }))?,
    )?;
    let dup_meta_out: AntigravityPreToolUseOutput = serde_json::from_slice(&dup_lib_meta.stdout)?;
    if dup_meta_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !dup_meta_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("codemap/duplicate-symbol")
    {
        bail!("non-route metadata export must still be denied: {dup_meta_out:?}");
    }

    let dup_route_fn = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "c-next-route",
            "stepIdx": 4,
            "toolCall": {
                "id": "call-next-4",
                "name": "write_file",
                "args": {
                    "Path": "src/app/calc/page.tsx",
                    "Content": "export function computeDebtRatio(d: number, i: number): number { return d / i; }\n"
                }
            }
        }))?,
    )?;
    let dup_fn_out: AntigravityPreToolUseOutput = serde_json::from_slice(&dup_route_fn.stdout)?;
    if dup_fn_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !dup_fn_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("codemap/duplicate-symbol")
    {
        bail!("duplicated domain function inside page.tsx must still be denied: {dup_fn_out:?}");
    }
    Ok(())
}

#[test]
fn transitive_runtime_boundaries_catch_multi_hop_leaks_and_allow_type_only() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "src/engines/metrics-trid-governance.ts",
        concat!(
            "export type GovernanceRule = { readonly id: string };\n",
            "export function evaluateGovernance(): string { return \"private-loan-field\"; }\n",
        ),
    )?;
    f.write(
        "src/engines/list-up-v12.ts",
        concat!(
            "import type { GovernanceRule } from \"./metrics-trid-governance\";\n",
            "export function summarizeListing(rule: GovernanceRule): string { return rule.id; }\n",
        ),
    )?;
    f.write(
        "src/components/list-up/partner-list-up-portal-panel.tsx",
        concat!(
            "import { summarizeListing } from \"../../engines/list-up-v12\";\n",
            "export function PartnerListUpPortalPanel(): string { return summarizeListing({ id: \"ok\" }); }\n",
        ),
    )?;
    f.write(
        "src/views/portal/partner-portal-view.tsx",
        concat!(
            "import { PartnerListUpPortalPanel } from \"../../components/list-up/partner-list-up-portal-panel\";\n",
            "export function PartnerPortalView(): string { return PartnerListUpPortalPanel(); }\n",
        ),
    )?;
    f.init()?;
    f.write(
        ".codemap.toml",
        concat!(
            "[[boundaries]]\n",
            "name = \"portal-isolated\"\n",
            "from = [\"src/views/portal/**\"]\n",
            "deny = [\"src/engines/metrics-trid-governance*\"]\n",
            "transitive = true\n",
            "ignore_type_only = true\n",
        ),
    )?;
    f.commit_all("Ada", "initial")?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let clean_diag: Diagnostics = f.json(&["diagnostics"])?;
    if !clean_diag.boundary_violations.is_empty() {
        bail!(
            "type-only 3-hop chain must be allowed when ignore_type_only = true: {:?}",
            clean_diag.boundary_violations
        );
    }

    let leaky_list_up = concat!(
        "import { evaluateGovernance } from \"./metrics-trid-governance\";\n",
        "export function summarizeListing(): string { return evaluateGovernance(); }\n",
    );
    let expected_chain = concat!(
        "src/views/portal/partner-portal-view.tsx -> ",
        "src/components/list-up/partner-list-up-portal-panel.tsx -> ",
        "src/engines/list-up-v12.ts -> ",
        "src/engines/metrics-trid-governance.ts",
    );

    let pre = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "c-trans",
            "stepIdx": 1,
            "toolCall": {
                "id": "call-trans-1",
                "name": "write_file",
                "args": {
                    "Path": "src/engines/list-up-v12.ts",
                    "Content": leaky_list_up
                }
            }
        }))?,
    )?;
    let pre_out: AntigravityPreToolUseOutput = serde_json::from_slice(&pre.stdout)?;
    if pre_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !pre_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains(expected_chain)
    {
        bail!("PreToolUse must deny 3-hop transitive runtime leak with full chain: {pre_out:?}");
    }

    f.write("src/engines/list-up-v12.ts", leaky_list_up)?;

    let post = f
        .claude_hook(
            "post-edit",
            &serde_json::json!({
                "session_id": "s-trans",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "PostToolUse",
                "tool_name": "Write",
                "tool_input": {
                    "file_path": root.join("src/engines/list-up-v12.ts").display().to_string(),
                    "content": leaky_list_up
                },
                "tool_response": {},
                "tool_use_id": "u-trans"
            }),
        )?
        .ok_or_else(|| anyhow!("PostToolUse must report 3-hop transitive runtime leak"))?;
    assert!(post.decision.is_none() && post.reason.is_none());
    let Some(SyncHookJsonOutputHookSpecificOutput::PostToolUseHookSpecificOutput(report)) =
        post.hook_specific_output
    else {
        bail!("missing PostToolUse diagnostics");
    };
    let post_text = report.additional_context.unwrap_or_default();
    if !post_text.contains("[codemap/boundary]") || !post_text.contains(expected_chain) {
        bail!("PostToolUse missed transitive hop chain: {post_text}");
    }

    let diag: Diagnostics = f.json(&["diagnostics"])?;
    if diag.boundary_violations
        != vec![BoundaryViolation {
            rule: "portal-isolated".to_string(),
            from: "src/views/portal/partner-portal-view.tsx".to_string(),
            to: "src/engines/metrics-trid-governance.ts".to_string(),
            line: 1,
            chain: vec![
                "src/views/portal/partner-portal-view.tsx".to_string(),
                "src/components/list-up/partner-list-up-portal-panel.tsx".to_string(),
                "src/engines/list-up-v12.ts".to_string(),
                "src/engines/metrics-trid-governance.ts".to_string(),
            ],
        }]
    {
        bail!(
            "unexpected transitive diagnostics: {:?}",
            diag.boundary_violations
        );
    }

    let diag_text_out = f.codemap(&["diagnostics"], "")?;
    let diag_text = String::from_utf8(diag_text_out.stdout)?;
    if !diag_text.contains(expected_chain) {
        bail!("diagnostics text missing transitive hop chain: {diag_text}");
    }

    let check = f.codemap(&["--json", "check"], "")?;
    let check_text = String::from_utf8(check.stdout)?;
    if check.status.success()
        || !check_text.contains("codemap/boundary")
        || !check_text.contains(expected_chain)
    {
        bail!("codemap check missed transitive runtime boundary: {check_text}");
    }

    f.write(
        "src/engines/list-up-v12.ts",
        concat!(
            "import type { GovernanceRule } from \"./metrics-trid-governance\";\n",
            "export function summarizeListing(rule: GovernanceRule): string { return rule.id; }\n",
        ),
    )?;
    f.write(
        ".codemap.toml",
        concat!(
            "[[boundaries]]\n",
            "name = \"portal-all-edges\"\n",
            "from = [\"src/views/portal/**\"]\n",
            "deny = [\"src/engines/metrics-trid-governance*\"]\n",
            "transitive = true\n",
            "ignore_type_only = false\n",
        ),
    )?;
    let type_edge_diag: Diagnostics = f.json(&["diagnostics"])?;
    if type_edge_diag.boundary_violations.len() != 1
        || type_edge_diag.boundary_violations[0].rule != "portal-all-edges"
    {
        bail!(
            "transitive rule with ignore_type_only = false must catch type-only chain: {:?}",
            type_edge_diag.boundary_violations
        );
    }
    Ok(())
}
