use std::collections::{HashMap, HashSet};

use anyhow::Result;
use oxc::{
    allocator::Allocator,
    ast::{
        AstKind,
        ast::{
            Declaration, ExportDefaultDeclarationKind, Expression, MethodDefinitionKind, Program,
            PropertyKey, Statement, TSAccessibility, TSSignature, TSType, TSTypeName,
        },
    },
    codegen::{Codegen, CodegenOptions, CommentOptions, Context, Gen},
    isolated_declarations::{IsolatedDeclarations, IsolatedDeclarationsOptions},
    semantic::Semantic,
    span::GetSpan,
};

use super::JsModuleView;
use crate::facts::{Bindings, Component, Symbol, SymbolKind};

pub(super) const MAX_SYMBOL_SIGNATURE_CHARS: usize = 240;

#[derive(Default)]
pub(super) struct Declarations {
    pub(super) skeleton: Option<String>,
    pub(super) signatures: HashMap<String, String>,
}

pub(super) fn collect_class_members(
    view: &JsModuleView<'_>,
    exported: &HashSet<String>,
    symbols: &mut Vec<Symbol>,
) -> Result<()> {
    let nodes = view.semantic.nodes();
    for node in nodes.iter() {
        let body_node = nodes.parent_node(node.id());
        if !matches!(body_node.kind(), AstKind::ClassBody(_)) {
            continue;
        }
        let class_node = nodes.parent_node(body_node.id());
        let AstKind::Class(class) = class_node.kind() else {
            continue;
        };
        let class_parent = nodes.parent_node(class_node.id());
        let is_exported = match class_parent.kind() {
            AstKind::Program(_) => class
                .id
                .as_ref()
                .is_some_and(|i| exported.contains(i.name.as_str())),
            AstKind::ExportDeclaration(_) | AstKind::ExportDefaultDeclaration(_)
                if matches!(nodes.parent_kind(class_parent.id()), AstKind::Program(_)) =>
            {
                true
            }
            _ => continue,
        };
        match node.kind() {
            AstKind::MethodDefinition(m) => {
                if m.kind == MethodDefinitionKind::Constructor
                    || matches!(m.accessibility, Some(TSAccessibility::Private))
                    || matches!(m.key, PropertyKey::PrivateIdentifier(_))
                {
                    continue;
                }
                let Some(name) = m.key.static_name().and_then(|n| n.into_cow_str()) else {
                    continue;
                };
                let start = usize::try_from(m.span.start)?;
                let end = usize::try_from(m.span.end)?;
                let key_start = usize::try_from(m.key.span().start)?;
                let key_end = usize::try_from(m.key.span().end)?;
                let member_exported =
                    is_exported && !matches!(m.accessibility, Some(TSAccessibility::Protected));
                let sig = view.lines.text(view.src, start).trim().to_string();
                symbols.push(Symbol {
                    name: name.into_owned(),
                    kind: SymbolKind::Method,
                    line: view.lines.line_of(start),
                    end_line: view.lines.line_of(end.saturating_sub(1).max(start)),
                    exported: member_exported,
                    test_only: false,
                    signature: truncate_signature(&sig, MAX_SYMBOL_SIGNATURE_CHARS),
                    body_hash: view.body_syntax.normalized_body_hash(
                        view.src,
                        start..end,
                        key_start..key_end,
                        SymbolKind::Method,
                    ),
                });
            }
            AstKind::PropertyDefinition(p) => {
                if matches!(p.accessibility, Some(TSAccessibility::Private))
                    || matches!(p.key, PropertyKey::PrivateIdentifier(_))
                {
                    continue;
                }
                if !matches!(
                    p.value,
                    Some(
                        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
                    )
                ) {
                    continue;
                }
                let Some(name) = p.key.static_name().and_then(|n| n.into_cow_str()) else {
                    continue;
                };
                let start = usize::try_from(p.span.start)?;
                let end = usize::try_from(p.span.end)?;
                let key_start = usize::try_from(p.key.span().start)?;
                let key_end = usize::try_from(p.key.span().end)?;
                let member_exported =
                    is_exported && !matches!(p.accessibility, Some(TSAccessibility::Protected));
                let sig = view.lines.text(view.src, start).trim().to_string();
                symbols.push(Symbol {
                    name: name.into_owned(),
                    kind: SymbolKind::Method,
                    line: view.lines.line_of(start),
                    end_line: view.lines.line_of(end.saturating_sub(1).max(start)),
                    exported: member_exported,
                    test_only: false,
                    signature: truncate_signature(&sig, MAX_SYMBOL_SIGNATURE_CHARS),
                    body_hash: view.body_syntax.normalized_body_hash(
                        view.src,
                        start..end,
                        key_start..key_end,
                        SymbolKind::Method,
                    ),
                });
            }
            _ => {}
        }
    }
    Ok(())
}

