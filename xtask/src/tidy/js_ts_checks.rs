use std::path::Path;

use anyhow::{Result, bail};

use super::git_live_files;
use super::js_ts_policy::{check_js_ts_source, js_ts_violations};
use crate::repo_root;

#[test]
fn js_ts_runtime_imports_keep_only_value_bindings() -> Result<()> {
    let audit = check_js_ts_source(
        "components/view.ts",
        "import type { Props } from './button.ts';
         import type * as Types from './model.ts';
         import { type Theme, Button } from './button.ts';
         import Label from '@ui/label';
         export const view = [Button, Label];",
        oxc::span::SourceType::ts(),
    )?;
    assert_eq!(
        audit.imported_symbols,
        [
            ("./button.ts".into(), Some("Button".into())),
            ("@ui/label".into(), Some("default".into())),
        ]
    );
    Ok(())
}

#[test]
fn js_ts_comments_and_restricted_syntax() -> Result<()> {
    let refused = [
        r#"export const isText = (value: unknown): value is string => typeof value === "string";"#,
        "export function check(value: unknown): asserts value is number {",
        r#"  if (typeof value !== "number") throw new Error("not a number");"#,
        "}",
        "export class Box { isEmpty(): this is { size: 0 } { return true; } }",
        "declare const ajv: { compile<T>(schema: object): T };",
        r#"export const unchecked = ajv.compile<{ count: number }>({ type: "object" });"#,
        "declare function take(values: readonly string[]): void;",
        r#"take(["a"] as const);"#,
        "type Fn = () => number;",
        "export type FromAlias = ReturnType<Fn>;",
        "export type Wrapped = Awaited<Promise<number>>;",
    ]
    .join("\n");
    let allowed = [
        "#!/usr/bin/env oxnode",
        "declare const ajv: { compile<T>(schema: object): T };",
        "declare const generated: object;",
        "declare const pending: Promise<number>;",
        "declare function load(): Promise<{ id: string }>;",
        r#"export const inferred = (value: unknown) => typeof value === "string";"#,
        r#"export const viaRef = ajv.compile<{ count: number }>({ $ref: "defs#/definitions/Count" });"#,
        "export const viaGenerated = ajv.compile<{ count: number }>(generated);",
        r#"export const LEVELS = ["low", "high"] as const;"#,
        r#"export const SHAPED = ["low", "high"] as const satisfies readonly string[];"#,
        r#"export function pair() { return ["a", 1] as const; }"#,
        r#"export const arrowPair = () => ["a", 1] as const;"#,
        "export type Loaded = Awaited<ReturnType<typeof load>>;",
        "export type First = Parameters<typeof load>;",
        "export type Value = Awaited<typeof pending>;",
    ]
    .join("\n");
    let ts_type = oxc::span::SourceType::ts();
    let refused_lines: Vec<u32> = check_js_ts_source("refused.mts", &refused, ts_type)?
        .findings
        .into_iter()
        .map(|(line, _)| line)
        .collect();
    if refused_lines != [1, 2, 5, 7, 9, 11, 12] {
        bail!("expected refused lines [1, 2, 5, 7, 9, 11, 12], got {refused_lines:?}");
    }
    let allowed_findings = check_js_ts_source("allowed.mts", &allowed, ts_type)?.findings;
    if !allowed_findings.is_empty() {
        bail!("allowed fixture must produce 0 findings, got {allowed_findings:?}");
    }
    let extra_bad = [
        "// a comment",
        "export const re = /abc/;",
        r#"export { x } from "./x.ts";"#,
    ]
    .join("\n");
    let extra_lines: Vec<u32> = check_js_ts_source("extra.mts", &extra_bad, ts_type)?
        .findings
        .into_iter()
        .map(|(line, _)| line)
        .collect();
    if extra_lines != [1, 2, 3] {
        bail!("expected extra refused lines [1, 2, 3], got {extra_lines:?}");
    }

    let root = repo_root()?;
    let pkg_json_raw = std::fs::read_to_string(root.join("package.json"))?;
    let tracked: Vec<String> =
        git_live_files(root, &["ls-files", "-co", "--exclude-standard", "-z"])?
            .into_iter()
            .collect();
    let violations = js_ts_violations(root, &tracked, &pkg_json_raw)?;
    if !violations.is_empty() {
        bail!(
            "JS/TS/Astro AST policy violations:\n{}",
            violations.join("\n")
        );
    }
    Ok(())
}

