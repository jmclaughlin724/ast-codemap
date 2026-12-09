//! JavaScript and TypeScript extraction with upstream `oxc` (`Parser`, `SemanticBuilder`,
//! `IsolatedDeclarations`, `Codegen`, and `oxc_resolver`).

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
};

use anyhow::Result;
use oxc::{
    allocator::Allocator,
    ast::{
        AstKind,
        ast::{
            AssignmentTarget, BindingPattern, Declaration, ExportDefaultDeclarationKind,
            Expression, MethodDefinitionKind, ObjectPropertyKind, Program, PropertyKey, Statement,
            TSAccessibility,
        },
    },
    codegen::{Codegen, CodegenOptions, CommentOptions},
    isolated_declarations::{IsolatedDeclarations, IsolatedDeclarationsOptions},
    parser::Parser,
    semantic::{Semantic, SemanticBuilder},
    span::{GetSpan, SourceType, Span},
    syntax::{
        module_record::{ExportExportName, ExportImportName, ExportLocalName, ImportImportName},
        symbol::{SymbolFlags, SymbolId},
    },
};
use oxc_resolver::{ResolveError, ResolveOptions, Resolver, TsconfigDiscovery};

use crate::{
    inventory::{Extracted, Import, Lines, Symbol},
    repo::rel_string,
    store::ImportKind,
};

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

pub fn extract(
    abs: &Path,
    root: &Path,
    src: &str,
    resolver: &Resolver,
    workspaces: &HashMap<String, PathBuf>,
) -> Result<Extracted> {
    let mut source_type = SourceType::from_path(abs).unwrap_or_default();
    if source_type.is_javascript() {
        source_type = source_type.with_jsx(true);
    }
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, source_type).parse();
    if ret.fatal_error {
        return Ok(Extracted::unparsed("syntax error"));
    }
    let is_typescript = source_type.is_typescript();
    let lines = Lines::new(src);
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&ret.program)
        .semantic;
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
        let (target, external) = resolve_specifier(spec.as_str(), abs, root, resolver, workspaces);
        imports.push(Import {
            specifier: spec.to_string(),
            target,
            kind,
            line: lines.line_of(usize::try_from(start)?),
            external,
            weight: weight.max(1),
            symbols: symbols_str,
        });
    }

    let create_require_sym: Option<SymbolId> = if has_create_require_binding(&ret.program) {
        scoping.get_root_binding("require".into())
    } else {
        None
    };
    let root_require_allowed =
        scoping.get_root_binding("require".into()).is_none() || create_require_sym.is_some();

    let mut has_tests = false;
    for node in semantic.nodes().iter() {
        match node.kind() {
            AstKind::ImportExpression(e) => {
                if let Some(spec) = literal(&e.source) {
                    let (target, external) =
                        resolve_specifier(&spec, abs, root, resolver, workspaces);
                    imports.push(Import {
                        specifier: spec,
                        target,
                        kind: ImportKind::Dynamic,
                        line: lines.line_of(usize::try_from(e.span.start)?),
                        external,
                        weight: 1,
                        symbols: String::new(),
                    });
                }
            }
            AstKind::CallExpression(e) => {
                if e.arguments.len() == 1
                    && let Expression::Identifier(id) = &e.callee
                    && id.name == "require"
                    && let Some(spec) = e
                        .arguments
                        .first()
                        .and_then(|a| a.as_expression())
                        .and_then(literal)
                {
                    let resolved_sym = id
                        .reference_id
                        .get()
                        .and_then(|rid| scoping.get_reference(rid).symbol_id());
                    if resolved_sym.is_none()
                        || (create_require_sym.is_some() && resolved_sym == create_require_sym)
                    {
                        let (target, external) =
                            resolve_specifier(&spec, abs, root, resolver, workspaces);
                        imports.push(Import {
                            specifier: spec,
                            target,
                            kind: ImportKind::Require,
                            line: lines.line_of(usize::try_from(e.span.start)?),
                            external,
                            weight: 1,
                            symbols: String::new(),
                        });
                    }
                }
                if !has_tests && is_test_call(&e.callee, &semantic) {
                    has_tests = true;
                }
            }
            _ => {}
        }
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
    collect_commonjs_exports(&semantic, &mut exported);

    let Declarations {
        skeleton,
        signatures,
    } = if is_typescript {
        ts_declarations(&alloc, &ret.program)
    } else {
        js_declarations(&ret.program, &exported)
    };

    let require_bindings = collect_require_bindings(&ret.program, root_require_allowed);

    let mut statement_ends: HashMap<String, usize> = HashMap::new();
    for decl in top_level_declarations(&ret.program) {
        let end = usize::try_from(decl.span.end)?;
        for name in decl.names {
            statement_ends.insert(name, end);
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
    collect_class_members(&semantic, src, &lines, &exported, &mut symbols)?;
    symbols.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.name.cmp(&b.name)));

    Ok(Extracted {
        parsed: true,
        unparsed_reason: None,
        has_tests,
        symbols,
        imports,
        skeleton,
        rust_items: Vec::new(),
        python_items: Vec::new(),
        go_items: Vec::new(),
        sql_items: Vec::new(),
    })
}