fn is_trivial_ts_prop_members(members: &[TSSignature<'_>], is_exported: bool) -> bool {
    if members.len() <= 1 {
        return true;
    }
    if !is_exported && members.len() <= 2 {
        return true;
    }
    if members.len() <= 3 {
        return members.iter().all(|member| match member {
            TSSignature::TSPropertySignature(prop) => prop
                .key
                .static_name()
                .and_then(|n| n.into_cow_str())
                .is_some_and(|name| {
                    matches!(
                        name.as_ref(),
                        "params" | "searchParams" | "children" | "className" | "error" | "reset"
                    )
                }),
            _ => false,
        });
    }
    false
}

fn unwrap_trivial_ts_type<'a>(mut ty: &'a TSType<'a>) -> &'a TSType<'a> {
    loop {
        match ty {
            TSType::TSParenthesizedType(inner) => ty = &inner.type_annotation,
            TSType::TSTypeReference(reference) => {
                let wrapper = match &reference.type_name {
                    TSTypeName::IdentifierReference(id) => matches!(
                        id.name.as_str(),
                        "Readonly" | "Partial" | "Required" | "Promise"
                    ),
                    _ => false,
                };
                if wrapper
                    && let Some(args) = &reference.type_arguments
                    && let [single] = args.params.as_slice()
                {
                    ty = single;
                } else {
                    return ty;
                }
            }
            _ => return ty,
        }
    }
}

pub(super) fn is_trivial_ts_type_decl(decl_kind: AstKind<'_>, is_exported: bool) -> bool {
    match decl_kind {
        AstKind::TSTypeAliasDeclaration(alias) => {
            match unwrap_trivial_ts_type(&alias.type_annotation) {
                TSType::TSTypeLiteral(lit) => is_trivial_ts_prop_members(&lit.members, is_exported),
                _ => false,
            }
        }
        AstKind::TSInterfaceDeclaration(iface) => {
            iface.extends.is_empty() && is_trivial_ts_prop_members(&iface.body.body, is_exported)
        }
        _ => false,
    }
}

pub(super) fn truncate_signature(raw: &str, max_chars: usize) -> String {
    let normalized = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= max_chars {
        return normalized;
    }
    let cut: String = normalized
        .chars()
        .take(max_chars.saturating_sub(4))
        .collect();
    let trimmed = cut.trim_end();
    format!("{trimmed} ...")
}

fn printed(stmt: &Statement<'_>) -> String {
    let mut codegen = Codegen::new().with_options(CodegenOptions {
        comments: CommentOptions::disabled(),
        ..CodegenOptions::default()
    });
    stmt.print(&mut codegen, Context::default());
    codegen.into_source_text()
}

