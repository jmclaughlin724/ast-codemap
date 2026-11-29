//! JavaScript and TypeScript extraction with oxc.
//!
//! * imports: `ParserReturn::module_record` (ES module records) plus a visitor for `import()`
//!   and CommonJS `require()`, which module records do not cover;
//! * resolution: one shared `oxc_resolver::Resolver` (tsconfig discovery, package exports);
//! * symbols: root-scope bindings from `oxc_semantic`;
//! * TypeScript skeletons and signatures: `oxc_isolated_declarations` printed by `oxc_codegen`.

use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use oxc::{
    allocator::Allocator,
    ast::ast::{
        CallExpression, Declaration, ExportDefaultDeclarationKind, Expression, ImportExpression,
        Program, Statement,
    },
    ast_visit::{Visit, walk},
    codegen::Codegen,
    isolated_declarations::{IsolatedDeclarations, IsolatedDeclarationsOptions},
    parser::Parser,
    semantic::SemanticBuilder,
    span::{GetSpan, SourceType, Span},
    syntax::{module_record::ExportLocalName, symbol::SymbolFlags},
};
use oxc_resolver::{ResolveOptions, Resolver, TsconfigDiscovery};

use crate::{
    inventory::{Extracted, Import, Lines, Symbol, to_usize},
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
        condition_names: ["types", "import", "require", "node", "default"]
            .map(String::from)
            .to_vec(),
        ..ResolveOptions::default()
    })
}

pub fn extract(abs: &Path, root: &Path, src: &str, resolver: &Resolver) -> Extracted {
    let alloc = Allocator::default();
    let source_type = SourceType::from_path(abs).unwrap_or_default();
    let ret = Parser::new(&alloc, src, source_type).parse();
    if ret.fatal_error {
        return Extracted::unparsed();
    }
    let lines = Lines::new(src);
    let semantic = SemanticBuilder::new().build(&ret.program).semantic;
    let scoping = semantic.scoping();
    let dir = abs.parent().unwrap_or(root);
    let module = &ret.module_record;

    let mut imports = Vec::new();
    for (spec, requests) in &module.requested_modules {
        let kind = if requests.iter().all(|r| r.is_type) {
            ImportKind::Type
        } else if requests.iter().all(|r| !r.is_import) {
            ImportKind::ReExport
        } else {
            ImportKind::Static
        };
        let start = requests.first().map_or(0, |r| to_usize(r.span.start));
        imports.push(resolve(
            spec.as_str(),
            kind,
            lines.line_of(start),
            dir,
            root,
            resolver,
        ));
    }
    let mut calls = Calls {
        found: Vec::new(),
        require: scoping.get_root_binding("require".into()).is_none(),
    };
    calls.visit_program(&ret.program);
    for (spec, kind, start) in calls.found {
        imports.push(resolve(
            &spec,
            kind,
            lines.line_of(start),
            dir,
            root,
            resolver,
        ));
    }
    imports.sort_by(|a, b| (a.line, &a.specifier).cmp(&(b.line, &b.specifier)));

    let exported: HashSet<&str> = module
        .local_export_entries
        .iter()
        .filter_map(|e| match &e.local_name {
            ExportLocalName::Name(n) | ExportLocalName::Default(n) => Some(n.name.as_str()),
            ExportLocalName::Null => None,
        })
        .collect();

    let (skeleton, signatures) = if source_type.is_typescript() {
        declarations(&alloc, &ret.program)
    } else {
        (None, HashMap::new())
    };

    let statement_ends: HashMap<String, usize> = top_level_declarations(&ret.program)
        .into_iter()
        .flat_map(|(span, names)| names.into_iter().map(move |n| (n, to_usize(span.end))))
        .collect();
    let mut symbols = Vec::new();
    for (name, &symbol) in scoping.get_bindings(scoping.root_scope_id()) {
        let Some(kind) = kind_of(scoping.symbol_flags(symbol)) else {
            continue;
        };
        let name = name.as_str();
        let name_start = to_usize(scoping.symbol_span(symbol).start);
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
            signature,
        });
    }
    symbols.sort_by(|a, b| (a.line, &a.name).cmp(&(b.line, &b.name)));

    Extracted {
        parsed: true,
        symbols,
        imports,
        skeleton,
        rust_items: Vec::new(),
    }
}

