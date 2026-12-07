//! JavaScript and TypeScript extraction with oxc.
//!
//! * imports: `ParserReturn::module_record` (ES module records, with imported/re-exported symbol
//!   names and weights) plus a visitor for `import()` and CommonJS `require()` (including Node's
//!   `createRequire`);
//! * resolution: one shared `oxc_resolver::Resolver` (tsconfig discovery, `extension_alias` for
//!   TypeScript ESM `.js` -> `.ts`, package exports, `#imports` / tsconfig path-alias diagnostics);
//! * symbols: root-scope bindings from `oxc_semantic`, CommonJS `module.exports`/`exports.*`, and
//!   class methods;
//! * skeletons and signatures: diagnostic-aware `oxc_isolated_declarations` (comments and `import`
//!   lines stripped, falling back to clean source headers when a declaration lacks explicit types)
//!   and source-header skeletons for JavaScript.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
};

use anyhow::Result;
use oxc::{
    allocator::Allocator,
    ast::ast::{
        AssignmentTarget, BindingPattern, CallExpression, Class, ClassElement, Declaration,
        ExportDefaultDeclarationKind, Expression, Function, ImportExpression, MethodDefinition,
        MethodDefinitionKind, ObjectPropertyKind, Program, PropertyDefinition, PropertyKey,
        Statement, TSAccessibility,
    },
    ast_visit::{Visit, walk},
    codegen::{Codegen, CodegenOptions, CommentOptions},
    isolated_declarations::{IsolatedDeclarations, IsolatedDeclarationsOptions},
    parser::Parser,
    semantic::SemanticBuilder,
    span::{GetSpan, SourceType, Span},
    syntax::{
        module_record::{ExportExportName, ExportImportName, ExportLocalName, ImportImportName},
        symbol::SymbolFlags,
    },
};
use oxc_resolver::{ResolveError, ResolveOptions, Resolver, TsconfigDiscovery};

use crate::{
    inventory::{Extracted, Import, Lines, Symbol},
    repo::rel_string,
    store::ImportKind,
};

/// In-tree npm workspace packages (`package.json` `"name"` -> canonical package directory).
pub type WorkspaceMap = HashMap<String, PathBuf>;

pub fn resolver() -> Resolver {
    Resolver::new(ResolveOptions {
        tsconfig: Some(TsconfigDiscovery::Auto),
        extensions: [
            ".ts", ".tsx", ".mts", ".cts", ".d.ts", ".js", ".jsx", ".mjs", ".cjs", ".json",
        ]
        .map(String::from)
        .to_vec(),
        extension_alias: vec![
            (
                ".js".into(),
                vec![
                    ".ts".into(),
                    ".tsx".into(),
                    ".d.ts".into(),
                    ".js".into(),
                    ".jsx".into(),
                ],
            ),
            (
                ".mjs".into(),
                vec![".mts".into(), ".d.mts".into(), ".mjs".into()],
            ),
            (
                ".cjs".into(),
                vec![".cts".into(), ".d.cts".into(), ".cjs".into()],
            ),
            (".jsx".into(), vec![".tsx".into(), ".jsx".into()]),
        ],
        condition_names: ["types", "import", "require", "node", "default"]
            .map(String::from)
            .to_vec(),
        ..ResolveOptions::default()
    })
}

/// True when the leading header/comments of `src` contain a Flow pragma (`@flow`).
fn has_flow_pragma(src: &str) -> bool {
    let limit = src
        .char_indices()
        .nth(4096)
        .map_or(src.len(), |(idx, _)| idx);
    let head = &src[..limit];
    head.contains("@flow")
}

pub fn extract(
    abs: &Path,
    root: &Path,
    src: &str,
    resolver: &Resolver,
    workspaces: &WorkspaceMap,
) -> Result<Extracted> {
    let mut source_type = SourceType::from_path(abs).unwrap_or_default();
    if source_type.is_javascript() {
        source_type = source_type.with_jsx(true);
    }
    let flow = source_type.is_javascript() && has_flow_pragma(src);
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, source_type).parse();
    if ret.fatal_error || (flow && !ret.diagnostics.is_empty()) {
        if flow {
            let tsx_alloc = Allocator::default();
            let tsx_ret = Parser::new(&tsx_alloc, src, SourceType::tsx()).parse();
            if !tsx_ret.fatal_error && tsx_ret.diagnostics.is_empty() {
                return extract_program(
                    abs, root, src, &tsx_alloc, &tsx_ret, false, resolver, workspaces,
                );
            }
            return Ok(Extracted::unparsed("flow"));
        }
        return Ok(Extracted::unparsed("syntax error"));
    }
    extract_program(
        abs,
        root,
        src,
        &alloc,
        &ret,
        source_type.is_typescript(),
        resolver,
        workspaces,
    )
}