pub(super) fn ts_declarations<'a>(alloc: &'a Allocator, program: &Program<'a>) -> Declarations {
    let dts =
        IsolatedDeclarations::new(alloc, IsolatedDeclarationsOptions::default()).build(program);
    let mut signatures: HashMap<String, String> = HashMap::new();
    let mut skeleton_parts: Vec<String> = Vec::new();
    for stmt in &dts.program.body {
        if matches!(stmt, Statement::ImportDeclaration(_)) {
            continue;
        }
        let code = printed(stmt);
        let text = code.trim();
        if text.is_empty() {
            continue;
        }
        skeleton_parts.push(text.to_string());
        let first_line = text.lines().next().unwrap_or(text);
        let sig = truncate_signature(first_line, MAX_SYMBOL_SIGNATURE_CHARS);
        for name in statement_names(stmt) {
            signatures
                .entry(name)
                .and_modify(|s| {
                    if !s.is_empty() && s.chars().count() < MAX_SYMBOL_SIGNATURE_CHARS {
                        s.push_str(" | ");
                        s.push_str(&sig);
                        *s = truncate_signature(s, MAX_SYMBOL_SIGNATURE_CHARS);
                    }
                })
                .or_insert_with(|| sig.clone());
        }
    }
    let joined = skeleton_parts.join("\n");
    Declarations {
        skeleton: (!joined.trim().is_empty()).then_some(joined),
        signatures,
    }
}

pub(super) fn js_declarations(program: &Program<'_>, exported: &HashSet<String>) -> Declarations {
    let mut parts = Vec::new();
    let mut signatures = HashMap::new();
    for decl in top_level_declarations(program) {
        let code = printed(decl.stmt);
        let first_line = code.trim().lines().next().unwrap_or_default().trim();
        if first_line.is_empty() {
            continue;
        }
        let is_exp = decl.names.iter().any(|n| exported.contains(n));
        if is_exp {
            parts.push(first_line.to_string());
        }
        let sig = truncate_signature(first_line, MAX_SYMBOL_SIGNATURE_CHARS);
        for n in decl.names {
            signatures.entry(n).or_insert_with(|| sig.clone());
        }
    }
    let joined = parts.join("\n");
    Declarations {
        skeleton: (!joined.trim().is_empty()).then_some(joined),
        signatures,
    }
}

struct TopLevel<'a> {
    stmt: &'a Statement<'a>,
    names: Vec<String>,
}

fn statement_names(stmt: &Statement<'_>) -> Vec<String> {
    match stmt {
        Statement::ExportDeclaration(e) => declared_names(&e.declaration),
        Statement::ExportDefaultDeclaration(e) => match &e.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                f.id.iter().map(|i| i.name.to_string()).collect()
            }
            ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                c.id.iter().map(|i| i.name.to_string()).collect()
            }
            _ => Vec::new(),
        },
        other => other.as_declaration().map_or_else(Vec::new, declared_names),
    }
}

fn top_level_declarations<'a>(program: &'a Program<'a>) -> Vec<TopLevel<'a>> {
    let mut out = Vec::new();
    for stmt in &program.body {
        let names = statement_names(stmt);
        if !names.is_empty() {
            out.push(TopLevel { stmt, names });
        }
    }
    out
}

fn declared_names(d: &Declaration<'_>) -> Vec<String> {
    match d {
        Declaration::VariableDeclaration(v) => v
            .declarations
            .iter()
            .flat_map(|decl| decl.id.get_binding_identifiers())
            .map(|id| id.name.to_string())
            .collect(),
        _ => d.id().iter().map(|id| id.name.to_string()).collect(),
    }
}

