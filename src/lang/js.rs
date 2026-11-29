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

use anyhow::Result;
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
        condition_names: ["types", "import", "require", "node", "default"]
            .map(String::from)
            .to_vec(),
        ..ResolveOptions::default()
    })
}

pub fn extract(abs: &Path, root: &Path, src: &str, resolver: &Resolver) -> Result<Extracted> {
    let alloc = Allocator::default();
    let source_type = SourceType::from_path(abs).unwrap_or_default();
    let ret = Parser::new(&alloc, src, source_type).parse();
    if ret.fatal_error {
        return Ok(Extracted::unparsed());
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
        let start = requests.first().map_or(0, |r| r.span.start);
        imports.push(resolve(
            spec.as_str(),
            kind,
            lines.line_of(usize::try_from(start)?),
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
    for call in calls.found {
        imports.push(resolve(
            &call.specifier,
            call.kind,
            lines.line_of(usize::try_from(call.start)?),
            dir,
            root,
            resolver,
        ));
    }
    imports.sort_by(|a, b| {
        a.line
            .cmp(&b.line)
            .then_with(|| a.specifier.cmp(&b.specifier))
    });

    let exported: HashSet<&str> = module
        .local_export_entries
        .iter()
        .filter_map(|e| match &e.local_name {
            ExportLocalName::Name(n) | ExportLocalName::Default(n) => Some(n.name.as_str()),
            ExportLocalName::Null => None,
        })
        .collect();

    let Declarations {
        skeleton,
        signatures,
    } = if source_type.is_typescript() {
        declarations(&alloc, &ret.program)
    } else {
        Declarations::default()
    };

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
            signature,
        });
    }
    symbols.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.name.cmp(&b.name)));

    Ok(Extracted {
        parsed: true,
        symbols,
        imports,
        skeleton,
        rust_items: Vec::new(),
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
    let in_tree = inside.and_then(rel_string);
    // Resolved outside the tree: external. Unresolved: a relative specifier is a broken import;
    // a bare one is an absent package or builtin.
    let external = in_tree.is_none() && (target.is_some() || !relative);
    Import {
        specifier: spec.to_string(),
        target: in_tree,
        kind,
        line,
        external,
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
            self.found.push(CallImport {
                specifier: spec,
                kind: ImportKind::Dynamic,
                start: e.span.start,
            });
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
            self.found.push(CallImport {
                specifier: spec,
                kind: ImportKind::Require,
                start: e.span.start,
            });
        }
        walk::walk_call_expression(self, e);
    }
}

/// The `.d.ts` text for a file and, per declared name, its declaration statements in that text.
#[derive(Default)]
struct Declarations {
    skeleton: Option<String>,
    signatures: HashMap<String, String>,
}

fn declarations<'a>(alloc: &'a Allocator, program: &Program<'a>) -> Declarations {
    let dts =
        IsolatedDeclarations::new(alloc, IsolatedDeclarationsOptions::default()).build(program);
    let code = Codegen::new().build(&dts.program).code;
    let reparse_alloc = Allocator::default();
    let reparsed = Parser::new(&reparse_alloc, &code, SourceType::d_ts()).parse();
    let mut signatures: HashMap<String, String> = HashMap::new();
    for decl in top_level_declarations(&reparsed.program) {
        let text = decl.span.source_text(&code);
        for name in decl.names {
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
    Declarations {
        skeleton,
        signatures,
    }
}

/// A top-level declaration statement (exported or not) and the names it declares.
struct TopLevel {
    span: Span,
    names: Vec<String>,
}

fn top_level_declarations(program: &Program<'_>) -> Vec<TopLevel> {
    let mut out = Vec::new();
    for stmt in &program.body {
        match stmt {
            Statement::ExportDeclaration(e) => out.push(TopLevel {
                span: e.span,
                names: declared_names(&e.declaration),
            }),
            Statement::ExportDefaultDeclaration(e) => match &e.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => out.push(TopLevel {
                    span: e.span,
                    names: f.id.iter().map(|i| i.name.to_string()).collect(),
                }),
                ExportDefaultDeclarationKind::ClassDeclaration(c) => out.push(TopLevel {
                    span: e.span,
                    names: c.id.iter().map(|i| i.name.to_string()).collect(),
                }),
                _ => {}
            },
            other => {
                if let Some(d) = other.as_declaration() {
                    out.push(TopLevel {
                        span: other.span(),
                        names: declared_names(d),
                    });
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

    /// A fixture file: work-tree relative path and contents.
    struct File {
        path: &'static str,
        text: &'static str,
    }

    fn file(path: &'static str, text: &'static str) -> File {
        File { path, text }
    }

    fn run(files: &[File], target: &str) -> Extracted {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        for f in files {
            let abs = root.join(f.path);
            std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
            std::fs::write(abs, f.text).unwrap();
        }
        let abs = root.join(target);
        let src = std::fs::read_to_string(&abs).unwrap();
        extract(&abs, &root, &src, &resolver()).unwrap()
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
                "/** Doc */\nexport function card({ title }: { title: string }): string {\n  const local = title;\n  return local;\n}\ninterface Props { a: number }\nexport const make = (p: Props): number => p.a;\nexport default class Widget {}\n",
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
                "Props interface false",
                "make variable true",
                "Widget class true"
            ]
        );
        let card = &x.symbols[0];
        assert_eq!(card.line, 2);
        assert_eq!(card.end_line, 5);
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
        let x = run(&[file("a.ts", "export function (((")], "a.ts");
        assert!(!x.parsed);
    }
}