#[allow(clippy::too_many_arguments)]
fn extract_program<'a>(
    abs: &Path,
    root: &Path,
    src: &str,
    alloc: &'a Allocator,
    ret: &oxc::parser::ParserReturn<'a>,
    is_typescript: bool,
    resolver: &Resolver,
    workspaces: &WorkspaceMap,
) -> Result<Extracted> {
    let lines = Lines::new(src);
    let semantic = SemanticBuilder::new().build(&ret.program).semantic;
    let scoping = semantic.scoping();
    let module = &ret.module_record;

    let mut symbols_by_spec: HashMap<&str, BTreeSet<String>> = HashMap::new();
    for entry in &module.import_entries {
        let set = symbols_by_spec
            .entry(entry.module_request.name.as_str())
            .or_default();
        match &entry.import_name {
            ImportImportName::Name(n) => {
                set.insert(n.name.to_string());
            }
            ImportImportName::NamespaceObject => {
                set.insert("*".to_string());
            }
            ImportImportName::Default(_) => {
                set.insert("default".to_string());
            }
        }
    }
    for entry in &module.indirect_export_entries {
        let Some(req) = &entry.module_request else {
            continue;
        };
        let set = symbols_by_spec.entry(req.name.as_str()).or_default();
        match &entry.export_name {
            ExportExportName::Name(n) => {
                set.insert(n.name.to_string());
            }
            ExportExportName::Default(_) => {
                set.insert("default".to_string());
            }
            ExportExportName::Null => match &entry.import_name {
                ExportImportName::Name(n) => {
                    set.insert(n.name.to_string());
                }
                ExportImportName::All | ExportImportName::AllButDefault => {
                    set.insert("*".to_string());
                }
                ExportImportName::Null => {}
            },
        }
    }
    for entry in &module.star_export_entries {
        let Some(req) = &entry.module_request else {
            continue;
        };
        symbols_by_spec
            .entry(req.name.as_str())
            .or_default()
            .insert("*".to_string());
    }

    let mut imports = Vec::new();
    for (spec, requests) in &module.requested_modules {
        let kind = if requests.iter().all(|r| r.is_type) {
            ImportKind::Type
        } else if requests.iter().all(|r| !r.is_import) {
            ImportKind::ReExport
        } else {
            ImportKind::Static
        };
        let start = requests.first().map_or(0, |r| r.span.start);
        let syms = symbols_by_spec.get(spec.as_str());
        let weight = syms
            .map_or(1, |s| u32::try_from(s.len().max(1)).unwrap_or(u32::MAX))
            .max(u32::try_from(requests.len().max(1)).unwrap_or(1));
        let symbols_str = syms
            .map(|s| s.iter().cloned().collect::<Vec<_>>().join("\n"))
            .unwrap_or_default();
        imports.push(resolve_specifier(
            spec.as_str(),
            kind,
            lines.line_of(usize::try_from(start)?),
            weight,
            symbols_str,
            abs,
            root,
            resolver,
            workspaces,
        ));
    }

    let root_require_is_create_require = has_create_require_binding(&ret.program);
    let root_require_allowed =
        scoping.get_root_binding("require".into()).is_none() || root_require_is_create_require;
    let mut calls = Calls {
        found: Vec::new(),
        root_require_allowed,
        shadow_depth: 0,
    };
    calls.visit_program(&ret.program);
    for call in calls.found {
        imports.push(resolve_specifier(
            &call.specifier,
            call.kind,
            lines.line_of(usize::try_from(call.start)?),
            1,
            String::new(),
            abs,
            root,
            resolver,
            workspaces,
        ));
    }
    imports.sort_by(|a, b| {
        a.line
            .cmp(&b.line)
            .then_with(|| a.specifier.cmp(&b.specifier))
    });

    let mut exported: HashSet<String> = module
        .local_export_entries
        .iter()
        .filter_map(|e| match &e.local_name {
            ExportLocalName::Name(n) | ExportLocalName::Default(n) => Some(n.name.to_string()),
            ExportLocalName::Null => None,
        })
        .collect();
    collect_commonjs_exports(&ret.program, &mut exported);

    let Declarations {
        skeleton,
        signatures,
    } = if is_typescript {
        ts_declarations(alloc, &ret.program, src)
    } else {
        js_declarations(&ret.program, src, &exported)
    };

    let require_bindings = collect_require_bindings(&ret.program, root_require_allowed);

    let mut statement_ends: HashMap<String, usize> = HashMap::new();
    let mut top_headers: HashMap<String, String> = HashMap::new();
    for decl in top_level_declarations(&ret.program) {
        let end = usize::try_from(decl.span.end)?;
        let header = symbol_decl_header(src, decl.stmt);
        for name in decl.names {
            statement_ends.insert(name.clone(), end);
            if let Some(h) = &header {
                top_headers.entry(name).or_insert_with(|| h.clone());
            }
        }
    }

    let mut symbols = Vec::new();
    for (name, &symbol) in scoping.get_bindings(scoping.root_scope_id()) {
        let Some(kind) = kind_of(scoping.symbol_flags(symbol)) else {
            continue;
        };
        let name = name.as_str();
        if require_bindings.contains(name) && !exported.contains(name) {
            continue;
        }
        let name_start = usize::try_from(scoping.symbol_span(symbol).start)?;
        let decl_end = statement_ends.get(name).copied().unwrap_or(name_start + 1);
        let signature = signatures
            .get(name)
            .cloned()
            .or_else(|| top_headers.get(name).cloned())
            .unwrap_or_else(|| lines.text(src, name_start).trim().to_string());
        symbols.push(Symbol {
            name: name.to_string(),
            kind: kind.to_string(),
            line: lines.line_of(name_start),
            end_line: lines.line_of(decl_end.saturating_sub(1).max(name_start)),
            exported: exported.contains(name),
            signature: truncate_signature(&signature, MAX_SYMBOL_SIGNATURE_CHARS),
        });
    }
    collect_class_methods(&ret.program, src, &lines, &exported, &mut symbols)?;
    symbols.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.name.cmp(&b.name)));

    Ok(Extracted {
        parsed: true,
        unparsed_reason: None,
        has_tests: false,
        symbols,
        imports,
        skeleton,
        rust_items: Vec::new(),
        python_items: Vec::new(),
        go_items: Vec::new(),
        sql_items: Vec::new(),
    })
}

fn kind_of(flags: SymbolFlags) -> Option<&'static str> {
    if flags.intersects(SymbolFlags::Import | SymbolFlags::TypeImport) {
        return None;
    }
    Some(if flags.intersects(SymbolFlags::Class) {
        "class"
    } else if flags.intersects(SymbolFlags::Function) {
        "function"
    } else if flags.intersects(SymbolFlags::Interface) {
        "interface"
    } else if flags.intersects(SymbolFlags::TypeAlias) {
        "type"
    } else if flags.intersects(SymbolFlags::Enum) {
        "enum"
    } else if flags.intersects(SymbolFlags::Namespace) {
        "namespace"
    } else if flags.intersects(SymbolFlags::Variable) {
        "variable"
    } else {
        return None;
    })
}

/// True when `spec` matches a path alias configured in the nearest `tsconfig.json` `paths`.
fn matches_tsconfig_alias(abs: &Path, spec: &str, resolver: &Resolver) -> bool {
    let Ok(Some(tsconfig)) = resolver.find_tsconfig(abs) else {
        return false;
    };
    let Some(paths) = &tsconfig.compiler_options.paths else {
        return false;
    };
    paths.keys().any(|pattern| {
        if let Some((prefix, suffix)) = pattern.split_once('*') {
            spec.starts_with(prefix)
                && spec.ends_with(suffix)
                && spec.len() >= prefix.len() + suffix.len()
        } else {
            spec == pattern
        }
    })
}