pub(super) fn declaration_components(
    semantic: &Semantic<'_>,
    exported: &HashSet<String>,
) -> Bindings {
    use petgraph::unionfind::UnionFind;

    let scope = semantic.scoping();
    if !scope.root_unresolved_references().is_empty() {
        return Bindings::Incomplete;
    }
    if exported.len() < 2 {
        return Bindings::Resolved(Vec::new());
    }
    let mut declarations = Vec::new();
    let mut imports = Vec::new();
    for &id in scope.get_bindings(scope.root_scope_id()).values() {
        let flags = scope.symbol_flags(id);
        if flags.is_import() || flags.is_type_import() {
            imports.push(id);
        } else {
            if !scope.symbol_redeclarations(id).is_empty() {
                return Bindings::Incomplete;
            }
            declarations.push((semantic.symbol_declaration(id).kind().span(), id));
        }
    }
    declarations.sort_by_key(|(span, _)| span.start);
    if declarations
        .windows(2)
        .any(|pair| pair[0].0.end > pair[1].0.start)
    {
        return Bindings::Incomplete;
    }
    let owner = |pos| {
        let i = declarations.partition_point(|(span, _)| span.end <= pos);
        declarations
            .get(i)
            .and_then(|(span, _)| (span.start <= pos).then_some(i))
    };
    let mut components = UnionFind::<usize>::new(declarations.len());
    for (index, &(_, id)) in declarations.iter().enumerate() {
        for reference in semantic.symbol_references(id) {
            let Some(caller) = owner(semantic.reference_span(reference).start) else {
                return Bindings::Incomplete;
            };
            components.union(index, caller);
        }
    }
    let mut groups = HashMap::<usize, Component>::new();
    for (index, &(_, id)) in declarations.iter().enumerate() {
        let group = groups.entry(components.find(index)).or_default();
        let name = scope.symbol_name(id);
        if exported.contains(name) {
            group.entries.insert(name.to_owned());
        } else {
            group.private.insert(name.to_owned());
        }
    }
    for id in imports {
        for reference in semantic.symbol_references(id) {
            let Some(caller) = owner(semantic.reference_span(reference).start) else {
                return Bindings::Incomplete;
            };
            groups
                .entry(components.find(caller))
                .or_default()
                .imports
                .insert(scope.symbol_name(id).to_owned());
        }
    }
    Bindings::Resolved(
        groups
            .into_values()
            .filter(|group| !group.entries.is_empty())
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use anyhow::{Result, bail};

    use crate::{
        facts::{Extracted, Import, ImportKind},
        lang::js::{Resolvers, WorkspacePkg, extract},
    };

    struct File<'a> {
        path: &'a str,
        text: &'a str,
    }

    fn file<'a>(path: &'a str, text: &'a str) -> File<'a> {
        File { path, text }
    }

    fn run(files: &[File<'_>], target: &str) -> Result<Extracted> {
        let dir = tempfile::tempdir()?;
        let root = dunce::canonicalize(dir.path())?;
        for f in files {
            let abs = root.join(f.path);
            if let Some(parent) = abs.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(abs, f.text)?;
        }
        let abs = root.join(target);
        let src = std::fs::read_to_string(&abs)?;
        let mut workspaces: HashMap<String, WorkspacePkg> = HashMap::new();
        for f in files {
            if !f.path.ends_with("package.json") {
                continue;
            }
            let pkg = serde_json::from_str::<nodejs_package_json::PackageJson>(f.text)?;
            if let Some(name) = pkg.name
                && let Some(pkg_dir) = root.join(f.path).parent()
            {
                workspaces.insert(
                    name,
                    WorkspacePkg {
                        dir: pkg_dir.to_path_buf(),
                        has_exports: pkg.exports.is_some(),
                    },
                );
            }
        }
        extract(&abs, &root, &src, &Resolvers::default(), &workspaces)
    }

    #[test]
    fn body_hashes_preserve_regex_literals_and_strip_real_comments() -> Result<()> {
        let x = run(
            &[file(
                "src/a.ts",
                "export function first(value: string) {\n  const url = /https?:\\/\\/example\\.com\\/a b/; // first comment\n  return url.test(value) && value.length > 3;\n}\nexport function second(value: string) {\n  const url = /https?:\\/\\/example\\.com\\/a b/;\n  /* second comment */\n  return url.test(value) && value.length > 3;\n}\n",
            )],
            "src/a.ts",
        )?;
        let first = x
            .symbols
            .iter()
            .find(|symbol| symbol.name == "first")
            .map(|symbol| symbol.body_hash.as_str())
            .unwrap_or_default();
        let second = x
            .symbols
            .iter()
            .find(|symbol| symbol.name == "second")
            .map(|symbol| symbol.body_hash.as_str())
            .unwrap_or_default();
        if first.is_empty() || first != second {
            bail!("regex/comment normalization differs: first={first}, second={second}");
        }
        Ok(())
    }

    #[test]
    fn imports_are_classified_and_resolved() -> Result<()> {
        let x = run(
            &[
                file(
                    "src/a.ts",
                    "import { b } from './b';\nimport type { T } from './t';\nexport * from './c';\nconst m = await import('./d');\nconst r = require(`./e`);\nimport z from 'zod';\nimport q from './missing';\n",
                ),
                file("src/b.ts", "export const b = 1;\n"),
                file("src/t.ts", "export type T = string;\n"),
                file("src/c.ts", "export const c = 1;\n"),
                file("src/d.ts", "export {};\n"),
                file("src/e.js", "module.exports = 1;\n"),
            ],
            "src/a.ts",
        )?;
        let by_spec: HashMap<&str, &Import> = x
            .imports
            .iter()
            .map(|i| (i.specifier.as_str(), i))
            .collect();
        if by_spec["./b"].kind != ImportKind::Static
            || by_spec["./b"].target.as_deref() != Some("src/b.ts")
        {
            bail!("bad ./b import: {:?}", by_spec["./b"]);
        }
        if by_spec["./t"].kind != ImportKind::Type {
            bail!("bad ./t import: {:?}", by_spec["./t"]);
        }
        if by_spec["./c"].kind != ImportKind::ReExport {
            bail!("bad ./c import: {:?}", by_spec["./c"]);
        }
        if by_spec["./d"].kind != ImportKind::Dynamic
            || by_spec["./d"].target.as_deref() != Some("src/d.ts")
        {
            bail!("bad ./d import: {:?}", by_spec["./d"]);
        }
        if by_spec["./e"].kind != ImportKind::Require
            || by_spec["./e"].target.as_deref() != Some("src/e.js")
        {
            bail!("bad ./e import: {:?}", by_spec["./e"]);
        }
        if !by_spec["zod"].external || by_spec["zod"].target.is_some() {
            bail!("bad zod import: {:?}", by_spec["zod"]);
        }
        if by_spec["./missing"].external
            || by_spec["./missing"].target.is_some()
            || by_spec["./missing"].line != 7
        {
            bail!("bad ./missing import: {:?}", by_spec["./missing"]);
        }
        Ok(())
    }

    #[test]
    fn shadowed_require_is_ignored_and_test_calls_set_has_tests() -> Result<()> {
        let x = run(
            &[file(
                "src/a.test.ts",
                "function load(require: (s: string) => unknown) { return require('./not-an-import'); }\ntest('works', () => { load(() => 1); });\n",
            )],
            "src/a.test.ts",
        )?;
        if !x.imports.is_empty() {
            bail!(
                "shadowed require should not emit an import: {:?}",
                x.imports
            );
        }
        if !x.has_tests {
            bail!("expected has_tests = true for test(...) call");
        }
        Ok(())
    }

    #[test]
    fn collects_only_direct_class_members_and_emits_ts_dts() -> Result<()> {
        let x = run(
            &[file(
                "src/service.ts",
                "export class Service {\n  public run(x: number): number {\n    class Inner { helper(): void {} }\n    return x;\n  }\n}\n",
            )],
            "src/service.ts",
        )?;
        let names: Vec<&str> = x.symbols.iter().map(|s| s.name.as_str()).collect();
        if !names.contains(&"Service") || !names.contains(&"run") {
            bail!("missing Service or run: {names:?}");
        }
        if names.contains(&"helper") {
            bail!("nested Inner.helper must not be collected as top-level class member: {names:?}");
        }
        let skel = x.skeleton.as_deref().unwrap_or_default();
        if !skel.contains("export declare class Service") {
            bail!("expected isolated declarations skeleton: {skel}");
        }
        Ok(())
    }
}
