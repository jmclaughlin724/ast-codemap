mod aliases;
mod commonjs;
mod const_eval;
mod jest_matcher;
mod jsx_composition;
mod overlay_fs;
mod skeleton;

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
};

use anyhow::{Result, anyhow};
use oxc::{
    allocator::Allocator,
    ast::{
        AstKind,
        ast::{Expression, Program},
    },
    parser::Parser,
    semantic::{Semantic, SemanticBuilder},
    span::{GetSpan, SourceType},
    syntax::{
        module_record::{
            ExportExportName, ExportImportName, ExportLocalName, ImportImportName, ModuleRecord,
        },
        symbol::{SymbolFlags, SymbolId},
    },
};
use oxc_resolver::{
    FileSystem, FileSystemOs, ResolveError, ResolveOptions, ResolverGeneric, ResolverImpl,
    TsconfigDiscovery,
};
use regex::Regex;
use serde::{Deserialize, Serialize};

use self::{
    aliases::{
        Forwarded, ModuleAliases, expression_alias, forwarded_callee_of_declaration, indirections,
    },
    commonjs::{collect_commonjs_exports, collect_require_bindings, has_create_require_binding},
    jest_matcher::{JestSelector, parse_jest_config_raw, parse_package_json_jest_raw},
    jsx_composition::is_test_call,
    skeleton::{
        Declarations, MAX_SYMBOL_SIGNATURE_CHARS, collect_class_members, declaration_components,
        is_trivial_ts_type_decl, js_declarations, truncate_signature, ts_declarations,
    },
};
use crate::{
    facts::{
        BodySyntax, Extracted, Forwarder, Import, ImportKind, Indirection, IndirectionKind, Lines,
        ParseError, Symbol, SymbolKind,
    },
    repo::{fs_identity::FsCapabilities, rel_string},
};

pub struct Resolvers<Fs = FileSystemOs> {
    import: ResolverGeneric<Fs>,
    require: ResolverGeneric<Fs>,
}

impl Default for Resolvers {
    fn default() -> Self {
        Self::new(FileSystemOs)
    }
}

impl<Fs: FileSystem + 'static> Resolvers<Fs> {
    pub fn new(file_system: Fs) -> Self {
        let import = ResolverGeneric::new_with_file_system(file_system, resolve_options("import"));
        let require = import.clone_with_options(resolve_options("require"));
        Self { import, require }
    }

    pub fn of(&self, kind: ImportKind) -> &ResolverGeneric<Fs> {
        if kind == ImportKind::Require {
            &self.require
        } else {
            &self.import
        }
    }

    pub fn clear_cache(&self) {
        self.import.clear_cache();
        self.require.clear_cache();
    }
}

#[derive(Default)]
pub struct OverlayFs {
    pub(super) root_key: PathBuf,
    pub(super) caps: FsCapabilities,
    pub(super) files: HashMap<PathBuf, (PathBuf, Vec<u8>)>,
    pub(super) directories: HashMap<PathBuf, PathBuf>,
    pub(super) removed: HashSet<PathBuf>,
}

fn resolve_options(condition: &str) -> ResolveOptions {
    ResolveOptions {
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
        condition_names: ["types", condition, "node"].map(String::from).to_vec(),
        ..ResolveOptions::default()
    }
}

#[derive(Clone, Debug)]
pub struct WorkspacePkg {
    pub dir: PathBuf,
    pub has_exports: bool,
}

pub const JEST_DEFAULT_TEST_MATCH: [&str; 2] = [
    "**/__tests__/**/*.?([mc])[jt]s?(x)",
    "**/?(*.)+(spec|test).?([mc])[jt]s?(x)",
];

pub const JEST_DEFAULT_TEST_PATH_IGNORE: &str = "/node_modules/";

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct JestRootConfig {
    pub root: String,
    #[serde(default)]
    pub test_match: Option<Vec<String>>,
    #[serde(default)]
    pub test_regex: Vec<String>,
    #[serde(default)]
    pub roots: Vec<String>,
    #[serde(default)]
    pub test_path_ignore_patterns: Option<Vec<String>>,
}

pub enum PackageJest {
    None,
    Config(JestRootConfig),
    ConfigPath(String),
}

pub fn parse_jest_config_json(root: &str, raw: &str) -> Result<JestRootConfig> {
    parse_jest_config_raw(root, raw)
}

pub fn parse_package_json_jest(root: &str, raw: &str) -> Result<PackageJest> {
    parse_package_json_jest_raw(root, raw)
}