fn resolve_workspace_specifier(
    spec: &str,
    workspaces: &WorkspaceMap,
    resolver: &Resolver,
) -> Option<oxc_resolver::Resolution> {
    if workspaces.is_empty() {
        return None;
    }
    if let Some(pkg_dir) = workspaces.get(spec) {
        // Node package self-reference resolves `package.json` `exports` (`"."`) natively.
        if let Ok(r) = resolver.resolve(pkg_dir, spec) {
            return Some(r);
        }
        return resolver.resolve(pkg_dir, ".").ok();
    }
    let (pkg_name, subpath) = if spec.starts_with('@') {
        let mut parts = spec.splitn(3, '/');
        let scope = parts.next()?;
        let name = parts.next()?;
        let sub = parts.next()?;
        (format!("{scope}/{name}"), sub)
    } else {
        let (name, sub) = spec.split_once('/')?;
        (name.to_string(), sub)
    };
    let pkg_dir = workspaces.get(&pkg_name)?;
    if let Ok(r) = resolver.resolve(pkg_dir, spec) {
        return Some(r);
    }
    resolver.resolve(pkg_dir, &format!("./{subpath}")).ok()
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_specifier(
    spec: &str,
    kind: ImportKind,
    line: u32,
    weight: u32,
    symbols: String,
    abs: &Path,
    root: &Path,
    resolver: &Resolver,
    workspaces: &WorkspaceMap,
) -> Import {
    let internal_syntax = spec.starts_with('.')
        || spec.starts_with('/')
        || spec.starts_with('#')
        || matches_tsconfig_alias(abs, spec, resolver);
    let mut resolution = match resolver.resolve_file(abs, spec) {
        Ok(r) => Some(r),
        Err(
            ResolveError::TsconfigNotFound(_)
            | ResolveError::TsconfigSelfReference(_)
            | ResolveError::TsconfigCircularExtend(_)
            | ResolveError::TsconfigLoadFailed { .. },
        ) => abs
            .parent()
            .and_then(|dir| resolver.resolve(dir, spec).ok()),
        Err(_) => None,
    };
    if resolution.is_none() && !internal_syntax {
        resolution = resolve_workspace_specifier(spec, workspaces, resolver);
    }
    let target = resolution.map(|r| r.path().to_path_buf());
    let inside = target
        .as_deref()
        .and_then(|p| p.strip_prefix(root).ok())
        .filter(|r| !r.components().any(|c| c.as_os_str() == "node_modules"));
    let in_tree = inside.and_then(rel_string);
    // Resolved outside the tree: external. Unresolved: relative, `#imports`, or tsconfig-aliased
    // specifiers are broken internal imports; other bare specifiers are external packages/builtins.
    let external = in_tree.is_none() && (target.is_some() || !internal_syntax);
    Import {
        specifier: spec.to_string(),
        target: in_tree,
        kind,
        line,
        external,
        weight: weight.max(1),
        symbols,
    }
}

fn is_require_expr(expr: &Expression<'_>) -> bool {
    match expr {
        Expression::CallExpression(call) => {
            call.arguments.len() == 1
                && matches!(&call.callee, Expression::Identifier(id) if id.name == "require")
                && call
                    .arguments
                    .first()
                    .and_then(|a| a.as_expression())
                    .and_then(literal)
                    .is_some()
        }
        Expression::StaticMemberExpression(m) => is_require_expr(&m.object),
        Expression::ComputedMemberExpression(m) => is_require_expr(&m.object),
        Expression::ParenthesizedExpression(p) => is_require_expr(&p.expression),
        Expression::TSAsExpression(t) => is_require_expr(&t.expression),
        Expression::TSSatisfiesExpression(t) => is_require_expr(&t.expression),
        Expression::TSNonNullExpression(t) => is_require_expr(&t.expression),
        _ => false,
    }
}

/// Top-level `const/let/var` bindings initialized directly from CommonJS `require("...")` calls.
/// Excluding these matches ESM `import` (`SymbolFlags::Import`) so `symbol_search` returns pure
/// declarations rather than CommonJS import aliases.
fn collect_require_bindings(program: &Program<'_>, root_require_allowed: bool) -> HashSet<String> {
    let mut out = HashSet::new();
    if !root_require_allowed {
        return out;
    }
    for stmt in &program.body {
        let Statement::VariableDeclaration(decl) = stmt else {
            continue;
        };
        for d in &decl.declarations {
            if d.init.as_ref().is_some_and(is_require_expr) {
                let mut names = Vec::new();
                collect_binding_names(&d.id, &mut names);
                out.extend(names);
            }
        }
    }
    out
}

/// True when the program declares `const/let/var require = createRequire(...)`.
fn has_create_require_binding(program: &Program<'_>) -> bool {
    for stmt in &program.body {
        let Statement::VariableDeclaration(decl) = stmt else {
            continue;
        };
        for d in &decl.declarations {
            if d.id.get_identifier_name().map(|s| s.as_str()) != Some("require") {
                continue;
            }
            let Some(Expression::CallExpression(call)) = &d.init else {
                continue;
            };
            let is_create_require = match &call.callee {
                Expression::Identifier(id) => id.name == "createRequire",
                Expression::StaticMemberExpression(m) => m.property.name == "createRequire",
                _ => false,
            };
            if is_create_require {
                return true;
            }
        }
    }
    false
}

/// Detect CommonJS exports (`module.exports = ...`, `exports.foo = ...`) and add the exported
/// local binding names to `exported`.
fn collect_commonjs_exports(program: &Program<'_>, exported: &mut HashSet<String>) {
    for stmt in &program.body {
        let Statement::ExpressionStatement(expr_stmt) = stmt else {
            continue;
        };
        let Expression::AssignmentExpression(assign) = &expr_stmt.expression else {
            continue;
        };
        if let AssignmentTarget::StaticMemberExpression(m) = &assign.left {
            // `module.exports = ...`
            if matches!(&m.object, Expression::Identifier(id) if id.name == "module")
                && m.property.name == "exports"
            {
                collect_exported_rhs(&assign.right, exported);
            } else if matches!(&m.object, Expression::Identifier(id) if id.name == "exports") {
                // `exports.foo = ...`
                exported.insert(m.property.name.to_string());
                if let Expression::Identifier(id) = &assign.right {
                    exported.insert(id.name.to_string());
                }
            } else if let Expression::StaticMemberExpression(inner) = &m.object
                && matches!(&inner.object, Expression::Identifier(id) if id.name == "module")
                && inner.property.name == "exports"
            {
                // `module.exports.foo = ...`
                exported.insert(m.property.name.to_string());
                if let Expression::Identifier(id) = &assign.right {
                    exported.insert(id.name.to_string());
                }
            }
        }
    }
}

fn collect_exported_rhs(expr: &Expression<'_>, exported: &mut HashSet<String>) {
    match expr {
        Expression::Identifier(id) => {
            exported.insert(id.name.to_string());
        }
        Expression::ObjectExpression(obj) => {
            for prop in &obj.properties {
                if let ObjectPropertyKind::ObjectProperty(p) = prop {
                    if let Some(name) = property_key_name(&p.key) {
                        exported.insert(name);
                    }
                    if let Expression::Identifier(id) = &p.value {
                        exported.insert(id.name.to_string());
                    }
                }
            }
        }
        Expression::FunctionExpression(f) => {
            if let Some(id) = &f.id {
                exported.insert(id.name.to_string());
            }
        }
        Expression::ClassExpression(c) => {
            if let Some(id) = &c.id {
                exported.insert(id.name.to_string());
            }
        }
        _ => {}
    }
}

fn property_key_name(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
        PropertyKey::StringLiteral(s) => s.value.as_str().map(str::to_string),
        _ => None,
    }
}