fn kind_of(flags: SymbolFlags) -> Option<&'static str> {
    if flags.intersects(SymbolFlags::Import | SymbolFlags::TypeImport) {
        return None;
    }
    let kinds = [
        (SymbolFlags::Class, "class"),
        (SymbolFlags::Function, "function"),
        (SymbolFlags::Interface, "interface"),
        (SymbolFlags::TypeAlias, "type"),
        (SymbolFlags::Enum, "enum"),
        (SymbolFlags::Namespace, "namespace"),
        (SymbolFlags::Variable, "variable"),
    ];
    kinds
        .into_iter()
        .find(|(f, _)| flags.intersects(*f))
        .map(|(_, k)| k)
}

fn resolve(
    spec: &str,
    kind: ImportKind,
    line: u32,
    dir: &Path,
    root: &Path,
    resolver: &Resolver,
) -> Import {
    let relative = spec.starts_with('.') || spec.starts_with('/');
    let target = resolver
        .resolve(dir, spec)
        .ok()
        .map(|r| r.path().to_path_buf());
    let inside = target
        .as_deref()
        .and_then(|p| p.strip_prefix(root).ok())
        .filter(|r| !r.components().any(|c| c.as_os_str() == "node_modules"));
    match (target.is_some(), inside.and_then(rel_string)) {
        (_, Some(rel)) => Import {
            specifier: spec.to_string(),
            target: Some(rel),
            kind,
            line,
            external: false,
        },
        (true, None) => Import {
            specifier: spec.to_string(),
            target: None,
            kind,
            line,
            external: true,
        },
        // Unresolved: a relative specifier is a broken import; a bare one is an absent package or builtin.
        (false, None) => Import {
            specifier: spec.to_string(),
            target: None,
            kind,
            line,
            external: !relative,
        },
    }
}

/// Literal specifiers passed to `import()` and an unshadowed `require()`.
struct Calls {
    found: Vec<(String, ImportKind, usize)>,
    require: bool,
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

impl<'a> Visit<'a> for Calls {
    fn visit_import_expression(&mut self, e: &ImportExpression<'a>) {
        if let Some(spec) = literal(&e.source) {
            self.found
                .push((spec, ImportKind::Dynamic, to_usize(e.span.start)));
        }
        walk::walk_import_expression(self, e);
    }

    fn visit_call_expression(&mut self, e: &CallExpression<'a>) {
        if self.require
            && e.arguments.len() == 1
            && matches!(&e.callee, Expression::Identifier(id) if id.name == "require")
            && let Some(spec) = e
                .arguments
                .first()
                .and_then(|a| a.as_expression())
                .and_then(literal)
        {
            self.found
                .push((spec, ImportKind::Require, to_usize(e.span.start)));
        }
        walk::walk_call_expression(self, e);
    }
}

/// The `.d.ts` text for the file and, per declared name, the declaration statement text.
fn declarations<'a>(
    alloc: &'a Allocator,
    program: &Program<'a>,
) -> (Option<String>, HashMap<String, String>) {
    let dts =
        IsolatedDeclarations::new(alloc, IsolatedDeclarationsOptions::default()).build(program);
    let code = Codegen::new().build(&dts.program).code;
    let reparse_alloc = Allocator::default();
    let reparsed = Parser::new(&reparse_alloc, &code, SourceType::d_ts()).parse();
    let mut signatures: HashMap<String, String> = HashMap::new();
    for (span, names) in top_level_declarations(&reparsed.program) {
        let Some(text) = code.get(to_usize(span.start)..to_usize(span.end)) else {
            continue;
        };
        for name in names {
            signatures
                .entry(name)
                .and_modify(|s| {
                    s.push('\n');
                    s.push_str(text);
                })
                .or_insert_with(|| text.to_string());
        }
    }
    let skeleton = (!code.trim().is_empty()).then_some(code);
    (skeleton, signatures)
}