#[test]
fn js_ts_runtime_imports_follow_resolved_targets_including_astro() -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;

    fn check_fixture(root: &Path) -> Result<Vec<String>> {
        let root = root.canonicalize()?;
        std::fs::create_dir(root.join("components"))?;
        let mut files = Vec::new();
        for (rel, content) in [
            (
                "tsconfig.json",
                r#"{"compilerOptions":{"paths":{"@ui/*":["./components/*"]}}}"#,
            ),
            (
                "components/format.ts",
                "export const count = 1;\nexport const price = 2;\nexport const date = 3;\nexport const size = 4;\nexport const unused = 5;",
            ),
            ("components/other.ts", "export const count = 6;"),
            (
                "main.ts",
                "import {count} from './components/format';\nimport {price} from './components/format.js';\nimport {date} from './components/format.ts';\nimport type {unused} from './components/format.ts';",
            ),
            (
                "view.astro",
                "---\nimport {size} from '@ui/format';\n---\n<span>{size}</span>",
            ),
        ] {
            std::fs::write(root.join(rel), content)?;
            files.push(rel.to_owned());
        }
        js_ts_violations(&root, &files, "{}")
    }

    let root = std::env::temp_dir().join(format!("codemap-tidy-imports-{}", std::process::id()));
    std::fs::DirBuilder::new().mode(0o700).create(&root)?;
    let result = check_fixture(&root);
    std::fs::remove_dir_all(&root)?;
    let violations = result?;
    assert_eq!(violations.len(), 2, "{violations:?}");
    assert!(violations[0].starts_with("components/format.ts:5: unused runtime export `unused`"));
    assert!(violations[1].starts_with("components/other.ts:1: unused runtime export `count`"));
    Ok(())
}

#[test]
fn js_ts_restricted_syntax_rejects_escape_hatches_aliases_and_casts() -> Result<()> {
    let cases = [
        (
            "import { a as b } from \"./x.ts\";\n",
            "import rename alias",
        ),
        (
            "import type { A as B } from \"./x.ts\";\n",
            "import rename alias",
        ),
        ("const a = 1; export { a as b };\n", "export rename alias"),
        ("export { a } from \"./x.ts\";\n", "re-export"),
        (
            "const a = 1; // oxlint-disable-line\n",
            "comment disallowed",
        ),
        (
            "function isStr(x: unknown): x is string { return typeof x === \"string\"; }\n",
            "TSTypePredicate",
        ),
        ("const re = /abc/;\n", "regex literal"),
        (
            "const x: unknown = 1; const y = x as string;\n",
            "type assertion `as T`",
        ),
        (
            "const x: string | undefined = \"a\"; const y = x!;\n",
            "non-null assertion",
        ),
        (
            "foo([\"a\"] as const);\n",
            "inline `as const` in call argument",
        ),
        (
            "const xs: readonly string[] = [\"a\"] as const;\n",
            "redundant `as const`",
        ),
        (
            "const o = { kind: \"command\" as const };\n",
            "property `as const`",
        ),
        (
            "let xs = [\"a\"] as const;\n",
            "`as const` on mutable binding disallowed",
        ),
        (
            "function f() { const local = [\"a\"] as const; return local; }\n",
            "non-module-level `as const` binding disallowed",
        ),
        (
            "const xs = [\"a\"] as const; xs.push(\"b\");\n",
            "mutating `as const` binding `xs` via `.push()` disallowed",
        ),
        (
            "const obj = { count: 1 } as const; obj.count = 2;\n",
            "mutating `as const` binding `obj` disallowed",
        ),
        (
            "const v = ajv.compile<Foo>({ type: \"object\" });\n",
            "inline object schema passed to compile<T>()",
        ),
        ("type R = ReturnType<Foo>;\n", "must wrap typeof"),
    ];
    for (source, expected) in cases {
        let audit = check_js_ts_source("case.mts", source, oxc::span::SourceType::ts())?;
        if !audit.findings.iter().any(|(_, msg)| msg.contains(expected)) {
            bail!(
                "expected `{expected}` finding for `{source}`, got {:?}",
                audit.findings
            );
        }
    }
    let exported = check_js_ts_source(
        "dead.ts",
        "export const unusedValue = 1;\n",
        oxc::span::SourceType::ts(),
    )?;
    if !exported
        .runtime_exports
        .iter()
        .any(|(_, name)| name == "unusedValue")
    {
        bail!("expected runtime_exports to capture `unusedValue`");
    }
    Ok(())
}