/// Extract non-private class methods from top-level classes into `symbols`.
fn collect_class_methods(
    program: &Program<'_>,
    src: &str,
    lines: &Lines,
    exported: &HashSet<String>,
    symbols: &mut Vec<Symbol>,
) -> Result<()> {
    for stmt in &program.body {
        let (class, is_exported): (&Class<'_>, bool) = match stmt {
            Statement::ClassDeclaration(c) => (
                c,
                c.id.as_ref()
                    .is_some_and(|i| exported.contains(i.name.as_str())),
            ),
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::ClassDeclaration(c) => (c, true),
                _ => continue,
            },
            Statement::ExportDefaultDeclaration(e) => match &e.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(c) => (c, true),
                _ => continue,
            },
            _ => continue,
        };
        for elem in &class.body.body {
            match elem {
                ClassElement::MethodDefinition(m) => {
                    if m.kind == MethodDefinitionKind::Constructor
                        || matches!(m.accessibility, Some(TSAccessibility::Private))
                        || matches!(m.key, PropertyKey::PrivateIdentifier(_))
                    {
                        continue;
                    }
                    let Some(name) = property_key_name(&m.key) else {
                        continue;
                    };
                    let start = usize::try_from(m.span.start)?;
                    let end = usize::try_from(m.span.end)?;
                    let member_exported =
                        is_exported && !matches!(m.accessibility, Some(TSAccessibility::Protected));
                    symbols.push(Symbol {
                        name,
                        kind: "method".to_string(),
                        line: lines.line_of(start),
                        end_line: lines.line_of(end.saturating_sub(1).max(start)),
                        exported: member_exported,
                        signature: method_header(src, m),
                    });
                }
                ClassElement::PropertyDefinition(p) => {
                    if matches!(p.accessibility, Some(TSAccessibility::Private))
                        || matches!(p.key, PropertyKey::PrivateIdentifier(_))
                    {
                        continue;
                    }
                    let is_fn = matches!(
                        p.value,
                        Some(
                            Expression::ArrowFunctionExpression(_)
                                | Expression::FunctionExpression(_)
                        )
                    );
                    if !is_fn {
                        continue;
                    }
                    let Some(name) = property_key_name(&p.key) else {
                        continue;
                    };
                    let start = usize::try_from(p.span.start)?;
                    let end = usize::try_from(p.span.end)?;
                    let member_exported =
                        is_exported && !matches!(p.accessibility, Some(TSAccessibility::Protected));
                    symbols.push(Symbol {
                        name,
                        kind: "method".to_string(),
                        line: lines.line_of(start),
                        end_line: lines.line_of(end.saturating_sub(1).max(start)),
                        exported: member_exported,
                        signature: prop_fn_header(src, p),
                    });
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn normalize_header(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_space = false;
    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out
}

fn method_header(src: &str, m: &MethodDefinition<'_>) -> String {
    let start = usize::try_from(m.span.start).unwrap_or(0);
    let end = m.value.body.as_ref().map_or(m.span.end, |b| b.span.start);
    let end = usize::try_from(end).unwrap_or(start);
    src.get(start..end)
        .map(normalize_header)
        .unwrap_or_default()
}

fn prop_fn_header(src: &str, p: &PropertyDefinition<'_>) -> String {
    let start = usize::try_from(p.span.start).unwrap_or(0);
    let end = match &p.value {
        Some(Expression::ArrowFunctionExpression(a)) => a.body.span().start,
        Some(Expression::FunctionExpression(f)) => {
            f.body.as_ref().map_or(p.span.end, |b| b.span.start)
        }
        _ => p.span.end,
    };
    let end = usize::try_from(end).unwrap_or(start);
    src.get(start..end)
        .map(normalize_header)
        .unwrap_or_default()
}

fn function_header(src: &str, outer_start: u32, f: &Function<'_>) -> String {
    let start = usize::try_from(outer_start).unwrap_or(0);
    let end = f.body.as_ref().map_or(f.span.end, |b| b.span.start);
    let end = usize::try_from(end).unwrap_or(start);
    src.get(start..end)
        .map(normalize_header)
        .unwrap_or_default()
}

const MAX_SYMBOL_SIGNATURE_CHARS: usize = 240;

fn truncate_signature(raw: &str, max_chars: usize) -> String {
    let normalized = normalize_header(raw);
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

fn class_header(src: &str, outer_start: u32, c: &Class<'_>) -> String {
    let start = usize::try_from(outer_start).unwrap_or(0);
    let body_start = usize::try_from(c.body.span.start).unwrap_or(start);
    src.get(start..body_start)
        .map(normalize_header)
        .unwrap_or_default()
}

fn symbol_decl_header(src: &str, stmt: &Statement<'_>) -> Option<String> {
    match stmt {
        Statement::ClassDeclaration(c) => Some(class_header(src, c.span.start, c)),
        Statement::ExportDeclaration(e) => match &e.declaration {
            Declaration::ClassDeclaration(c) => Some(class_header(src, e.span.start, c)),
            Declaration::TSInterfaceDeclaration(i) => {
                let start = usize::try_from(e.span.start).ok()?;
                let end = usize::try_from(i.body.span.start).ok()?;
                Some(normalize_header(src.get(start..end)?))
            }
            Declaration::TSEnumDeclaration(en) => {
                let start = usize::try_from(e.span.start).ok()?;
                let end = usize::try_from(en.body.span.start).ok()?;
                Some(normalize_header(src.get(start..end)?))
            }
            _ => decl_header(src, stmt),
        },
        Statement::ExportDefaultDeclaration(e) => match &e.declaration {
            ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                Some(class_header(src, e.span.start, c))
            }
            _ => decl_header(src, stmt),
        },
        Statement::TSInterfaceDeclaration(i) => {
            let start = usize::try_from(i.span.start).ok()?;
            let end = usize::try_from(i.body.span.start).ok()?;
            Some(normalize_header(src.get(start..end)?))
        }
        Statement::TSEnumDeclaration(en) => {
            let start = usize::try_from(en.span.start).ok()?;
            let end = usize::try_from(en.body.span.start).ok()?;
            Some(normalize_header(src.get(start..end)?))
        }
        _ => decl_header(src, stmt),
    }
}

fn compact_ts_signature(stmt: &Statement<'_>, code: &str) -> String {
    if let Some(h) = symbol_decl_header(code, stmt)
        && !h.is_empty()
    {
        return truncate_signature(&h, MAX_SYMBOL_SIGNATURE_CHARS);
    }
    truncate_signature(stmt.span().source_text(code), MAX_SYMBOL_SIGNATURE_CHARS)
}

fn class_skeleton(src: &str, outer_start: u32, c: &Class<'_>) -> String {
    let start = usize::try_from(outer_start).unwrap_or(0);
    let body_start = usize::try_from(c.body.span.start).unwrap_or(start);
    let head = src
        .get(start..body_start)
        .map(normalize_header)
        .unwrap_or_default();
    let mut members = Vec::new();
    for elem in &c.body.body {
        match elem {
            ClassElement::MethodDefinition(m) => {
                if matches!(m.accessibility, Some(TSAccessibility::Private))
                    || matches!(m.key, PropertyKey::PrivateIdentifier(_))
                {
                    continue;
                }
                let h = method_header(src, m);
                if !h.is_empty() {
                    members.push(format!("  {h};"));
                }
            }
            ClassElement::PropertyDefinition(p) => {
                if matches!(p.accessibility, Some(TSAccessibility::Private))
                    || matches!(p.key, PropertyKey::PrivateIdentifier(_))
                {
                    continue;
                }
                if matches!(
                    p.value,
                    Some(
                        Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
                    )
                ) {
                    let h = prop_fn_header(src, p);
                    if !h.is_empty() {
                        members.push(format!("  {h};"));
                    }
                }
            }
            _ => {}
        }
    }
    if members.is_empty() {
        format!("{head} {{}}")
    } else {
        format!("{head} {{\n{}\n}}", members.join("\n"))
    }
}

fn decl_header(src: &str, stmt: &Statement<'_>) -> Option<String> {
    match stmt {
        Statement::FunctionDeclaration(f) => Some(function_header(src, f.span.start, f)),
        Statement::ClassDeclaration(c) => Some(class_skeleton(src, c.span.start, c)),
        Statement::ExportDeclaration(e) => match &e.declaration {
            Declaration::FunctionDeclaration(f) => Some(function_header(src, e.span.start, f)),
            Declaration::ClassDeclaration(c) => Some(class_skeleton(src, e.span.start, c)),
            Declaration::VariableDeclaration(v) => {
                let first = v.declarations.first()?;
                match &first.init {
                    Some(Expression::ArrowFunctionExpression(a)) => {
                        let start = usize::try_from(e.span.start).ok()?;
                        let end = usize::try_from(a.body.span().start).ok()?;
                        Some(normalize_header(src.get(start..end)?))
                    }
                    Some(Expression::FunctionExpression(f)) => {
                        let start = usize::try_from(e.span.start).ok()?;
                        let end =
                            usize::try_from(f.body.as_ref().map_or(f.span.end, |b| b.span.start))
                                .ok()?;
                        Some(normalize_header(src.get(start..end)?))
                    }
                    _ => None,
                }
            }
            _ => None,
        },
        Statement::ExportDefaultDeclaration(e) => match &e.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                Some(function_header(src, e.span.start, f))
            }
            ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                Some(class_skeleton(src, e.span.start, c))
            }
            _ => None,
        },
        _ => None,
    }
}