/// Top-level declaration statements (exported or not) with the names each declares.
fn top_level_declarations(program: &Program<'_>) -> Vec<(Span, Vec<String>)> {
    let mut out = Vec::new();
    for stmt in &program.body {
        match stmt {
            Statement::ExportDeclaration(e) => out.push((e.span, declared_names(&e.declaration))),
            Statement::ExportDefaultDeclaration(e) => match &e.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                    out.push((e.span, f.id.iter().map(|i| i.name.to_string()).collect()))
                }
                ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                    out.push((e.span, c.id.iter().map(|i| i.name.to_string()).collect()))
                }
                _ => {}
            },
            other => {
                if let Some(d) = other.as_declaration() {
                    out.push((other.span(), declared_names(d)));
                }
            }
        }
    }
    out
}

fn declared_names(d: &Declaration<'_>) -> Vec<String> {
    match d {
        Declaration::VariableDeclaration(v) => v
            .declarations
            .iter()
            .filter_map(|d| d.id.get_identifier_name())
            .map(|n| n.to_string())
            .collect(),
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

    fn run(files: &[(&str, &str)], target: &str) -> Extracted {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        for (p, s) in files {
            let abs = root.join(p);
            std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
            std::fs::write(abs, s).unwrap();
        }
        let abs = root.join(target);
        let src = std::fs::read_to_string(&abs).unwrap();
        extract(&abs, &root, &src, &resolver())
    }

    #[test]
    fn imports_are_classified_and_resolved() {
        let x = run(
            &[
                (
                    "src/a.ts",
                    "import { b } from './b';\nimport type { T } from './t';\nexport * from './c';\nconst m = await import('./d');\nconst r = require(`./e`);\nimport z from 'zod';\nimport q from './missing';\n",
                ),
                ("src/b.ts", "export const b = 1;\n"),
                ("src/t.ts", "export type T = string;\n"),
                ("src/c.ts", "export const c = 1;\n"),
                ("src/d.ts", "export {};\n"),
                ("src/e.js", "module.exports = 1;\n"),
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
    fn shadowed_require_is_not_an_import() {
        let x = run(
            &[(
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
            &[(
                "a.ts",
                "/** Doc */\nexport function card({ title }: { title: string }): string {\n  const local = title;\n  return local;\n}\ninterface Props { a: number }\nexport const make = (p: Props): number => p.a;\nexport default class Widget {}\n",
            )],
            "a.ts",
        );
        let names: Vec<(&str, &str, bool)> = x
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str(), s.exported))
            .collect();
        assert_eq!(
            names,
            vec![
                ("card", "function", true),
                ("Props", "interface", false),
                ("make", "variable", true),
                ("Widget", "class", true)
            ]
        );
        let card = &x.symbols[0];
        assert_eq!((card.line, card.end_line), (2, 5));
        assert!(
            card.signature.contains("card({ title }: {"),
            "{}",
            card.signature
        );
        assert!(card.signature.contains("): string"), "{}", card.signature);
        assert!(!card.signature.contains("local"), "{}", card.signature);
        assert!(
            x.skeleton
                .as_deref()
                .unwrap()
                .contains("export declare const make: (p: Props) => number;"),
            "{:?}",
            x.skeleton
        );
    }

    #[test]
    fn fatal_parse_errors_mark_the_file_unparsed() {
        let x = run(&[("a.ts", "export function (((")], "a.ts");
        assert!(!x.parsed);
    }
}