fn is_test_call(callee: &Expression<'_>, semantic: &Semantic<'_>) -> bool {
    let ident = match callee {
        Expression::Identifier(id) => id,
        Expression::StaticMemberExpression(m) => {
            if let Expression::Identifier(id) = &m.object {
                id
            } else {
                return false;
            }
        }
        _ => return false,
    };
    if !matches!(ident.name.as_str(), "test" | "it" | "describe" | "suite") {
        return false;
    }
    let scoping = semantic.scoping();
    let sym = ident
        .reference_id
        .get()
        .and_then(|rid| scoping.get_reference(rid).symbol_id());
    match sym {
        None => true,
        Some(sid) => scoping.symbol_flags(sid).intersects(SymbolFlags::Import),
    }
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
    workspaces: &HashMap<String, PathBuf>,
    resolver: &Resolver,
) -> Option<oxc_resolver::Resolution> {
    if workspaces.is_empty() {
        return None;
    }
    if let Some(pkg_dir) = workspaces.get(spec) {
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

pub fn resolve_specifier(
    spec: &str,
    abs: &Path,
    root: &Path,
    resolver: &Resolver,
    workspaces: &HashMap<String, PathBuf>,
) -> (Option<String>, bool) {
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
    let external = in_tree.is_none() && (target.is_some() || !internal_syntax);
    (in_tree, external)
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

/// Detect top-level CommonJS exports (`module.exports = ...`, `exports.foo = ...`), collecting
/// object properties only when their direct AST parent is the assigned object literal itself.
fn collect_commonjs_exports(semantic: &Semantic<'_>, exported: &mut HashSet<String>) {
    let nodes = semantic.nodes();
    for node in nodes.iter() {
        let AstKind::AssignmentExpression(assign) = node.kind() else {
            continue;
        };
        let parent = nodes.parent_node(node.id());
        if !matches!(parent.kind(), AstKind::ExpressionStatement(_))
            || !matches!(nodes.parent_kind(parent.id()), AstKind::Program(_))
        {
            continue;
        }
        let AssignmentTarget::StaticMemberExpression(m) = &assign.left else {
            continue;
        };
        if matches!(&m.object, Expression::Identifier(id) if id.name == "module")
            && m.property.name == "exports"
        {
            match &assign.right {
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
        } else if matches!(&m.object, Expression::Identifier(id) if id.name == "exports") {
            exported.insert(m.property.name.to_string());
            if let Expression::Identifier(id) = &assign.right {
                exported.insert(id.name.to_string());
            }
        } else if let Expression::StaticMemberExpression(inner) = &m.object
            && matches!(&inner.object, Expression::Identifier(id) if id.name == "module")
            && inner.property.name == "exports"
        {
            exported.insert(m.property.name.to_string());
            if let Expression::Identifier(id) = &assign.right {
                exported.insert(id.name.to_string());
            }
        }
    }
}

fn property_key_name(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
        PropertyKey::StringLiteral(s) => s.value.as_str().map(str::to_string),
        _ => None,
    }
}

/// Collect class methods and arrow/function properties strictly whose immediate semantic parent is
/// a top-level class declaration's `ClassBody` (enforcing "Only collect a property whose parent is
/// the declaration itself").
fn collect_class_members(
    semantic: &Semantic<'_>,
    src: &str,
    lines: &Lines,
    exported: &HashSet<String>,
    symbols: &mut Vec<Symbol>,
) -> Result<()> {
    let nodes = semantic.nodes();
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
                let Some(name) = property_key_name(&m.key) else {
                    continue;
                };
                let start = usize::try_from(m.span.start)?;
                let end = usize::try_from(m.span.end)?;
                let member_exported =
                    is_exported && !matches!(m.accessibility, Some(TSAccessibility::Protected));
                let sig = lines.text(src, start).trim().to_string();
                symbols.push(Symbol {
                    name,
                    kind: "method".to_string(),
                    line: lines.line_of(start),
                    end_line: lines.line_of(end.saturating_sub(1).max(start)),
                    exported: member_exported,
                    signature: truncate_signature(&sig, MAX_SYMBOL_SIGNATURE_CHARS),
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
                let Some(name) = property_key_name(&p.key) else {
                    continue;
                };
                let start = usize::try_from(p.span.start)?;
                let end = usize::try_from(p.span.end)?;
                let member_exported =
                    is_exported && !matches!(p.accessibility, Some(TSAccessibility::Protected));
                let sig = lines.text(src, start).trim().to_string();
                symbols.push(Symbol {
                    name,
                    kind: "method".to_string(),
                    line: lines.line_of(start),
                    end_line: lines.line_of(end.saturating_sub(1).max(start)),
                    exported: member_exported,
                    signature: truncate_signature(&sig, MAX_SYMBOL_SIGNATURE_CHARS),
                });
            }
            _ => {}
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

#[derive(Default)]
struct Declarations {
    skeleton: Option<String>,
    signatures: HashMap<String, String>,
}

/// Emit TypeScript `.d.ts` skeletons and signatures strictly via upstream
/// `oxc::isolated_declarations::IsolatedDeclarations` + `oxc::codegen::Codegen`.
fn ts_declarations<'a>(alloc: &'a Allocator, program: &Program<'a>) -> Declarations {
    let mut dts =
        IsolatedDeclarations::new(alloc, IsolatedDeclarationsOptions::default()).build(program);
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

    let reparse_alloc = Allocator::default();
    let reparsed = Parser::new(&reparse_alloc, &code, SourceType::d_ts()).parse();
    let mut signatures: HashMap<String, String> = HashMap::new();
    let mut skeleton_parts: Vec<String> = Vec::new();
    for stmt in &reparsed.program.body {
        let text = stmt.span().source_text(&code).trim();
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

/// Emit plain JavaScript declaration skeletons via upstream `oxc::codegen::Codegen`.
fn js_declarations(program: &Program<'_>, exported: &HashSet<String>) -> Declarations {
    let code = Codegen::new()
        .with_options(CodegenOptions {
            comments: CommentOptions::disabled(),
            ..CodegenOptions::default()
        })
        .build(program)
        .code;
    let alloc = Allocator::default();
    let reparsed = Parser::new(&alloc, &code, SourceType::jsx()).parse();
    let mut parts = Vec::new();
    let mut signatures = HashMap::new();
    for decl in top_level_declarations(&reparsed.program) {
        let text = decl.stmt.span().source_text(&code).trim();
        let first_line = text.lines().next().unwrap_or(text).trim();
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
    use anyhow::bail;

    use super::*;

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
        let mut workspaces: HashMap<String, PathBuf> = HashMap::new();
        for f in files {
            if f.path.ends_with("package.json")
                && let Ok(pkg) = serde_json::from_str::<nodejs_package_json::PackageJson>(f.text)
                && let Some(name) = pkg.name
                && let Some(pkg_dir) = root.join(f.path).parent()
            {
                workspaces.insert(name, pkg_dir.to_path_buf());
            }
        }
        extract(&abs, &root, &src, &resolver(), &workspaces)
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