/// A literal specifier passed to `import()` or `require()`, at byte offset `start`.
struct CallImport {
    specifier: String,
    kind: ImportKind,
    start: u32,
}

/// Literal specifiers passed to `import()` and an unshadowed `require()`.
struct Calls {
    found: Vec<CallImport>,
    root_require_allowed: bool,
    shadow_depth: usize,
}

fn literal(e: &Expression<'_>) -> Option<String> {
    match e {
        Expression::StringLiteral(s) => s.value.as_str().map(str::to_string),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() => t
            .quasis
            .first()
            .and_then(|q| q.value.cooked)
            .and_then(|c| c.as_str())
            .map(str::to_string),
        _ => None,
    }
}

fn params_shadow_require(params: &oxc::ast::ast::FormalParameters<'_>) -> bool {
    let mut names = Vec::new();
    for p in &params.items {
        collect_binding_names(&p.pattern, &mut names);
    }
    if let Some(rest) = &params.rest {
        collect_binding_names(&rest.rest.argument, &mut names);
    }
    names.iter().any(|n| n == "require")
}

impl<'a> Visit<'a> for Calls {
    fn visit_function(&mut self, f: &Function<'a>, flags: oxc::syntax::scope::ScopeFlags) {
        let shadows = params_shadow_require(&f.params);
        if shadows {
            self.shadow_depth += 1;
        }
        walk::walk_function(self, f, flags);
        if shadows {
            self.shadow_depth -= 1;
        }
    }

    fn visit_arrow_function_expression(&mut self, a: &oxc::ast::ast::ArrowFunctionExpression<'a>) {
        let shadows = params_shadow_require(&a.params);
        if shadows {
            self.shadow_depth += 1;
        }
        walk::walk_arrow_function_expression(self, a);
        if shadows {
            self.shadow_depth -= 1;
        }
    }

    fn visit_import_expression(&mut self, e: &ImportExpression<'a>) {
        if let Some(spec) = literal(&e.source) {
            self.found.push(CallImport {
                specifier: spec,
                kind: ImportKind::Dynamic,
                start: e.span.start,
            });
        }
        walk::walk_import_expression(self, e);
    }

    fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
        if self.root_require_allowed
            && self.shadow_depth == 0
            && e.arguments.len() == 1
            && matches!(&e.callee, Expression::Identifier(id) if id.name == "require")
            && let Some(spec) = e
                .arguments
                .first()
                .and_then(|a| a.as_expression())
                .and_then(literal)
        {
            self.found.push(CallImport {
                specifier: spec,
                kind: ImportKind::Require,
                start: e.span.start,
            });
        }
        walk::walk_call_expression(self, e);
    }
}

/// The `.d.ts` or header skeleton for a file and, per declared name, its declaration text.
#[derive(Default)]
struct Declarations {
    skeleton: Option<String>,
    signatures: HashMap<String, String>,
}

fn span_has_diag(span: Span, diag_ranges: &[(u32, u32)]) -> bool {
    diag_ranges
        .iter()
        .any(|&(s, e)| s < span.end && e > span.start)
}