pub struct JestMatcher {
    root: String,
    roots: Vec<String>,
    selector: JestSelector,
    ignore: Vec<Regex>,
}

include!(concat!(env!("OUT_DIR"), "/oxc_jest_test_fns.rs"));

pub fn jest_test_fn_names() -> &'static [&'static str] {
    OXC_JEST_TEST_FNS
}

pub(super) struct JsModuleView<'a> {
    pub(super) program: &'a Program<'a>,
    pub(super) module: &'a ModuleRecord<'a>,
    pub(super) semantic: &'a Semantic<'a>,
    pub(super) src: &'a str,
    pub(super) lines: &'a Lines,
    pub(super) body_syntax: &'a BodySyntax,
    pub(super) root_require_allowed: bool,
}

pub fn extract<Fs: FileSystem + 'static>(
    abs: &Path,
    root: &Path,
    src: &str,
    resolvers: &Resolvers<Fs>,
    workspaces: &HashMap<String, WorkspacePkg>,
) -> Result<Extracted> {
    let mut source_type = match SourceType::from_path(abs) {
        Ok(source_type) => source_type,
        Err(e) => return Ok(Extracted::unparsed(&e.to_string())),
    };
    if source_type.is_javascript() {
        source_type = source_type.with_jsx(true);
    }
    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, source_type)
        .with_options(oxc::parser::ParseOptions {
            build_module_record: true,
            ..Default::default()
        })
        .parse();
    if ret.is_flow_language {
        return Ok(Extracted::unparsed("flow"));
    }
    if ret.fatal_error {
        return Ok(Extracted::unparsed("syntax error"));
    }
    let is_typescript = source_type.is_typescript();
    let lines = Lines::new(src);
    let parse_errors: Vec<ParseError> = ret
        .diagnostics
        .errors()
        .map(|d| ParseError {
            line: d.labels.first().map_or(1, |label| {
                lines.line_of(usize::try_from(label.offset()).unwrap_or(usize::MAX))
            }),
            reason: d.message.to_string(),
        })
        .collect();
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&ret.program)
        .semantic;
    let scoping = semantic.scoping();
    let body_syntax = BodySyntax::new(
        semantic
            .comments()
            .iter()
            .map(|comment| {
                Ok(usize::try_from(comment.span.start)?..usize::try_from(comment.span.end)?)
            })
            .collect::<Result<Vec<_>>>()?,
        semantic
            .nodes()
            .iter()
            .filter(|node| {
                matches!(
                    node.kind(),
                    AstKind::StringLiteral(_)
                        | AstKind::RegExpLiteral(_)
                        | AstKind::TemplateLiteral(_)
                        | AstKind::JSXText(_)
                )
            })
            .map(|node| {
                let span = node.kind().span();
                Ok(usize::try_from(span.start)?..usize::try_from(span.end)?)
            })
            .collect::<Result<Vec<_>>>()?,
    );
    let module = ret.module_record.as_ref().ok_or_else(|| {
        anyhow!(
            "oxc omitted the requested module record for {}",
            abs.display()
        )
    })?;

    let mut imports = collect_static_imports(module, abs, root, resolvers, workspaces, &lines)?;

    let create_require_sym: Option<SymbolId> = if has_create_require_binding(&ret.program) {
        scoping.get_root_binding("require".into())
    } else {
        None
    };
    let root_require_allowed =
        scoping.get_root_binding("require".into()).is_none() || create_require_sym.is_some();

    let view = JsModuleView {
        program: &ret.program,
        module,
        semantic: &semantic,
        src,
        lines: &lines,
        body_syntax: &body_syntax,
        root_require_allowed,
    };

    let aliases = ModuleAliases::new(view.module, view.program);
    let mut indirections = indirections(&view, &aliases, &imports)?;
    let mut has_tests = false;
    for node in semantic.nodes().iter() {
        match node.kind() {
            AstKind::TSAsExpression(a) if a.type_annotation.is_const_type_reference() => {}
            AstKind::TSAsExpression(_)
            | AstKind::TSTypeAssertion(_)
            | AstKind::TSNonNullExpression(_) => {
                indirections.push(Indirection {
                    kind: IndirectionKind::TypeAssertion,
                    name: match node.kind() {
                        AstKind::TSNonNullExpression(_) => "non-null assertion",
                        _ => "type assertion",
                    }
                    .into(),
                    specifier: String::new(),
                    line: lines.line_of(usize::try_from(node.kind().span().start)?),
                });
            }
            AstKind::ImportExpression(e) => {
                if let Some(spec) = literal(&e.source) {
                    let (target, external) = resolve_specifier(
                        &spec,
                        abs,
                        root,
                        resolvers.of(ImportKind::Dynamic),
                        workspaces,
                    )?;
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
                    && (semantic.is_reference_to_global_variable(id)
                        || create_require_sym.is_some_and(|sym| {
                            id.reference_id
                                .get()
                                .and_then(|rid| scoping.get_reference(rid).symbol_id())
                                == Some(sym)
                        }))
                    && let Some(spec) = e
                        .arguments
                        .first()
                        .and_then(|a| a.as_expression())
                        .and_then(literal)
                {
                    let (target, external) = resolve_specifier(
                        &spec,
                        abs,
                        root,
                        resolvers.of(ImportKind::Require),
                        workspaces,
                    )?;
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
    let mut symbols = Vec::new();
    let mut callable_variables = BTreeSet::new();
    let mut forwarders = Vec::new();
    for (name, &symbol) in scoping.get_bindings(scoping.root_scope_id()) {
        let Some(kind) = kind_of(scoping.symbol_flags(symbol)) else {
            continue;
        };
        let name = name.as_str();
        if require_bindings.contains(name) && !exported.contains(name) {
            continue;
        }
        let sym_span = scoping.symbol_span(symbol);
        let name_start = usize::try_from(sym_span.start)?;
        let name_end = usize::try_from(sym_span.end)?;
        let decl_kind = semantic.symbol_declaration(symbol).kind();
        if let AstKind::VariableDeclarator(decl) = decl_kind
            && let Some(init) = &decl.init
            && matches!(
                init.get_inner_expression(),
                Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)
            )
        {
            callable_variables.insert(name.to_owned());
        }
        let decl_span = decl_kind.span();
        let decl_start = usize::try_from(decl_span.start)?;
        let decl_end = usize::try_from(decl_span.end)?;
        let signature = signatures
            .get(name)
            .cloned()
            .unwrap_or_else(|| lines.text(src, name_start).trim().to_string());
        let is_exported = exported.contains(name);
        if is_exported
            && let AstKind::Class(class) = decl_kind
            && class.body.body.is_empty()
            && class.decorators.is_empty()
            && class.implements.is_empty()
            && let Some(heritage) = &class.heritage
            && let Some(alias) = expression_alias(&heritage.expression)
            && let Some((specifier, original)) = aliases.resolve(&alias)
        {
            indirections.push(Indirection {
                kind: IndirectionKind::Alias,
                name: original,
                specifier,
                line: lines.line_of(name_start),
            });
        }
        if is_exported
            && let Some(callee) = match forwarded_callee_of_declaration(decl_kind) {
                Some(Forwarded::Call(callee)) => Some(callee),
                Some(Forwarded::Alias(callee)) => {
                    aliases.imported(&callee).is_none().then_some(callee)
                }
                None => None,
            }
            && callee != name
            && scoping.get_root_binding(callee.as_str().into()).is_some()
        {
            forwarders.push(Forwarder {
                name: name.to_string(),
                line: lines.line_of(name_start),
                specifier: module
                    .import_entries
                    .iter()
                    .find(|entry| entry.local_name.name.as_str() == callee)
                    .map(|entry| entry.module_request.name.to_string()),
                callee,
            });
        }
        let body_hash = if is_trivial_ts_type_decl(decl_kind, is_exported) {
            String::new()
        } else {
            body_syntax.normalized_body_hash(src, decl_start..decl_end, name_start..name_end, kind)
        };
        symbols.push(Symbol {
            name: name.to_string(),
            kind,
            line: lines.line_of(name_start),
            end_line: lines.line_of(decl_end.saturating_sub(1).max(name_start)),
            exported: is_exported,
            test_only: false,
            signature: truncate_signature(&signature, MAX_SYMBOL_SIGNATURE_CHARS),
            body_hash,
        });
    }
    collect_class_members(&view, &exported, &mut symbols)?;
    symbols.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.name.cmp(&b.name)));
    indirections.sort();
    indirections.dedup();

    Ok(Extracted {
        bindings: declaration_components(&semantic, &exported),
        callable_variables,
        parsed: true,
        unparsed_reason: None,
        parse_errors,
        has_tests,
        go_is_main: false,
        symbols,
        imports,
        forwarders,
        indirections,
        import_bindings: Vec::new(),
        skeleton,
        rust_items: Vec::new(),
        python_items: Vec::new(),
        go_items: Vec::new(),
    })
}

fn collect_static_imports<Fs: FileSystem + 'static>(
    module: &ModuleRecord<'_>,
    abs: &Path,
    root: &Path,
    resolvers: &Resolvers<Fs>,
    workspaces: &HashMap<String, WorkspacePkg>,
    lines: &Lines,
) -> Result<Vec<Import>> {
    let mut symbols_by_spec: HashMap<&str, BTreeSet<String>> = HashMap::new();
    for entry in &module.import_entries {
        let set = symbols_by_spec
            .entry(entry.module_request.name.as_str())
            .or_default();
        match &entry.import_name {
            ImportImportName::Name(n) => {
                set.insert(n.name.to_string());
            }
            ImportImportName::NamespaceObject | ImportImportName::Source(_) => {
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
                ExportImportName::All
                | ExportImportName::AllButDefault
                | ExportImportName::Source(_) => {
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
        let (target, external) =
            resolve_specifier(spec.as_str(), abs, root, resolvers.of(kind), workspaces)?;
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
    Ok(imports)
}

fn kind_of(flags: SymbolFlags) -> Option<SymbolKind> {
    if flags.is_import() {
        return None;
    }
    Some(if flags.is_class() {
        SymbolKind::Class
    } else if flags.is_function() {
        SymbolKind::Function
    } else if flags.is_interface() {
        SymbolKind::Interface
    } else if flags.is_type_alias() {
        SymbolKind::Type
    } else if flags.is_enum() {
        SymbolKind::Enum
    } else if flags.is_namespace_module() || flags.is_value_module() {
        SymbolKind::Namespace
    } else if flags.is_variable() {
        SymbolKind::Variable
    } else {
        return None;
    })
}

pub fn resolve_specifier(
    spec: &str,
    abs: &Path,
    root: &Path,
    resolver: &ResolverImpl,
    workspaces: &HashMap<String, WorkspacePkg>,
) -> Result<(Option<String>, bool)> {
    let internal_syntax = spec.starts_with('.')
        || spec.starts_with('/')
        || spec.starts_with('#')
        || resolver.find_tsconfig(abs)?.is_some_and(|config| {
            config.compiler_options.paths.as_ref().is_some_and(|paths| {
                paths.keys().any(|pattern| {
                    if let Some((prefix, suffix)) = pattern.split_once('*') {
                        spec.starts_with(prefix)
                            && spec.ends_with(suffix)
                            && spec.len() >= prefix.len() + suffix.len()
                    } else {
                        spec == pattern
                    }
                })
            })
        });
    let mut resolution = resolver.resolve_file(abs, spec);
    if matches!(resolution, Err(ResolveError::NotFound(_))) && !internal_syntax {
        let boundary = if spec.starts_with('@') {
            spec.split_once('/')
                .and_then(|(scope, tail)| tail.find('/').map(|n| n + scope.len() + 1))
        } else {
            spec.find('/')
        };
        let (name, subpath) = spec.split_at(boundary.unwrap_or(spec.len()));
        if let Some(pkg) = workspaces.get(name) {
            resolution = resolver.resolve(&pkg.dir, spec);
            if !pkg.has_exports && matches!(resolution, Err(ResolveError::NotFound(_))) {
                resolution = resolver.resolve(&pkg.dir, &format!(".{subpath}"));
            }
        }
    }
    let target = match resolution {
        Ok(resolved) => resolved.path().to_path_buf(),
        Err(ResolveError::Builtin { .. } | ResolveError::Ignored(_)) => return Ok((None, true)),
        Err(
            ResolveError::NotFound(_)
            | ResolveError::ExtensionAlias(..)
            | ResolveError::PackageImportNotDefined(..)
            | ResolveError::MatchedAliasNotFound(..)
            | ResolveError::PackagePathNotExported { .. },
        ) => return Ok((None, !internal_syntax)),
        Err(error) => return Err(error.into()),
    };
    let in_tree = target
        .strip_prefix(root)
        .ok()
        .filter(|r| !r.components().any(|c| c.as_os_str() == "node_modules"))
        .and_then(rel_string);
    let external = in_tree.is_none();
    Ok((in_tree, external))
}

pub(super) fn literal(e: &Expression<'_>) -> Option<String> {
    match e {
        Expression::StringLiteral(s) => s.value.as_str().map(str::to_string),
        Expression::TemplateLiteral(t) => t
            .single_quasi()
            .and_then(|c| c.as_str())
            .map(str::to_string),
        _ => None,
    }
}