fn stmt_lacks_return_type(stmt: &Statement<'_>) -> bool {
    match stmt {
        Statement::FunctionDeclaration(f) => f.return_type.is_none(),
        Statement::ExportDeclaration(e) => match &e.declaration {
            Declaration::FunctionDeclaration(f) => f.return_type.is_none(),
            Declaration::VariableDeclaration(v) => v.declarations.iter().any(|d| {
                d.type_annotation.is_none()
                    && match &d.init {
                        Some(Expression::ArrowFunctionExpression(a)) => a.return_type.is_none(),
                        Some(Expression::FunctionExpression(f)) => f.return_type.is_none(),
                        _ => false,
                    }
            }),
            _ => false,
        },
        Statement::ExportDefaultDeclaration(e) => match &e.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(f) => f.return_type.is_none(),
            _ => false,
        },
        _ => false,
    }
}

fn ts_declarations<'a>(alloc: &'a Allocator, program: &Program<'a>, src: &str) -> Declarations {
    let mut dts =
        IsolatedDeclarations::new(alloc, IsolatedDeclarationsOptions::default()).build(program);
    let mut diag_ranges: Vec<(u32, u32)> = Vec::new();
    for diag in &dts.diagnostics {
        for label in &diag.labels {
            let s = label.offset();
            let e = s.saturating_add(label.len()).max(s.saturating_add(1));
            diag_ranges.push((s, e));
        }
    }
    // Strip `import` declarations so skeletons contain declarations rather than import/license boilerplate.
    dts.program
        .body
        .retain(|stmt| !matches!(stmt, Statement::ImportDeclaration(_)));
    let code = Codegen::new()
        .with_options(CodegenOptions {
            comments: CommentOptions::disabled(),
            ..CodegenOptions::default()
        })
        .build(&dts.program)
        .code;

    // Collect source-faithful fallback headers for any declaration that triggered an
    // IsolatedDeclarations diagnostic or lacked an explicit return type (where oxc may fabricate
    // `: {}`, `: unknown`, or an empty return type).
    let mut fallbacks: HashMap<String, String> = HashMap::new();
    for decl in top_level_declarations(program) {
        if span_has_diag(decl.span, &diag_ranges) || stmt_lacks_return_type(decl.stmt) {
            let header = decl_header(src, decl.stmt).unwrap_or_else(|| {
                let start = usize::try_from(decl.span.start).unwrap_or(0);
                src.get(start..)
                    .and_then(|s| s.lines().next())
                    .unwrap_or_default()
                    .trim()
                    .to_string()
            });
            for name in decl.names {
                fallbacks.insert(name, header.clone());
            }
        }
    }

    let reparse_alloc = Allocator::default();
    let reparsed = Parser::new(&reparse_alloc, &code, SourceType::d_ts()).parse();
    let mut signatures: HashMap<String, String> = HashMap::new();
    let mut skeleton_parts: Vec<String> = Vec::new();
    let mut emitted_fallbacks: HashSet<String> = HashSet::new();

    for stmt in &reparsed.program.body {
        let names = statement_names(stmt);
        let fallback_hit = names
            .iter()
            .find_map(|n| fallbacks.get(n).map(|h| (n.clone(), h.clone())));
        if let Some((name, header)) = fallback_hit {
            if emitted_fallbacks.insert(name.clone()) {
                skeleton_parts.push(header.clone());
            }
            for n in names {
                signatures.insert(n, header.clone());
            }
        } else {
            let text = stmt.span().source_text(&code).trim();
            if !text.is_empty() {
                skeleton_parts.push(text.to_string());
                let sig = compact_ts_signature(stmt, &code);
                for name in names {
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
        }
    }
    let joined = skeleton_parts.join("\n");
    let skeleton = (!joined.trim().is_empty()).then_some(joined);
    Declarations {
        skeleton,
        signatures,
    }
}

fn js_declarations(program: &Program<'_>, src: &str, exported: &HashSet<String>) -> Declarations {
    let mut parts = Vec::new();
    let mut signatures = HashMap::new();
    for decl in top_level_declarations(program) {
        let is_exp = decl.names.iter().any(|n| exported.contains(n));
        if let Some(header) = decl_header(src, decl.stmt) {
            if is_exp {
                parts.push(header.clone());
            }
            let sig = symbol_decl_header(src, decl.stmt).unwrap_or(header);
            let sig = truncate_signature(&sig, MAX_SYMBOL_SIGNATURE_CHARS);
            for n in decl.names {
                signatures.entry(n).or_insert_with(|| sig.clone());
            }
        } else if is_exp {
            let start = usize::try_from(decl.span.start).unwrap_or(0);
            if let Some(first_line) = src.get(start..).and_then(|s| s.lines().next()) {
                let t = first_line.trim().to_string();
                if !t.is_empty() {
                    parts.push(t);
                }
            }
        }
    }
    let joined = parts.join("\n");
    Declarations {
        skeleton: (!joined.trim().is_empty()).then_some(joined),
        signatures,
    }
}

/// A top-level declaration statement (exported or not) and the names it declares.
struct TopLevel<'a> {
    span: Span,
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
            out.push(TopLevel {
                span: stmt.span(),
                stmt,
                names,
            });
        }
    }
    out
}

fn collect_binding_names(pat: &BindingPattern<'_>, out: &mut Vec<String>) {
    match pat {
        BindingPattern::BindingIdentifier(id) => out.push(id.name.to_string()),
        BindingPattern::ObjectPattern(o) => {
            for prop in &o.properties {
                collect_binding_names(&prop.value, out);
            }
            if let Some(rest) = &o.rest {
                collect_binding_names(&rest.argument, out);
            }
        }
        BindingPattern::ArrayPattern(a) => {
            for elem in a.elements.iter().flatten() {
                collect_binding_names(elem, out);
            }
            if let Some(rest) = &a.rest {
                collect_binding_names(&rest.argument, out);
            }
        }
        BindingPattern::AssignmentPattern(a) => collect_binding_names(&a.left, out),
    }
}

fn declared_names(d: &Declaration<'_>) -> Vec<String> {
    match d {
        Declaration::VariableDeclaration(v) => {
            let mut out = Vec::new();
            for decl in &v.declarations {
                collect_binding_names(&decl.id, &mut out);
            }
            out
        }
        Declaration::FunctionDeclaration(f) => f.id.iter().map(|i| i.name.to_string()).collect(),
        Declaration::ClassDeclaration(c) => c.id.iter().map(|i| i.name.to_string()).collect(),
        Declaration::TSTypeAliasDeclaration(t) => vec![t.id.name.to_string()],
        Declaration::TSInterfaceDeclaration(i) => vec![i.id.name.to_string()],
        Declaration::TSEnumDeclaration(e) => vec![e.id.name.to_string()],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fixture file: work-tree relative path and contents.
    struct File<'a> {
        path: &'a str,
        text: &'a str,
    }

    fn file<'a>(path: &'a str, text: &'a str) -> File<'a> {
        File { path, text }
    }

    fn run(files: &[File<'_>], target: &str) -> Extracted {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        for f in files {
            let abs = root.join(f.path);
            std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
            std::fs::write(abs, f.text).unwrap();
        }
        let abs = root.join(target);
        let src = std::fs::read_to_string(&abs).unwrap();
        let mut workspaces = WorkspaceMap::new();
        for f in files {
            if f.path.ends_with("package.json")
                && let Ok(v) = serde_json::from_str::<serde_json::Value>(f.text)
                && let Some(name) = v.get("name").and_then(serde_json::Value::as_str)
            {
                let pkg_dir = root.join(f.path).parent().unwrap().to_path_buf();
                workspaces.insert(name.to_string(), pkg_dir);
            }
        }
        extract(&abs, &root, &src, &resolver(), &workspaces).unwrap()
    }

    #[test]
    fn imports_are_classified_and_resolved() {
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
        );
        let by_spec: HashMap<&str, &Import> = x
            .imports
            .iter()
            .map(|i| (i.specifier.as_str(), i))
            .collect();
        assert_eq!(by_spec["./b"].kind, ImportKind::Static);
        assert_eq!(by_spec["./b"].target.as_deref(), Some("src/b.ts"));
        assert_eq!(by_spec["./t"].kind, ImportKind::Type);
        assert_eq!(by_spec["./c"].kind, ImportKind::ReExport);
        assert_eq!(by_spec["./d"].kind, ImportKind::Dynamic);
        assert_eq!(by_spec["./d"].target.as_deref(), Some("src/d.ts"));
        assert_eq!(by_spec["./e"].kind, ImportKind::Require);
        assert_eq!(by_spec["./e"].target.as_deref(), Some("src/e.js"));
        assert!(by_spec["zod"].external && by_spec["zod"].target.is_none());
        assert!(!by_spec["./missing"].external && by_spec["./missing"].target.is_none());
        assert_eq!(by_spec["./missing"].line, 7);
    }

    #[test]
    fn esm_typescript_js_extension_aliases_and_tsconfig_paths() {
        let x = run(
            &[
                file(
                    "tsconfig.json",
                    r#"{"compilerOptions":{"baseUrl":".","paths":{"@/*":["src/*"]}}}"#,
                ),
                file("src/helper.ts", "export const h = 1;\n"),
                file(
                    "src/main.ts",
                    "import { h } from './helper.js';\nimport { h as aliasH } from '@/helper';\nimport { x } from '@/missing';\nimport { y } from '#internal/gone';\nexport const v = [h, aliasH, x, y];\n",
                ),
            ],
            "src/main.ts",
        );
        let by_spec: HashMap<&str, &Import> = x
            .imports
            .iter()
            .map(|i| (i.specifier.as_str(), i))
            .collect();
        assert_eq!(
            by_spec["./helper.js"].target.as_deref(),
            Some("src/helper.ts")
        );
        assert_eq!(by_spec["@/helper"].target.as_deref(), Some("src/helper.ts"));
        assert!(!by_spec["@/helper"].external);
        assert!(!by_spec["@/missing"].external && by_spec["@/missing"].target.is_none());
        assert!(!by_spec["#internal/gone"].external && by_spec["#internal/gone"].target.is_none());
    }

    #[test]
    fn jsx_in_js_commonjs_exports_create_require_and_class_methods() {
        let jsx = run(
            &[file(
                "App.js",
                "export function App() {\n  return <div className=\"ok\">hi</div>;\n}\n",
            )],
            "App.js",
        );
        assert!(jsx.parsed);
        assert!(jsx.symbols.iter().any(|s| s.name == "App" && s.exported));

        let cjs = run(
            &[
                file("b.js", "module.exports = 1;\n"),
                file(
                    "a.mjs",
                    "import { createRequire } from 'node:module';\nconst require = createRequire(import.meta.url);\nconst b = require('./b.js');\nfunction helper(require) { return require('./ignored'); }\nfunction pubFn() { return b; }\nmodule.exports = { pubFn };\nexport class Service {\n  async login(user) { return user; }\n  #secret() {}\n}\n",
                ),
            ],
            "a.mjs",
        );
        assert!(
            cjs.imports
                .iter()
                .any(|i| i.specifier == "./b.js" && i.target.as_deref() == Some("b.js")),
            "{:?}",
            cjs.imports
        );
        assert!(
            !cjs.imports.iter().any(|i| i.specifier == "./ignored"),
            "parameter-shadowed require must be ignored: {:?}",
            cjs.imports
        );
        assert!(cjs.symbols.iter().any(|s| s.name == "pubFn" && s.exported));
        assert!(
            cjs.symbols
                .iter()
                .any(|s| s.name == "login" && s.kind == "method" && s.exported)
        );
        assert!(!cjs.symbols.iter().any(|s| s.name == "secret"));
    }

    #[test]
    fn shadowed_require_is_not_an_import() {
        let x = run(
            &[file(
                "a.js",
                "function require(x) { return x; }\nrequire('./b');\n",
            )],
            "a.js",
        );
        assert!(
            x.imports.is_empty(),
            "{:?}",
            x.imports.iter().map(|i| &i.specifier).collect::<Vec<_>>()
        );
    }

    #[test]
    fn symbols_exports_and_declaration_signatures() {
        let x = run(
            &[file(
                "a.ts",
                "/** License header */\nimport { x } from 'pkg';\nexport function card({ title }: { title: string }): string {\n  const local = title;\n  return local;\n}\nexport function inferred(n: number) {\n  return { doubled: n * 2 };\n}\ninterface Props { a: number }\nexport const make = (p: Props): number => p.a;\nexport default class Widget {}\n",
            )],
            "a.ts",
        );
        let names: Vec<String> = x
            .symbols
            .iter()
            .map(|s| format!("{} {} {}", s.name, s.kind, s.exported))
            .collect();
        assert_eq!(
            names,
            [
                "card function true",
                "inferred function true",
                "Props interface false",
                "make variable true",
                "Widget class true"
            ]
        );
        let card = &x.symbols[0];
        assert_eq!(card.line, 3);
        assert_eq!(card.end_line, 6);
        assert!(
            card.signature.contains("card({ title }: {"),
            "{}",
            card.signature
        );
        assert!(card.signature.contains("): string"), "{}", card.signature);
        assert!(!card.signature.contains("local"), "{}", card.signature);

        let inferred = &x.symbols[1];
        assert!(
            !inferred.signature.contains(": {}"),
            "inferred return type must not fabricate `: {{}}`: {}",
            inferred.signature
        );
        assert!(
            inferred
                .signature
                .contains("export function inferred(n: number)"),
            "{}",
            inferred.signature
        );

        let skel = x.skeleton.as_deref().unwrap();
        assert!(!skel.contains("License header"), "{skel}");
        assert!(!skel.contains("import { x }"), "{skel}");
        assert!(
            skel.contains("export declare const make: (p: Props) => number;"),
            "{skel}"
        );
    }

    #[test]
    fn fatal_parse_errors_mark_the_file_unparsed() {
        let x = run(&[file("a.ts", "export function (((")], "a.ts");
        assert!(!x.parsed);
        assert_eq!(x.unparsed_reason.as_deref(), Some("syntax error"));
    }

    #[test]
    fn tsconfig_with_uninstalled_extends_still_resolves_relative_and_package_imports() {
        let x = run(
            &[
                file(
                    "pkg/tsconfig.json",
                    r#"{"extends":"@tsconfig/strictest/tsconfig.json","compilerOptions":{"moduleResolution":"Bundler"}}"#,
                ),
                file("pkg/src/dir/index.ts", "export const fromDir = 1;\n"),
                file("pkg/src/entry/helper.ts", "export const h = 2;\n"),
                file(
                    "pkg/src/entry/main.ts",
                    "import { h } from './helper';\nimport { h as hJs } from './helper.js';\nimport { fromDir } from '../dir';\nimport { gone } from './missing';\nimport * as t from '@babel/types';\nexport const out = [h, hJs, fromDir, gone, t];\n",
                ),
            ],
            "pkg/src/entry/main.ts",
        );
        let by_spec: HashMap<&str, &Import> = x
            .imports
            .iter()
            .map(|i| (i.specifier.as_str(), i))
            .collect();
        assert_eq!(
            by_spec["./helper"].target.as_deref(),
            Some("pkg/src/entry/helper.ts")
        );
        assert!(!by_spec["./helper"].external);
        assert_eq!(
            by_spec["./helper.js"].target.as_deref(),
            Some("pkg/src/entry/helper.ts")
        );
        assert!(!by_spec["./helper.js"].external);
        assert_eq!(
            by_spec["../dir"].target.as_deref(),
            Some("pkg/src/dir/index.ts")
        );
        assert!(!by_spec["../dir"].external);
        assert!(!by_spec["./missing"].external && by_spec["./missing"].target.is_none());
        assert!(by_spec["@babel/types"].external && by_spec["@babel/types"].target.is_none());
    }

    #[test]
    fn commonjs_require_bindings_are_excluded_from_symbols() {
        let x = run(
            &[
                file("env.js", "module.exports = function getEnv() {};\n"),
                file(
                    "app.js",
                    "const getEnv = require('./env');\nconst { TestEnvironment: NodeEnvironment } = require('jest-environment-node');\nconst helper = require('./env').default;\nclass CustomEnvironment extends NodeEnvironment {}\nfunction createEnvironment() { return getEnv(); }\nmodule.exports = { CustomEnvironment, createEnvironment, helper };\n",
                ),
            ],
            "app.js",
        );
        let sym_names: Vec<&str> = x.symbols.iter().map(|s| s.name.as_str()).collect();
        assert!(
            !sym_names.contains(&"getEnv"),
            "local require binding must not be a symbol: {sym_names:?}"
        );
        assert!(
            !sym_names.contains(&"NodeEnvironment"),
            "destructured require binding must not be a symbol: {sym_names:?}"
        );
        assert!(
            sym_names.contains(&"CustomEnvironment"),
            "class declaration must be kept: {sym_names:?}"
        );
        assert!(
            sym_names.contains(&"createEnvironment"),
            "function declaration must be kept: {sym_names:?}"
        );
        assert!(
            sym_names.contains(&"helper"),
            "re-exported require binding is kept: {sym_names:?}"
        );
    }

    #[test]
    fn large_ts_class_and_type_signatures_stay_compact_without_duplicating_methods() {
        let methods: String = (0..30)
            .map(|i| format!("  method{i}(arg: string): number {{ return {i}; }}\n"))
            .collect();
        let union: String = (0..40)
            .map(|i| format!("  | {{ kind: 'variant_{i}'; payload: string; index: number }}"))
            .collect::<Vec<_>>()
            .join("\n");
        let src = format!(
            "export class HugeService {{\n{methods}}}\nexport type HugeUnion =\n{union};\n"
        );
        let x = run(&[file("huge.ts", &src)], "huge.ts");
        let cls = x
            .symbols
            .iter()
            .find(|s| s.name == "HugeService" && s.kind == "class")
            .unwrap();
        assert!(
            cls.signature.len() <= 80 && !cls.signature.contains("method0"),
            "class signature must be compact header only: {}",
            cls.signature
        );
        let u = x
            .symbols
            .iter()
            .find(|s| s.name == "HugeUnion" && s.kind == "type")
            .unwrap();
        assert!(
            u.signature.chars().count() <= MAX_SYMBOL_SIGNATURE_CHARS,
            "type alias signature must be bounded: len={}",
            u.signature.len()
        );
        assert!(
            x.symbols
                .iter()
                .any(|s| s.name == "method0" && s.kind == "method"),
            "class methods remain indexed individually"
        );
        assert!(
            x.skeleton.as_deref().unwrap().contains("method0"),
            "file skeleton retains class declarations"
        );
    }

    #[test]
    fn workspace_packages_resolve_without_node_modules() {
        let x = run(
            &[
                file(
                    "packages/shared/package.json",
                    r#"{"name":"@ws/shared","exports":{".":"./src/index.ts","./util":"./src/util.ts"}}"#,
                ),
                file("packages/shared/src/index.ts", "export const root = 1;\n"),
                file("packages/shared/src/util.ts", "export const util = 2;\n"),
                file(
                    "packages/app/src/main.ts",
                    "import { root } from '@ws/shared';\nimport { util } from '@ws/shared/util';\nexport const out = root + util;\n",
                ),
            ],
            "packages/app/src/main.ts",
        );
        let by_spec: HashMap<&str, &Import> = x
            .imports
            .iter()
            .map(|i| (i.specifier.as_str(), i))
            .collect();
        assert_eq!(
            by_spec["@ws/shared"].target.as_deref(),
            Some("packages/shared/src/index.ts")
        );
        assert!(!by_spec["@ws/shared"].external);
        assert_eq!(
            by_spec["@ws/shared/util"].target.as_deref(),
            Some("packages/shared/src/util.ts")
        );
        assert!(!by_spec["@ws/shared/util"].external);
    }
}
