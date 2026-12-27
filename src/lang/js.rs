use std::{
    collections::{BTreeSet, HashMap, HashSet},
    io,
    path::{Path, PathBuf},
};

use anyhow::{Result, anyhow, bail};
use ferralk_glob::{Pattern, PatternOptions};
use oxc::{
    allocator::Allocator,
    ast::{
        AstKind,
        ast::{
            Argument, ArrowFunctionBody, AssignmentTarget, BindingPattern, CallExpression,
            ChainElement, Declaration, ExportDefaultDeclarationKind, Expression, FormalParameters,
            FunctionBody, JSXAttributeItem, JSXAttributeValue, JSXChild, JSXElement,
            JSXElementName, MethodDefinitionKind, ObjectPropertyKind, Program, PropertyKey,
            Statement, TSAccessibility, TSImportTypeQualifier, TSInterfaceDeclaration,
            TSModuleReference, TSSignature, TSType, TSTypeAliasDeclaration, TSTypeName,
            TSTypeQueryExprName, VariableDeclaration, VariableDeclarator,
        },
    },
    codegen::{Codegen, CodegenOptions, CommentOptions, Context, Gen},
    isolated_declarations::{IsolatedDeclarations, IsolatedDeclarationsOptions},
    parser::Parser,
    semantic::{Semantic, SemanticBuilder},
    span::{GetSpan, SourceType, Span},
    syntax::{
        module_record::{
            ExportExportName, ExportImportName, ExportLocalName, ImportEntry, ImportImportName,
            ModuleRecord,
        },
        operator::{LogicalOperator, UnaryOperator},
        symbol::{SymbolFlags, SymbolId},
    },
};
use oxc_resolver::{
    FileMetadata, FileSystem, FileSystemOs, ResolveError, ResolveOptions, ResolverGeneric,
    ResolverImpl, TsconfigDiscovery,
};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::{
    facts::ImportKind,
    facts::{
        BodySyntax, Extracted, Forwarder, Import, Indirection, IndirectionKind, Lines, ParseError,
        Symbol, SymbolKind,
    },
    repo::{FsCapabilities, fs_capabilities, fs_key_path, join_rel, rel_string},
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
    root_key: PathBuf,
    caps: FsCapabilities,
    files: HashMap<PathBuf, (PathBuf, Vec<u8>)>,
    directories: HashMap<PathBuf, PathBuf>,
    removed: HashSet<PathBuf>,
}

impl OverlayFs {
    pub fn with_files(root: &Path, proposed: &[(PathBuf, Vec<u8>)], removed: &[PathBuf]) -> Self {
        let caps = fs_capabilities(root).unwrap_or_default();
        let root_key = fs_key_path(root, caps);
        let mut files: HashMap<PathBuf, (PathBuf, Vec<u8>)> =
            HashMap::with_capacity(proposed.len());
        for (path, bytes) in proposed {
            files.insert(fs_key_path(path, caps), (path.clone(), bytes.clone()));
        }
        let mut removed_keys: HashSet<PathBuf> =
            removed.iter().map(|path| fs_key_path(path, caps)).collect();
        for key in files.keys() {
            removed_keys.remove(key);
        }
        let mut directories = HashMap::new();
        for (path, _) in files.values() {
            for ancestor in path.ancestors().skip(1) {
                let anc_key = fs_key_path(ancestor, caps);
                if !anc_key.starts_with(&root_key) {
                    break;
                }
                directories.insert(anc_key, ancestor.to_path_buf());
            }
        }
        OverlayFs {
            root_key,
            caps,
            files,
            directories,
            removed: removed_keys,
        }
    }

    fn key(&self, path: &Path) -> PathBuf {
        fs_key_path(path, self.caps)
    }

    fn not_found(path: &Path) -> io::Error {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is removed from the proposed overlay", path.display()),
        )
    }

    fn overlay_metadata(&self, path: &Path) -> io::Result<Option<FileMetadata>> {
        let key = self.key(path);
        if self.removed.contains(&key) {
            return Err(Self::not_found(path));
        }
        if self.files.contains_key(&key) {
            return Ok(Some(FileMetadata::new(true, false, false)));
        }
        if self.directories.contains_key(&key) {
            return Ok(Some(FileMetadata::new(false, true, false)));
        }
        Ok(None)
    }
}

impl FileSystem for OverlayFs {
    fn new() -> Self {
        OverlayFs::default()
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        let key = self.key(path);
        if self.removed.contains(&key) {
            return Err(Self::not_found(path));
        }
        if let Some((_, bytes)) = self.files.get(&key) {
            return Ok(bytes.clone());
        }
        FileSystemOs.read(path)
    }

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        FileSystemOs::validate_string(self.read(path)?)
    }

    fn metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        match self.overlay_metadata(path)? {
            Some(metadata) => Ok(metadata),
            None => FileSystemOs::metadata(path),
        }
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        match self.overlay_metadata(path)? {
            Some(metadata) => Ok(metadata),
            None => FileSystemOs::symlink_metadata(path),
        }
    }

    fn read_link(&self, path: &Path) -> Result<PathBuf, ResolveError> {
        let key = self.key(path);
        if self.files.contains_key(&key) || self.removed.contains(&key) {
            return Err(ResolveError::PathNotSupported(path.to_path_buf()));
        }
        FileSystemOs.read_link(path)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        let key = self.key(path);
        if key.starts_with(&self.root_key) {
            if let Some((actual, _)) = self.files.get(&key) {
                return Ok(actual.clone());
            }
            if let Some(actual) = self.directories.get(&key) {
                return Ok(actual.clone());
            }
        }
        if self.removed.contains(&key) {
            return Err(Self::not_found(path));
        }
        FileSystemOs::canonicalize(path)
    }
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

    let create_require_sym: Option<SymbolId> = if has_create_require_binding(&ret.program) {
        scoping.get_root_binding("require".into())
    } else {
        None
    };
    let root_require_allowed =
        scoping.get_root_binding("require".into()).is_none() || create_require_sym.is_some();

    let aliases = ModuleAliases::new(module, &ret.program);
    let mut indirections = indirections(
        module,
        &ret.program,
        &aliases,
        &lines,
        root_require_allowed,
        &semantic,
        &imports,
    )?;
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
    collect_class_members(
        &semantic,
        &body_syntax,
        src,
        &lines,
        &exported,
        &mut symbols,
    )?;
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

fn declaration_components(
    semantic: &Semantic<'_>,
    exported: &HashSet<String>,
) -> crate::facts::Bindings {
    use crate::facts::{Bindings, Component};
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

fn single_returned_expression<'b, 'a>(body: &'b FunctionBody<'a>) -> Option<&'b Expression<'a>> {
    let [Statement::ReturnStatement(returned)] = body.statements.as_slice() else {
        return None;
    };
    returned.argument.as_ref()
}

enum Forwarded {
    Call(String),
    Alias(String),
}

#[derive(Clone)]
enum AliasOf<'s> {
    Local(&'s str),
    Member(&'s str, String),
}

impl<'s> AliasOf<'s> {
    fn member(self, name: &str) -> AliasOf<'s> {
        match self {
            AliasOf::Local(base) => AliasOf::Member(base, name.to_string()),
            AliasOf::Member(base, path) => AliasOf::Member(base, format!("{path}.{name}")),
        }
    }
}

fn expression_alias<'s>(expr: &'s Expression<'_>) -> Option<AliasOf<'s>> {
    match expr.get_inner_expression() {
        Expression::Identifier(target) => Some(AliasOf::Local(target.name.as_str())),
        Expression::StaticMemberExpression(member) => {
            member_alias(&member.object, member.property.name.as_str())
        }
        Expression::ComputedMemberExpression(member) => {
            member_alias(&member.object, &literal(&member.expression)?)
        }
        Expression::ChainExpression(chain) => match &chain.expression {
            ChainElement::StaticMemberExpression(member) => {
                member_alias(&member.object, member.property.name.as_str())
            }
            ChainElement::ComputedMemberExpression(member) => {
                member_alias(&member.object, &literal(&member.expression)?)
            }
            _ => None,
        },
        Expression::CallExpression(call) => bound_alias(call),
        _ => None,
    }
}

fn member_alias<'s>(object: &'s Expression<'_>, name: &str) -> Option<AliasOf<'s>> {
    if let Expression::ObjectExpression(literal_object) = object.get_inner_expression() {
        for property in literal_object.properties.iter().rev() {
            let ObjectPropertyKind::ObjectProperty(property) = property else {
                return None;
            };
            if property
                .key
                .static_name()
                .and_then(|key| key.into_cow_str())
                .is_some_and(|key| key == name)
            {
                return expression_alias(&property.value);
            }
        }
        return None;
    }
    Some(expression_alias(object)?.member(name))
}

fn bound_alias<'s>(call: &'s CallExpression<'_>) -> Option<AliasOf<'s>> {
    if call.arguments.len() > 1
        || call
            .arguments
            .iter()
            .any(|argument| matches!(argument, Argument::SpreadElement(_)))
    {
        return None;
    }
    let Expression::StaticMemberExpression(member) = call.callee.get_inner_expression() else {
        return None;
    };
    if member.property.name.as_str() != "bind" {
        return None;
    }
    expression_alias(&member.object)
}

fn type_name_alias<'s>(name: &'s TSTypeName<'_>) -> Option<AliasOf<'s>> {
    match name {
        TSTypeName::IdentifierReference(target) => Some(AliasOf::Local(target.name.as_str())),
        TSTypeName::QualifiedName(qualified) => {
            Some(type_name_alias(&qualified.left)?.member(qualified.right.name.as_str()))
        }
        TSTypeName::ThisExpression(_) => None,
    }
}

fn variable_alias_target<'s>(declarator: &'s VariableDeclarator<'_>) -> Option<&'s str> {
    let BindingPattern::BindingIdentifier(_) = &declarator.id else {
        return None;
    };
    match expression_alias(declarator.init.as_ref()?)? {
        AliasOf::Local(target) => Some(target),
        AliasOf::Member(..) => None,
    }
}

fn type_alias_target<'s>(alias: &'s TSTypeAliasDeclaration<'_>) -> Option<AliasOf<'s>> {
    if alias.type_parameters.is_some() {
        return None;
    }
    let TSType::TSTypeReference(reference) = &alias.type_annotation else {
        return None;
    };
    if reference.type_arguments.is_some() {
        return None;
    }
    type_name_alias(&reference.type_name)
}

fn interface_alias_target<'s>(interface: &'s TSInterfaceDeclaration<'_>) -> Option<AliasOf<'s>> {
    if interface.type_parameters.is_some() || !interface.body.body.is_empty() {
        return None;
    }
    let [heritage] = interface.extends.as_slice() else {
        return None;
    };
    if heritage.type_arguments.is_some() {
        return None;
    }
    type_name_alias(&heritage.type_name)
}

fn import_type_target(annotation: &TSType<'_>) -> Option<(String, String)> {
    let import = match annotation {
        TSType::TSImportType(import) => import,
        TSType::TSTypeQuery(query) if query.type_arguments.is_none() => match &query.expr_name {
            TSTypeQueryExprName::TSImportType(import) => import,
            _ => return None,
        },
        _ => return None,
    };
    if import.type_arguments.is_some() {
        return None;
    }
    let name = match &import.qualifier {
        None => "*".to_string(),
        Some(qualifier) => import_qualifier_path(qualifier),
    };
    Some((import.source.value.as_str()?.to_string(), name))
}

fn import_qualifier_path(qualifier: &TSImportTypeQualifier<'_>) -> String {
    match qualifier {
        TSImportTypeQualifier::Identifier(name) => name.name.to_string(),
        TSImportTypeQualifier::QualifiedName(qualified) => format!(
            "{}.{}",
            import_qualifier_path(&qualified.left),
            qualified.right.name
        ),
    }
}

fn record_pattern<'s>(
    pattern: &'s BindingPattern<'_>,
    alias: AliasOf<'s>,
    locals: &mut HashMap<&'s str, AliasOf<'s>>,
) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => {
            locals.insert(id.name.as_str(), alias);
        }
        BindingPattern::AssignmentPattern(assignment) => {
            record_pattern(&assignment.left, alias, locals);
        }
        BindingPattern::ObjectPattern(object) => {
            for property in &object.properties {
                if let Some(key) = property
                    .key
                    .static_name()
                    .and_then(|key| key.into_cow_str())
                {
                    record_pattern(&property.value, alias.clone().member(&key), locals);
                }
            }
        }
        BindingPattern::ArrayPattern(array) => {
            for (index, element) in array.elements.iter().enumerate() {
                if let Some(element) = element.as_binding_pattern() {
                    record_pattern(element, alias.clone().member(&index.to_string()), locals);
                }
            }
        }
    }
}

struct ModuleAliases<'s> {
    imports: HashMap<&'s str, (String, String)>,
    locals: HashMap<&'s str, AliasOf<'s>>,
}

impl<'s> ModuleAliases<'s> {
    fn new(module: &'s ModuleRecord<'_>, program: &'s Program<'_>) -> ModuleAliases<'s> {
        let mut imports: HashMap<&'s str, (String, String)> = module
            .import_entries
            .iter()
            .map(|entry| {
                (
                    entry.local_name.name.as_str(),
                    (
                        entry.module_request.name.to_string(),
                        import_entry_name(&entry.import_name),
                    ),
                )
            })
            .collect();
        let mut locals = HashMap::new();
        let mut record_variables = |declaration: &'s VariableDeclaration<'_>| {
            for declarator in &declaration.declarations {
                if let Some(init) = declarator.init.as_ref()
                    && let Some(alias) = expression_alias(init)
                {
                    record_pattern(&declarator.id, alias, &mut locals);
                }
            }
        };
        let mut type_aliases = Vec::new();
        let mut interfaces = Vec::new();
        for stmt in &program.body {
            match stmt {
                Statement::TSImportEqualsDeclaration(eq) => {
                    if let Some(target) = module_reference_target(&eq.module_reference) {
                        imports.insert(eq.id.name.as_str(), target);
                    }
                }
                Statement::VariableDeclaration(declaration) => record_variables(declaration),
                Statement::TSTypeAliasDeclaration(alias) => type_aliases.push(&**alias),
                Statement::TSInterfaceDeclaration(interface) => interfaces.push(&**interface),
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::VariableDeclaration(declaration) => record_variables(declaration),
                    Declaration::TSTypeAliasDeclaration(alias) => type_aliases.push(&**alias),
                    Declaration::TSInterfaceDeclaration(interface) => interfaces.push(&**interface),
                    _ => {}
                },
                _ => {}
            }
        }
        for alias in type_aliases {
            if alias.type_parameters.is_none()
                && let Some(target) = import_type_target(&alias.type_annotation)
            {
                imports.insert(alias.id.name.as_str(), target);
            } else if let Some(target) = type_alias_target(alias) {
                locals.insert(alias.id.name.as_str(), target);
            }
        }
        for interface in interfaces {
            if let Some(target) = interface_alias_target(interface) {
                locals.insert(interface.id.name.as_str(), target);
            }
        }
        ModuleAliases { imports, locals }
    }

    fn imported(&self, local: &str) -> Option<(String, String)> {
        self.resolve(&AliasOf::Local(local))
    }

    fn resolve(&self, alias: &AliasOf<'_>) -> Option<(String, String)> {
        let mut members = Vec::new();
        let mut name = match alias {
            AliasOf::Local(name) => *name,
            AliasOf::Member(base, path) => {
                members.push(path.clone());
                *base
            }
        };
        for _ in 0..=self.locals.len() {
            if let Some((specifier, imported)) = self.imports.get(name) {
                let path = members
                    .iter()
                    .rev()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(".");
                let name = match (imported.as_str(), path.is_empty()) {
                    (_, true) => imported.clone(),
                    ("*", false) => path,
                    (_, false) => format!("{imported}.{path}"),
                };
                return Some((specifier.clone(), name));
            }
            name = match self.locals.get(name)? {
                AliasOf::Local(target) => target,
                AliasOf::Member(target, member) => {
                    members.push(member.clone());
                    target
                }
            };
        }
        None
    }
}

fn forwarded_callee_of_declaration(decl: AstKind<'_>) -> Option<Forwarded> {
    match decl {
        AstKind::Function(function) => forwarded_callee(
            &function.params,
            single_returned_expression(function.body.as_ref()?)?,
        )
        .map(Forwarded::Call),
        AstKind::VariableDeclarator(declarator) => {
            match declarator.init.as_ref()?.get_inner_expression() {
                Expression::ArrowFunctionExpression(arrow) => {
                    let returned = match &arrow.body {
                        ArrowFunctionBody::FunctionBody(body) => single_returned_expression(body)?,
                        expression_body => expression_body.as_expression()?,
                    };
                    forwarded_callee(&arrow.params, returned).map(Forwarded::Call)
                }
                Expression::FunctionExpression(function) => forwarded_callee(
                    &function.params,
                    single_returned_expression(function.body.as_ref()?)?,
                )
                .map(Forwarded::Call),
                _ => variable_alias_target(declarator)
                    .map(|target| Forwarded::Alias(target.to_string())),
            }
        }
        AstKind::TSTypeAliasDeclaration(alias) => match type_alias_target(alias)? {
            AliasOf::Local(target) => Some(Forwarded::Alias(target.to_string())),
            AliasOf::Member(..) => None,
        },
        AstKind::TSInterfaceDeclaration(interface) => match interface_alias_target(interface)? {
            AliasOf::Local(target) => Some(Forwarded::Alias(target.to_string())),
            AliasOf::Member(..) => None,
        },
        _ => None,
    }
}

fn forwarded_callee(params: &FormalParameters<'_>, returned: &Expression<'_>) -> Option<String> {
    let mut expression = returned;
    loop {
        expression = match expression {
            Expression::AwaitExpression(awaited) => &awaited.argument,
            Expression::ParenthesizedExpression(inner) => &inner.expression,
            _ => break,
        };
    }
    let Expression::CallExpression(call) = expression else {
        return None;
    };
    let Expression::Identifier(callee) = &call.callee else {
        return None;
    };
    let mut names = Vec::with_capacity(params.items.len());
    for item in &params.items {
        let BindingPattern::BindingIdentifier(id) = &item.pattern else {
            return None;
        };
        if item.initializer.is_some() {
            return None;
        }
        names.push(id.name.as_str());
    }
    let rest = match &params.rest {
        None => None,
        Some(rest) => {
            let BindingPattern::BindingIdentifier(id) = &rest.rest.argument else {
                return None;
            };
            Some(id.name.as_str())
        }
    };
    if call.arguments.len() != names.len() + usize::from(rest.is_some()) {
        return None;
    }
    for (argument, name) in call.arguments.iter().zip(&names) {
        let Some(Expression::Identifier(id)) = argument.as_expression() else {
            return None;
        };
        if id.name.as_str() != *name {
            return None;
        }
    }
    if let Some(rest_name) = rest {
        let Some(Argument::SpreadElement(spread)) = call.arguments.last() else {
            return None;
        };
        let Expression::Identifier(id) = &spread.argument else {
            return None;
        };
        if id.name.as_str() != rest_name {
            return None;
        }
    }
    Some(callee.name.to_string())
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

impl JestRootConfig {
    pub fn defaults_for(root: String) -> JestRootConfig {
        JestRootConfig {
            root,
            ..JestRootConfig::default()
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StringOrVec {
    One(String),
    Many(Vec<String>),
}

impl StringOrVec {
    fn into_vec(self) -> Vec<String> {
        match self {
            StringOrVec::One(s) => vec![s],
            StringOrVec::Many(v) => v,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RawJestConfig {
    #[serde(default)]
    test_match: Option<Vec<String>>,
    #[serde(default)]
    test_regex: Option<StringOrVec>,
    #[serde(default)]
    roots: Option<Vec<String>>,
    #[serde(default)]
    test_path_ignore_patterns: Option<Vec<String>>,
}

impl RawJestConfig {
    fn into_root_config(self, root: &str) -> JestRootConfig {
        JestRootConfig {
            root: root.to_string(),
            test_match: self.test_match,
            test_regex: self.test_regex.map_or_else(Vec::new, StringOrVec::into_vec),
            roots: self.roots.unwrap_or_default(),
            test_path_ignore_patterns: self.test_path_ignore_patterns,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PackageJestField {
    Config(RawJestConfig),
    Path(String),
}

#[derive(Deserialize)]
struct PackageJsonJest {
    #[serde(default)]
    jest: Option<PackageJestField>,
}

pub enum PackageJest {
    None,
    Config(JestRootConfig),
    ConfigPath(String),
}

pub fn parse_jest_config_json(root: &str, raw: &str) -> Result<JestRootConfig> {
    let parsed: RawJestConfig = serde_json::from_str(raw)?;
    Ok(parsed.into_root_config(root))
}

pub fn parse_package_json_jest(root: &str, raw: &str) -> Result<PackageJest> {
    let parsed: PackageJsonJest = serde_json::from_str(raw)?;
    Ok(match parsed.jest {
        None => PackageJest::None,
        Some(PackageJestField::Config(cfg)) => PackageJest::Config(cfg.into_root_config(root)),
        Some(PackageJestField::Path(path)) => PackageJest::ConfigPath(path),
    })
}

struct CompiledJestGlob {
    pattern: Pattern,
    repo_relative: bool,
}

enum JestSelector {
    Globs(Vec<CompiledJestGlob>),
    Regexes(Vec<Regex>),
}

pub struct JestMatcher {
    root: String,
    roots: Vec<String>,
    selector: JestSelector,
    ignore: Vec<Regex>,
}

fn dir_contains(path: &str, dir: &str) -> bool {
    dir.is_empty()
        || path == dir
        || path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn expand_root_dir_for_regex(root: &str, pattern: &str) -> String {
    let replacement = if root.is_empty() {
        String::new()
    } else {
        format!("/{}", regex::escape(root))
    };
    pattern.replace("<rootDir>", &replacement)
}

fn compile_jest_glob(root: &str, raw: &str, opts: PatternOptions) -> Result<CompiledJestGlob> {
    if let Some(rest) = raw.strip_prefix("<rootDir>/") {
        if !rest.starts_with("../") && !rest.contains("/../") {
            let pattern = Pattern::compile(rest, opts)
                .map_err(|e| anyhow!("invalid Jest testMatch glob {raw:?}: {e}"))?;
            return Ok(CompiledJestGlob {
                pattern,
                repo_relative: false,
            });
        }
        let meta = rest
            .find(['*', '?', '[', '{', '(', '!', '@', '+'])
            .unwrap_or(rest.len());
        let split_at = rest[..meta].rfind('/').map_or(0, |i| i + 1);
        let (lit, tail) = rest.split_at(split_at);
        let base = join_rel(root, lit.trim_end_matches('/'))
            .ok_or_else(|| anyhow!("Jest testMatch glob {raw:?} escapes repository root"))?;
        let full = if base.is_empty() {
            tail.to_string()
        } else {
            format!("{base}/{tail}")
        };
        let pattern = Pattern::compile(&full, opts)
            .map_err(|e| anyhow!("invalid Jest testMatch glob {raw:?}: {e}"))?;
        return Ok(CompiledJestGlob {
            pattern,
            repo_relative: true,
        });
    }
    if raw.contains("<rootDir>") {
        let replaced = raw.replace("<rootDir>", root);
        let trimmed = replaced.trim_start_matches('/');
        let pattern = Pattern::compile(trimmed, opts)
            .map_err(|e| anyhow!("invalid Jest testMatch glob {raw:?}: {e}"))?;
        return Ok(CompiledJestGlob {
            pattern,
            repo_relative: true,
        });
    }
    let trimmed = raw.trim_start_matches('/');
    let pattern = Pattern::compile(trimmed, opts)
        .map_err(|e| anyhow!("invalid Jest testMatch glob {raw:?}: {e}"))?;
    Ok(CompiledJestGlob {
        pattern,
        repo_relative: false,
    })
}

impl JestMatcher {
    pub fn defaults() -> Result<JestMatcher> {
        JestMatcher::new(&JestRootConfig::defaults_for(String::new()))
    }

    pub fn new(config: &JestRootConfig) -> Result<JestMatcher> {
        if config.test_match.is_some() && !config.test_regex.is_empty() {
            bail!("Jest config cannot specify both testMatch and testRegex");
        }
        let opts = PatternOptions::walker().match_hidden(true);
        let selector = if !config.test_regex.is_empty() {
            let mut compiled = Vec::with_capacity(config.test_regex.len());
            for raw in &config.test_regex {
                let expanded = expand_root_dir_for_regex(&config.root, raw);
                compiled.push(
                    Regex::new(&expanded)
                        .map_err(|e| anyhow!("invalid Jest testRegex {raw:?}: {e}"))?,
                );
            }
            JestSelector::Regexes(compiled)
        } else {
            let globs: Vec<&str> = match &config.test_match {
                Some(custom) => custom.iter().map(String::as_str).collect(),
                None => JEST_DEFAULT_TEST_MATCH.to_vec(),
            };
            let mut compiled = Vec::with_capacity(globs.len());
            for raw in globs {
                compiled.push(compile_jest_glob(&config.root, raw, opts)?);
            }
            JestSelector::Globs(compiled)
        };
        let ignore_raw: Vec<&str> = match &config.test_path_ignore_patterns {
            Some(custom) => custom.iter().map(String::as_str).collect(),
            None => vec![JEST_DEFAULT_TEST_PATH_IGNORE],
        };
        let mut ignore = Vec::with_capacity(ignore_raw.len());
        for raw in ignore_raw {
            let expanded = expand_root_dir_for_regex(&config.root, raw);
            ignore.push(
                Regex::new(&expanded)
                    .map_err(|e| anyhow!("invalid Jest testPathIgnorePatterns {raw:?}: {e}"))?,
            );
        }
        let roots = if config.roots.is_empty() {
            vec![config.root.clone()]
        } else {
            let mut out = Vec::new();
            for entry in &config.roots {
                let rel_entry = entry.replace("<rootDir>", ".");
                if let Some(dir) = join_rel(&config.root, &rel_entry) {
                    out.push(dir);
                }
            }
            out
        };
        Ok(JestMatcher {
            root: config.root.clone(),
            roots,
            selector,
            ignore,
        })
    }

    pub fn root(&self) -> &str {
        &self.root
    }

    pub fn covers_root(&self, rel: &str) -> bool {
        dir_contains(rel, &self.root)
    }

    pub fn covers_any_configured_root(&self, rel: &str) -> bool {
        self.roots.iter().any(|r| dir_contains(rel, r))
    }

    pub fn selects(&self, rel: &str) -> bool {
        if !self.covers_any_configured_root(rel) {
            return false;
        }
        let rooted = format!("/{rel}");
        if self.ignore.iter().any(|re| re.is_match(&rooted)) {
            return false;
        }
        match &self.selector {
            JestSelector::Regexes(res) => res.iter().any(|re| re.is_match(&rooted)),
            JestSelector::Globs(globs) => {
                let rel_to_root = if self.root.is_empty() {
                    Some(rel)
                } else {
                    rel.strip_prefix(&self.root)
                        .and_then(|rest| rest.strip_prefix('/'))
                };
                globs.iter().any(|g| {
                    if g.repo_relative {
                        g.pattern.is_match_glob_path(rel)
                    } else {
                        rel_to_root.is_some_and(|sub| g.pattern.is_match_glob_path(sub))
                    }
                })
            }
        }
    }
}

include!(concat!(env!("OUT_DIR"), "/oxc_jest_test_fns.rs"));

pub fn jest_test_fn_names() -> &'static [&'static str] {
    OXC_JEST_TEST_FNS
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
    if !OXC_JEST_TEST_FNS.contains(&ident.name.as_str()) {
        return false;
    }
    let scoping = semantic.scoping();
    semantic.is_reference_to_global_variable(ident)
        || ident
            .reference_id
            .get()
            .and_then(|rid| scoping.get_reference(rid).symbol_id())
            .is_some_and(|sid| scoping.symbol_flags(sid).is_import())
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

fn is_require_expr(expr: &Expression<'_>) -> bool {
    let inner = expr.get_inner_expression();
    match inner {
        Expression::CallExpression(call) => call.is_require_call(),
        _ => inner
            .as_member_expression()
            .is_some_and(|member| is_require_expr(member.object())),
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
                out.extend(
                    d.id.get_binding_identifiers()
                        .into_iter()
                        .map(|id| id.name.to_string()),
                );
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
            if call.callee_name() == Some("createRequire") {
                return true;
            }
        }
    }
    false
}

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
        if m.object.is_specific_id("module") && m.property.name == "exports" {
            match &assign.right {
                Expression::Identifier(id) => {
                    exported.insert(id.name.to_string());
                }
                Expression::ObjectExpression(obj) => {
                    for prop in &obj.properties {
                        if let ObjectPropertyKind::ObjectProperty(p) = prop {
                            if let Some(name) = p.key.static_name().and_then(|n| n.into_cow_str()) {
                                exported.insert(name.into_owned());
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
        } else if m.object.is_specific_id("exports")
            || m.object.is_specific_member_access("module", "exports")
        {
            exported.insert(m.property.name.to_string());
            if let Expression::Identifier(id) = &assign.right {
                exported.insert(id.name.to_string());
            }
        }
    }
}

fn collect_class_members(
    semantic: &Semantic<'_>,
    body_syntax: &BodySyntax,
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
                let Some(name) = m.key.static_name().and_then(|n| n.into_cow_str()) else {
                    continue;
                };
                let start = usize::try_from(m.span.start)?;
                let end = usize::try_from(m.span.end)?;
                let key_start = usize::try_from(m.key.span().start)?;
                let key_end = usize::try_from(m.key.span().end)?;
                let member_exported =
                    is_exported && !matches!(m.accessibility, Some(TSAccessibility::Protected));
                let sig = lines.text(src, start).trim().to_string();
                symbols.push(Symbol {
                    name: name.into_owned(),
                    kind: SymbolKind::Method,
                    line: lines.line_of(start),
                    end_line: lines.line_of(end.saturating_sub(1).max(start)),
                    exported: member_exported,
                    test_only: false,
                    signature: truncate_signature(&sig, MAX_SYMBOL_SIGNATURE_CHARS),
                    body_hash: body_syntax.normalized_body_hash(
                        src,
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
                let sig = lines.text(src, start).trim().to_string();
                symbols.push(Symbol {
                    name: name.into_owned(),
                    kind: SymbolKind::Method,
                    line: lines.line_of(start),
                    end_line: lines.line_of(end.saturating_sub(1).max(start)),
                    exported: member_exported,
                    test_only: false,
                    signature: truncate_signature(&sig, MAX_SYMBOL_SIGNATURE_CHARS),
                    body_hash: body_syntax.normalized_body_hash(
                        src,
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

const MAX_SYMBOL_SIGNATURE_CHARS: usize = 240;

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

fn is_trivial_ts_type_decl(decl_kind: AstKind<'_>, is_exported: bool) -> bool {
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

fn truncate_signature(raw: &str, max_chars: usize) -> String {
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

fn import_entry_name(name: &ImportImportName<'_>) -> String {
    match name {
        ImportImportName::Name(n) => n.name.to_string(),
        ImportImportName::Default(_) => "default".to_string(),
        ImportImportName::NamespaceObject | ImportImportName::Source(_) => "*".to_string(),
    }
}

fn module_reference_target(reference: &TSModuleReference<'_>) -> Option<(String, String)> {
    match reference {
        TSModuleReference::ExternalModuleReference(external) => external
            .expression
            .value
            .as_str()
            .map(|specifier| (specifier.to_string(), "*".to_string())),
        TSModuleReference::IdentifierReference(id) => Some((id.name.to_string(), "*".to_string())),
        TSModuleReference::QualifiedName(q) => Some((q.left.to_string(), q.right.name.to_string())),
    }
}

fn require_target(expr: &Expression<'_>) -> Option<(String, Option<String>)> {
    let inner = expr.get_inner_expression();
    if let Expression::CallExpression(call) = inner
        && call.is_require_call()
    {
        let specifier = call
            .arguments
            .first()
            .and_then(Argument::as_expression)
            .and_then(literal)?;
        return Some((specifier, None));
    }
    let member = inner.as_member_expression()?;
    let (specifier, first) = require_target(member.object())?;
    let name = first.or_else(|| {
        member
            .static_property_name()
            .and_then(|n| n.as_str())
            .map(str::to_string)
    });
    Some((specifier, name))
}

fn require_bindings_by_name(program: &Program<'_>) -> HashMap<String, (String, String)> {
    let mut out = HashMap::new();
    for stmt in &program.body {
        let Statement::VariableDeclaration(decl) = stmt else {
            continue;
        };
        for d in &decl.declarations {
            let Some((specifier, member)) = d.init.as_ref().and_then(require_target) else {
                continue;
            };
            match &d.id {
                BindingPattern::BindingIdentifier(id) => {
                    out.insert(
                        id.name.to_string(),
                        (specifier, member.unwrap_or_else(|| "*".to_string())),
                    );
                }
                BindingPattern::ObjectPattern(pattern) if member.is_none() => {
                    for property in &pattern.properties {
                        let Some(key) = property.key.static_name().and_then(|n| n.into_cow_str())
                        else {
                            continue;
                        };
                        for id in property.value.get_binding_identifiers() {
                            out.insert(id.name.to_string(), (specifier.clone(), key.to_string()));
                        }
                    }
                }
                _ => {
                    for id in d.id.get_binding_identifiers() {
                        out.insert(id.name.to_string(), (specifier.clone(), "*".to_string()));
                    }
                }
            }
        }
    }
    out
}

fn commonjs_reexport(
    value: &Expression<'_>,
    required: &HashMap<String, (String, String)>,
) -> Option<(String, String)> {
    if let Some((specifier, member)) = require_target(value) {
        return Some((specifier, member.unwrap_or_else(|| "*".to_string())));
    }
    match value.get_inner_expression() {
        Expression::Identifier(id) => required.get(id.name.as_str()).cloned(),
        _ => None,
    }
}

fn commonjs_reexports(
    program: &Program<'_>,
    lines: &Lines,
    out: &mut Vec<Indirection>,
) -> Result<()> {
    let required = require_bindings_by_name(program);
    for stmt in &program.body {
        let Statement::ExpressionStatement(es) = stmt else {
            continue;
        };
        let line = lines.line_of(usize::try_from(es.span.start)?);
        let mut found = Vec::new();
        match es.expression.get_inner_expression() {
            Expression::AssignmentExpression(assign) => {
                let Some(target) = assign.left.as_member_expression() else {
                    continue;
                };
                let object = target.object();
                let whole = object.is_specific_id("module")
                    && target.static_property_name().and_then(|n| n.as_str()) == Some("exports");
                let member = object.is_specific_id("exports")
                    || object.is_specific_member_access("module", "exports");
                if !whole && !member {
                    continue;
                }
                found.extend(commonjs_reexport(&assign.right, &required));
                if whole
                    && let Expression::ObjectExpression(obj) = assign.right.get_inner_expression()
                {
                    for property in &obj.properties {
                        match property {
                            ObjectPropertyKind::ObjectProperty(p) => {
                                found.extend(commonjs_reexport(&p.value, &required));
                            }
                            ObjectPropertyKind::SpreadProperty(s) => {
                                found.extend(commonjs_reexport(&s.argument, &required));
                            }
                            ObjectPropertyKind::MethodProperty(_) => {}
                        }
                    }
                }
            }
            Expression::CallExpression(call)
                if call.callee.as_member_expression().is_some_and(|callee| {
                    callee.object().is_specific_id("Object")
                        && callee.static_property_name().and_then(|n| n.as_str()) == Some("assign")
                }) && call
                    .arguments
                    .first()
                    .and_then(Argument::as_expression)
                    .is_some_and(|first| {
                        first.is_specific_id("exports")
                            || first.is_specific_member_access("module", "exports")
                    }) =>
            {
                for argument in call.arguments.iter().skip(1) {
                    if let Some(value) = argument.as_expression() {
                        found.extend(commonjs_reexport(value, &required));
                    }
                }
            }
            _ => {}
        }
        for (specifier, name) in found {
            out.push(Indirection {
                kind: IndirectionKind::ReExport,
                name,
                specifier,
                line,
            });
        }
    }
    Ok(())
}

fn forwards_jsx_parameter(
    element: &JSXElement<'_>,
    params: &FormalParameters<'_>,
    semantic: &Semantic<'_>,
    same_name: bool,
) -> bool {
    let attributes = &element.opening_element.attributes;
    let named_props = attributes
        .iter()
        .filter_map(JSXAttributeItem::as_attribute)
        .count();
    if !same_name && named_props == 0 {
        return false;
    }
    let bindings: HashSet<_> = params
        .items
        .iter()
        .map(|p| &p.pattern)
        .chain(params.rest.iter().map(|p| &p.rest.argument))
        .flat_map(BindingPattern::get_binding_identifiers)
        .filter_map(|id| id.symbol_id.get())
        .collect();
    let forwarded = |expr: &Expression<'_>| {
        let mut root = expr.get_inner_expression();
        while let Some(member) = root.as_member_expression() {
            root = member.object().get_inner_expression();
        }
        let Expression::Identifier(id) = root else {
            return false;
        };
        id.reference_id
            .get()
            .and_then(|r| semantic.scoping().get_reference(r).symbol_id())
            .is_some_and(|symbol| bindings.contains(&symbol))
    };
    attributes.iter().any(|attr| match attr {
        JSXAttributeItem::SpreadAttribute(spread) => forwarded(&spread.argument),
        JSXAttributeItem::Attribute(attr) => {
            (same_name || named_props > 1)
                && matches!(
                    &attr.value, Some(JSXAttributeValue::ExpressionContainer(value))
                    if value.expression.as_expression().is_some_and(forwarded)
                )
        }
    }) || element.children.iter().any(|child| {
        matches!(
            child, JSXChild::ExpressionContainer(value)
            if value.expression.as_expression().is_some_and(forwarded)
        )
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConstVal {
    Truthy,
    FalsyDefined,
    Nullish,
    Unknown,
}

impl ConstVal {
    fn to_bool(self) -> Option<bool> {
        match self {
            ConstVal::Truthy => Some(true),
            ConstVal::FalsyDefined | ConstVal::Nullish => Some(false),
            ConstVal::Unknown => None,
        }
    }

    fn is_nullish(self) -> Option<bool> {
        match self {
            ConstVal::Nullish => Some(true),
            ConstVal::Truthy | ConstVal::FalsyDefined => Some(false),
            ConstVal::Unknown => None,
        }
    }
}

fn eval_const_val(expr: &Expression<'_>, semantic: &Semantic<'_>, depth: u8) -> ConstVal {
    if depth > 8 {
        return ConstVal::Unknown;
    }
    match expr.get_inner_expression() {
        Expression::BooleanLiteral(b) => {
            if b.value {
                ConstVal::Truthy
            } else {
                ConstVal::FalsyDefined
            }
        }
        Expression::NullLiteral(_) => ConstVal::Nullish,
        Expression::NumericLiteral(n) => {
            if n.value == 0.0 || n.value.is_nan() {
                ConstVal::FalsyDefined
            } else {
                ConstVal::Truthy
            }
        }
        Expression::BigIntLiteral(b) => {
            if b.is_zero() {
                ConstVal::FalsyDefined
            } else {
                ConstVal::Truthy
            }
        }
        Expression::StringLiteral(s) => {
            if s.value.is_empty() {
                ConstVal::FalsyDefined
            } else {
                ConstVal::Truthy
            }
        }
        Expression::TemplateLiteral(t) => {
            if t.quasis
                .iter()
                .any(|q| q.value.cooked.as_ref().is_some_and(|s| !s.is_empty()))
            {
                ConstVal::Truthy
            } else if t.expressions.is_empty() {
                ConstVal::FalsyDefined
            } else {
                ConstVal::Unknown
            }
        }
        Expression::ObjectExpression(_)
        | Expression::ArrayExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_)
        | Expression::ClassExpression(_)
        | Expression::RegExpLiteral(_)
        | Expression::JSXElement(_)
        | Expression::JSXFragment(_) => ConstVal::Truthy,
        Expression::Identifier(id) => {
            let sym = id
                .reference_id
                .get()
                .and_then(|r| semantic.scoping().get_reference(r).symbol_id());
            match sym {
                None => match id.name.as_str() {
                    "undefined" => ConstVal::Nullish,
                    "NaN" => ConstVal::FalsyDefined,
                    "Infinity" => ConstVal::Truthy,
                    _ => ConstVal::Unknown,
                },
                Some(sym) if semantic.scoping().symbol_flags(sym).is_const_variable() => {
                    if let AstKind::VariableDeclarator(decl) = semantic
                        .nodes()
                        .kind(semantic.scoping().symbol_declaration(sym))
                        && let Some(init) = &decl.init
                    {
                        eval_const_val(init, semantic, depth + 1)
                    } else {
                        ConstVal::Unknown
                    }
                }
                Some(_) => ConstVal::Unknown,
            }
        }
        Expression::UnaryExpression(u) => match u.operator {
            UnaryOperator::LogicalNot => {
                match eval_const_val(&u.argument, semantic, depth + 1).to_bool() {
                    Some(true) => ConstVal::FalsyDefined,
                    Some(false) => ConstVal::Truthy,
                    None => ConstVal::Unknown,
                }
            }
            UnaryOperator::Void => ConstVal::Nullish,
            UnaryOperator::Typeof => ConstVal::Truthy,
            UnaryOperator::UnaryPlus | UnaryOperator::UnaryNegation => {
                if let Expression::NumericLiteral(n) = u.argument.get_inner_expression() {
                    if n.value == 0.0 || n.value.is_nan() {
                        ConstVal::FalsyDefined
                    } else {
                        ConstVal::Truthy
                    }
                } else {
                    ConstVal::Unknown
                }
            }
            _ => ConstVal::Unknown,
        },
        Expression::LogicalExpression(l) => match l.operator {
            LogicalOperator::And => match eval_const_val(&l.left, semantic, depth + 1) {
                v @ (ConstVal::FalsyDefined | ConstVal::Nullish) => v,
                ConstVal::Truthy => eval_const_val(&l.right, semantic, depth + 1),
                ConstVal::Unknown => ConstVal::Unknown,
            },
            LogicalOperator::Or => match eval_const_val(&l.left, semantic, depth + 1) {
                ConstVal::Truthy => ConstVal::Truthy,
                ConstVal::FalsyDefined | ConstVal::Nullish => {
                    eval_const_val(&l.right, semantic, depth + 1)
                }
                ConstVal::Unknown => ConstVal::Unknown,
            },
            LogicalOperator::Coalesce => match eval_const_val(&l.left, semantic, depth + 1) {
                v @ (ConstVal::Truthy | ConstVal::FalsyDefined) => v,
                ConstVal::Nullish => eval_const_val(&l.right, semantic, depth + 1),
                ConstVal::Unknown => ConstVal::Unknown,
            },
        },
        Expression::ConditionalExpression(c) => {
            match eval_const_val(&c.test, semantic, depth + 1).to_bool() {
                Some(true) => eval_const_val(&c.consequent, semantic, depth + 1),
                Some(false) => eval_const_val(&c.alternate, semantic, depth + 1),
                None => {
                    let a = eval_const_val(&c.consequent, semantic, depth + 1);
                    let b = eval_const_val(&c.alternate, semantic, depth + 1);
                    if a == b { a } else { ConstVal::Unknown }
                }
            }
        }
        Expression::SequenceExpression(s) => {
            s.expressions.last().map_or(ConstVal::Nullish, |last| {
                eval_const_val(last, semantic, depth + 1)
            })
        }
        _ => ConstVal::Unknown,
    }
}

#[derive(Clone, Copy)]
struct ReachableJsx<'a> {
    owner: SymbolId,
    params: &'a FormalParameters<'a>,
    compound: bool,
}

#[derive(Default)]
struct StmtFlow {
    fallthrough: bool,
    breaks: HashSet<Option<String>>,
    continues: HashSet<Option<String>>,
}

impl StmtFlow {
    fn normal() -> Self {
        Self {
            fallthrough: true,
            breaks: HashSet::new(),
            continues: HashSet::new(),
        }
    }

    fn merge(&mut self, other: Self) {
        self.fallthrough |= other.fallthrough;
        self.breaks.extend(other.breaks);
        self.continues.extend(other.continues);
    }
}

fn unwrap_jsx_return_expr<'a>(mut expr: &'a Expression<'a>) -> &'a Expression<'a> {
    loop {
        match expr {
            Expression::ParenthesizedExpression(p) => expr = &p.expression,
            Expression::TSSatisfiesExpression(s) => expr = &s.expression,
            _ => return expr,
        }
    }
}

fn collect_jsx_children<'a>(
    children: &'a [JSXChild<'a>],
    compound: bool,
    owner: SymbolId,
    params: &'a FormalParameters<'a>,
    semantic: &Semantic<'a>,
    out: &mut HashMap<Span, ReachableJsx<'a>>,
) {
    for child in children {
        match child {
            JSXChild::Element(nested) => {
                collect_jsx_element(nested, compound, owner, params, semantic, out);
            }
            JSXChild::Fragment(frag) => {
                collect_jsx_children(&frag.children, compound, owner, params, semantic, out);
            }
            JSXChild::ExpressionContainer(ec) => {
                if let Some(inner) = ec.expression.as_expression() {
                    collect_value_jsx(inner, compound, owner, params, semantic, out);
                }
            }
            _ => {}
        }
    }
}

fn collect_jsx_element<'a>(
    el: &'a JSXElement<'a>,
    compound: bool,
    owner: SymbolId,
    params: &'a FormalParameters<'a>,
    semantic: &Semantic<'a>,
    out: &mut HashMap<Span, ReachableJsx<'a>>,
) {
    let el_compound = compound
        || matches!(el.opening_element.name, JSXElementName::MemberExpression(_))
        || el.children.iter().any(|child| {
            matches!(
                child,
                JSXChild::Element(nested) if nested.opening_element.name.get_identifier().is_some()
            )
        });
    out.entry(el.span)
        .and_modify(|existing| existing.compound |= el_compound)
        .or_insert(ReachableJsx {
            owner,
            params,
            compound: el_compound,
        });
    let child_compound = compound || el.opening_element.name.get_identifier().is_some();
    collect_jsx_children(&el.children, child_compound, owner, params, semantic, out);
}

fn collect_value_jsx<'a>(
    expr: &'a Expression<'a>,
    compound: bool,
    owner: SymbolId,
    params: &'a FormalParameters<'a>,
    semantic: &Semantic<'a>,
    out: &mut HashMap<Span, ReachableJsx<'a>>,
) {
    match unwrap_jsx_return_expr(expr) {
        Expression::JSXElement(el) => {
            collect_jsx_element(el, compound, owner, params, semantic, out);
        }
        Expression::JSXFragment(frag) => {
            collect_jsx_children(&frag.children, compound, owner, params, semantic, out);
        }
        Expression::ConditionalExpression(c) => {
            match eval_const_val(&c.test, semantic, 0).to_bool() {
                Some(true) => {
                    collect_value_jsx(&c.consequent, compound, owner, params, semantic, out);
                }
                Some(false) => {
                    collect_value_jsx(&c.alternate, compound, owner, params, semantic, out);
                }
                None => {
                    collect_value_jsx(&c.consequent, compound, owner, params, semantic, out);
                    collect_value_jsx(&c.alternate, compound, owner, params, semantic, out);
                }
            }
        }
        Expression::LogicalExpression(l) => match l.operator {
            LogicalOperator::And => {
                if eval_const_val(&l.left, semantic, 0).to_bool() != Some(false) {
                    collect_value_jsx(&l.right, compound, owner, params, semantic, out);
                }
            }
            LogicalOperator::Or => {
                collect_value_jsx(&l.left, compound, owner, params, semantic, out);
                if eval_const_val(&l.left, semantic, 0).to_bool() != Some(true) {
                    collect_value_jsx(&l.right, compound, owner, params, semantic, out);
                }
            }
            LogicalOperator::Coalesce => {
                collect_value_jsx(&l.left, compound, owner, params, semantic, out);
                if eval_const_val(&l.left, semantic, 0).is_nullish() != Some(false) {
                    collect_value_jsx(&l.right, compound, owner, params, semantic, out);
                }
            }
        },
        Expression::SequenceExpression(seq) => {
            if let Some(last) = seq.expressions.last() {
                collect_value_jsx(last, compound, owner, params, semantic, out);
            }
        }
        _ => {}
    }
}

fn merge_reachable_jsx<'a>(
    dst: &mut HashMap<Span, ReachableJsx<'a>>,
    src: HashMap<Span, ReachableJsx<'a>>,
) {
    for (span, item) in src {
        dst.entry(span)
            .and_modify(|existing| existing.compound |= item.compound)
            .or_insert(item);
    }
}

fn static_switch_key(expr: &Expression<'_>) -> Option<String> {
    match expr.get_inner_expression() {
        Expression::StringLiteral(s) => s.value.as_str().map(|v| format!("s:{v}")),
        Expression::NumericLiteral(n) if !n.value.is_nan() => Some(format!("n:{}", n.value)),
        Expression::BooleanLiteral(b) => Some(format!("b:{}", b.value)),
        Expression::NullLiteral(_) => Some("null".to_owned()),
        _ => None,
    }
}

fn walk_stmt_for_returns<'a>(
    stmt: &'a Statement<'a>,
    owner: SymbolId,
    params: &'a FormalParameters<'a>,
    semantic: &Semantic<'a>,
    out: &mut HashMap<Span, ReachableJsx<'a>>,
) -> StmtFlow {
    match stmt {
        Statement::ReturnStatement(ret) => {
            if let Some(arg) = &ret.argument {
                collect_value_jsx(arg, false, owner, params, semantic, out);
            }
            StmtFlow::default()
        }
        Statement::ThrowStatement(_) => StmtFlow::default(),
        Statement::BreakStatement(b) => {
            let mut flow = StmtFlow::default();
            flow.breaks
                .insert(b.label.as_ref().map(|l| l.name.to_string()));
            flow
        }
        Statement::ContinueStatement(c) => {
            let mut flow = StmtFlow::default();
            flow.continues
                .insert(c.label.as_ref().map(|l| l.name.to_string()));
            flow
        }
        Statement::BlockStatement(blk) => {
            walk_stmts_for_returns(&blk.body, owner, params, semantic, out)
        }
        Statement::IfStatement(ifs) => match eval_const_val(&ifs.test, semantic, 0).to_bool() {
            Some(true) => walk_stmt_for_returns(&ifs.consequent, owner, params, semantic, out),
            Some(false) => match &ifs.alternate {
                Some(alt) => walk_stmt_for_returns(alt, owner, params, semantic, out),
                None => StmtFlow::normal(),
            },
            None => {
                let mut flow = walk_stmt_for_returns(&ifs.consequent, owner, params, semantic, out);
                let alt_flow = match &ifs.alternate {
                    Some(alt) => walk_stmt_for_returns(alt, owner, params, semantic, out),
                    None => StmtFlow::normal(),
                };
                flow.merge(alt_flow);
                flow
            }
        },
        Statement::WhileStatement(w) => match eval_const_val(&w.test, semantic, 0).to_bool() {
            Some(false) => StmtFlow::normal(),
            Some(true) => {
                let mut body = walk_stmt_for_returns(&w.body, owner, params, semantic, out);
                let has_break = body.breaks.remove(&None);
                body.continues.remove(&None);
                body.fallthrough = has_break;
                body
            }
            None => {
                let mut body = walk_stmt_for_returns(&w.body, owner, params, semantic, out);
                body.breaks.remove(&None);
                body.continues.remove(&None);
                body.fallthrough = true;
                body
            }
        },
        Statement::ForStatement(f) => {
            let test_bool = f
                .test
                .as_ref()
                .map_or(Some(true), |t| eval_const_val(t, semantic, 0).to_bool());
            match test_bool {
                Some(false) => StmtFlow::normal(),
                Some(true) => {
                    let mut body = walk_stmt_for_returns(&f.body, owner, params, semantic, out);
                    let has_break = body.breaks.remove(&None);
                    body.continues.remove(&None);
                    body.fallthrough = has_break;
                    body
                }
                None => {
                    let mut body = walk_stmt_for_returns(&f.body, owner, params, semantic, out);
                    body.breaks.remove(&None);
                    body.continues.remove(&None);
                    body.fallthrough = true;
                    body
                }
            }
        }
        Statement::DoWhileStatement(d) => {
            let mut body = walk_stmt_for_returns(&d.body, owner, params, semantic, out);
            let can_repeat = body.fallthrough || body.continues.remove(&None);
            let has_break = body.breaks.remove(&None);
            if can_repeat && eval_const_val(&d.test, semantic, 0).to_bool() == Some(true) {
                body.fallthrough = has_break;
            } else {
                body.fallthrough = body.fallthrough || has_break;
            }
            body
        }
        Statement::ForInStatement(fi) => {
            let mut body = walk_stmt_for_returns(&fi.body, owner, params, semantic, out);
            body.breaks.remove(&None);
            body.continues.remove(&None);
            body.fallthrough = true;
            body
        }
        Statement::ForOfStatement(fo) => {
            let mut body = walk_stmt_for_returns(&fo.body, owner, params, semantic, out);
            body.breaks.remove(&None);
            body.continues.remove(&None);
            body.fallthrough = true;
            body
        }
        Statement::SwitchStatement(sw) => {
            let disc = static_switch_key(&sw.discriminant);
            let exact_match_idx = disc.as_ref().and_then(|key| {
                let mut default_idx = None;
                let mut all_static = true;
                for (idx, case) in sw.cases.iter().enumerate() {
                    match &case.test {
                        Some(test) => match static_switch_key(test) {
                            Some(k) if &k == key => return Some(idx),
                            Some(_) => {}
                            None => all_static = false,
                        },
                        None => default_idx = Some(idx),
                    }
                }
                if all_static { default_idx } else { None }
            });
            let mut combined = StmtFlow::default();
            if let Some(start) = exact_match_idx {
                let mut active = true;
                for case in &sw.cases[start..] {
                    if !active {
                        break;
                    }
                    let mut cf =
                        walk_stmts_for_returns(&case.consequent, owner, params, semantic, out);
                    let broke = cf.breaks.remove(&None);
                    combined.breaks.extend(cf.breaks);
                    combined.continues.extend(cf.continues);
                    if broke {
                        combined.fallthrough = true;
                    }
                    active = cf.fallthrough;
                }
                if active {
                    combined.fallthrough = true;
                }
            } else {
                let has_default = sw.cases.iter().any(|c| c.test.is_none());
                if !has_default {
                    combined.fallthrough = true;
                }
                let mut fall = false;
                for case in &sw.cases {
                    let mut cf =
                        walk_stmts_for_returns(&case.consequent, owner, params, semantic, out);
                    let broke = cf.breaks.remove(&None);
                    combined.breaks.extend(cf.breaks);
                    combined.continues.extend(cf.continues);
                    if broke {
                        combined.fallthrough = true;
                    }
                    fall = cf.fallthrough;
                }
                if fall {
                    combined.fallthrough = true;
                }
            }
            combined
        }
        Statement::LabeledStatement(lbl) => {
            let name = lbl.label.name.to_string();
            let mut body = walk_stmt_for_returns(&lbl.body, owner, params, semantic, out);
            if body.breaks.remove(&Some(name.clone())) {
                body.fallthrough = true;
            }
            body.continues.remove(&Some(name));
            body
        }
        Statement::TryStatement(tr) => {
            let mut try_hits = HashMap::new();
            let mut f_try =
                walk_stmts_for_returns(&tr.block.body, owner, params, semantic, &mut try_hits);
            let mut catch_hits = HashMap::new();
            let f_catch = match &tr.handler {
                Some(handler) => walk_stmts_for_returns(
                    &handler.body.body,
                    owner,
                    params,
                    semantic,
                    &mut catch_hits,
                ),
                None => StmtFlow::default(),
            };
            f_try.merge(f_catch);
            if let Some(fin) = &tr.finalizer {
                let mut fin_hits = HashMap::new();
                let f_fin =
                    walk_stmts_for_returns(&fin.body, owner, params, semantic, &mut fin_hits);
                if !f_fin.fallthrough {
                    merge_reachable_jsx(out, fin_hits);
                    return f_fin;
                }
                merge_reachable_jsx(out, try_hits);
                merge_reachable_jsx(out, catch_hits);
                merge_reachable_jsx(out, fin_hits);
                f_try.breaks.extend(f_fin.breaks);
                f_try.continues.extend(f_fin.continues);
                f_try
            } else {
                merge_reachable_jsx(out, try_hits);
                merge_reachable_jsx(out, catch_hits);
                f_try
            }
        }
        _ => StmtFlow::normal(),
    }
}

fn walk_stmts_for_returns<'a>(
    stmts: &'a [Statement<'a>],
    owner: SymbolId,
    params: &'a FormalParameters<'a>,
    semantic: &Semantic<'a>,
    out: &mut HashMap<Span, ReachableJsx<'a>>,
) -> StmtFlow {
    let mut flow = StmtFlow::normal();
    for stmt in stmts {
        if !flow.fallthrough {
            break;
        }
        let step = walk_stmt_for_returns(stmt, owner, params, semantic, out);
        flow.fallthrough = step.fallthrough;
        flow.breaks.extend(step.breaks);
        flow.continues.extend(step.continues);
    }
    flow
}

fn collect_exported_reachable_jsx<'a>(
    program: &'a Program<'a>,
    exported: &HashSet<SymbolId>,
    semantic: &Semantic<'a>,
) -> HashMap<Span, ReachableJsx<'a>> {
    let mut out = HashMap::new();
    for stmt in &program.body {
        match stmt {
            Statement::FunctionDeclaration(f) => {
                if let (Some(id), Some(body)) = (&f.id, &f.body)
                    && let Some(sym) = id.symbol_id.get()
                    && exported.contains(&sym)
                {
                    walk_stmts_for_returns(&body.statements, sym, &f.params, semantic, &mut out);
                }
            }
            Statement::ExportDeclaration(ed) => match &ed.declaration {
                Declaration::FunctionDeclaration(f) => {
                    if let (Some(id), Some(body)) = (&f.id, &f.body)
                        && let Some(sym) = id.symbol_id.get()
                        && exported.contains(&sym)
                    {
                        walk_stmts_for_returns(
                            &body.statements,
                            sym,
                            &f.params,
                            semantic,
                            &mut out,
                        );
                    }
                }
                Declaration::VariableDeclaration(vd) => {
                    for decl in &vd.declarations {
                        collect_var_decl_reachable_jsx(decl, exported, semantic, &mut out);
                    }
                }
                _ => {}
            },
            Statement::VariableDeclaration(vd) => {
                for decl in &vd.declarations {
                    collect_var_decl_reachable_jsx(decl, exported, semantic, &mut out);
                }
            }
            Statement::ExportDefaultDeclaration(edd) => {
                if let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &edd.declaration
                    && let (Some(id), Some(body)) = (&f.id, &f.body)
                    && let Some(sym) = id.symbol_id.get()
                    && exported.contains(&sym)
                {
                    walk_stmts_for_returns(&body.statements, sym, &f.params, semantic, &mut out);
                }
            }
            _ => {}
        }
    }
    out
}

fn collect_var_decl_reachable_jsx<'a>(
    decl: &'a VariableDeclarator<'a>,
    exported: &HashSet<SymbolId>,
    semantic: &Semantic<'a>,
    out: &mut HashMap<Span, ReachableJsx<'a>>,
) {
    let BindingPattern::BindingIdentifier(id) = &decl.id else {
        return;
    };
    let Some(sym) = id.symbol_id.get() else {
        return;
    };
    if !exported.contains(&sym) {
        return;
    }
    let Some(init) = decl.init.as_ref() else {
        return;
    };
    match unwrap_jsx_return_expr(init) {
        Expression::ArrowFunctionExpression(arrow) => match &arrow.body {
            ArrowFunctionBody::FunctionBody(body) => {
                walk_stmts_for_returns(&body.statements, sym, &arrow.params, semantic, out);
            }
            expression_body => {
                if let Some(expr) = expression_body.as_expression() {
                    collect_value_jsx(expr, false, sym, &arrow.params, semantic, out);
                }
            }
        },
        Expression::FunctionExpression(func) => {
            if let Some(body) = &func.body {
                walk_stmts_for_returns(&body.statements, sym, &func.params, semantic, out);
            }
        }
        _ => {}
    }
}

fn composes_external_jsx(
    entry: &ImportEntry<'_>,
    imported: &str,
    imports: &[Import],
    reachable: &HashMap<Span, ReachableJsx<'_>>,
    semantic: &Semantic<'_>,
) -> bool {
    let specifier = entry.module_request.name.as_str();
    if entry.is_type
        || !imports
            .iter()
            .any(|i| i.external && i.specifier == specifier)
    {
        return false;
    }
    let scope = semantic.scoping();
    let Some(binding) = scope.get_root_binding(entry.local_name.name.as_str().into()) else {
        return false;
    };
    if !scope.symbol_flags(binding).is_import()
        || scope.symbol_span(binding) != entry.local_name.span
    {
        return false;
    }
    let mut composed = false;
    for reference in semantic.symbol_references(binding) {
        if reference.is_type() || reference.flags().is_value_as_type() {
            continue;
        }
        let mut parents = semantic.nodes().ancestor_kinds(reference.node_id());
        let tag = match parents.find(|node| !matches!(node, AstKind::JSXMemberExpression(_))) {
            Some(AstKind::JSXOpeningElement(tag)) => tag,
            Some(AstKind::JSXClosingElement(_)) => continue,
            _ => return false,
        };
        if composed {
            continue;
        }
        let Some(AstKind::JSXElement(element)) = parents.next() else {
            continue;
        };
        let Some(hit) = reachable.get(&element.span) else {
            continue;
        };
        composed = (hit.compound && !tag.attributes.is_empty())
            || forwards_jsx_parameter(
                element,
                hit.params,
                semantic,
                scope.symbol_name(hit.owner) == imported,
            );
    }
    composed
}

fn indirections(
    module: &ModuleRecord<'_>,
    program: &Program<'_>,
    aliases: &ModuleAliases<'_>,
    lines: &Lines,
    root_require_allowed: bool,
    semantic: &Semantic<'_>,
    imports: &[Import],
) -> Result<Vec<Indirection>> {
    let line_of = |offset: u32| -> Result<u32> { Ok(lines.line_of(usize::try_from(offset)?)) };
    let mut out = Vec::new();
    for entry in &module.star_export_entries {
        if let Some(request) = &entry.module_request {
            out.push(Indirection {
                kind: IndirectionKind::ReExport,
                name: "*".to_string(),
                specifier: request.name.to_string(),
                line: line_of(entry.span.start)?,
            });
        }
    }
    for entry in &module.indirect_export_entries {
        let Some(request) = &entry.module_request else {
            continue;
        };
        let name = match &entry.import_name {
            ExportImportName::Name(n) => n.name.to_string(),
            ExportImportName::All
            | ExportImportName::AllButDefault
            | ExportImportName::Source(_)
            | ExportImportName::Null => "*".to_string(),
        };
        out.push(Indirection {
            kind: IndirectionKind::ReExport,
            name,
            specifier: request.name.to_string(),
            line: line_of(entry.span.start)?,
        });
    }
    for stmt in &program.body {
        if let Statement::ExportDeclaration(decl) = stmt
            && let Declaration::TSImportEqualsDeclaration(eq) = &decl.declaration
            && let Some((specifier, name)) = module_reference_target(&eq.module_reference)
        {
            out.push(Indirection {
                kind: IndirectionKind::ReExport,
                name,
                specifier,
                line: line_of(eq.span.start)?,
            });
        }
    }
    let scope = semantic.scoping();
    let mut exported_values = HashSet::new();
    for entry in &module.local_export_entries {
        let (ExportLocalName::Name(local) | ExportLocalName::Default(local)) = &entry.local_name
        else {
            continue;
        };
        if !entry.is_type
            && let Some(id) = scope.get_root_binding(local.name.as_str().into())
        {
            exported_values.insert(id);
        }
        if let ExportExportName::Name(exported) = &entry.export_name
            && exported.name != local.name
            && matches!(entry.local_name, ExportLocalName::Name(_))
        {
            out.push(Indirection {
                kind: IndirectionKind::Alias,
                name: local.name.to_string(),
                specifier: String::new(),
                line: line_of(entry.span.start)?,
            });
        }
        if let Some((specifier, name)) = aliases.imported(local.name.as_str()) {
            out.push(Indirection {
                kind: IndirectionKind::ReExport,
                name,
                specifier,
                line: line_of(entry.span.start)?,
            });
        }
    }
    for stmt in &program.body {
        let (expression, start) = match stmt {
            Statement::TSExportAssignment(assign) => (&assign.expression, assign.span.start),
            Statement::ExportDefaultDeclaration(export) => match export.declaration.as_expression()
            {
                Some(expression) => {
                    if let Expression::Identifier(id) = expression.get_inner_expression()
                        && let Some(binding) = id
                            .reference_id
                            .get()
                            .and_then(|r| scope.get_reference(r).symbol_id())
                    {
                        exported_values.insert(binding);
                    }
                    (expression, export.span.start)
                }
                None => continue,
            },
            _ => continue,
        };
        if let Some(alias) = expression_alias(expression)
            && let Some((specifier, name)) = aliases.resolve(&alias)
        {
            out.push(Indirection {
                kind: IndirectionKind::ReExport,
                name,
                specifier,
                line: line_of(start)?,
            });
        }
    }
    let has_renamed_value_import = module.import_entries.iter().any(|entry| {
        !entry.is_type
            && matches!(
                &entry.import_name,
                ImportImportName::Name(imported) if imported.name != entry.local_name.name
            )
    });
    let reachable_jsx = if has_renamed_value_import {
        collect_exported_reachable_jsx(program, &exported_values, semantic)
    } else {
        HashMap::new()
    };
    for entry in &module.import_entries {
        if let ImportImportName::Name(imported) = &entry.import_name
            && imported.name != entry.local_name.name
            && !composes_external_jsx(
                entry,
                imported.name.as_str(),
                imports,
                &reachable_jsx,
                semantic,
            )
        {
            out.push(Indirection {
                kind: IndirectionKind::Alias,
                name: imported.name.to_string(),
                specifier: entry.module_request.name.to_string(),
                line: line_of(entry.local_name.span.start)?,
            });
        }
        if matches!(entry.import_name, ImportImportName::NamespaceObject) {
            out.push(Indirection {
                kind: IndirectionKind::GlobImport,
                name: "*".to_string(),
                specifier: entry.module_request.name.to_string(),
                line: line_of(entry.statement_span.start)?,
            });
        }
    }
    if root_require_allowed {
        commonjs_reexports(program, lines, &mut out)?;
    }
    Ok(out)
}

fn literal(e: &Expression<'_>) -> Option<String> {
    match e {
        Expression::StringLiteral(s) => s.value.as_str().map(str::to_string),
        Expression::TemplateLiteral(t) => t
            .single_quasi()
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

fn printed(stmt: &Statement<'_>) -> String {
    let mut codegen = Codegen::new().with_options(CodegenOptions {
        comments: CommentOptions::disabled(),
        ..CodegenOptions::default()
    });
    stmt.print(&mut codegen, Context::default());
    codegen.into_source_text()
}

fn ts_declarations<'a>(alloc: &'a Allocator, program: &Program<'a>) -> Declarations {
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

fn js_declarations(program: &Program<'_>, exported: &HashSet<String>) -> Declarations {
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

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use anyhow::Result;

    use super::{JestMatcher, JestRootConfig, OverlayFs, Resolvers, WorkspacePkg, extract};
    use crate::facts::ImportKind;
    use crate::facts::{Extracted, Import, IndirectionKind};
    use anyhow::bail;
    use oxc_resolver::FileSystem;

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
    fn shadcn_primitive_imports_keep_their_owners() -> Result<()> {
        let path = "components/ui/controls.tsx";
        let source = r#"import { Button as ButtonPrimitive } from '@base-ui/react/button';
import { Dialog as SheetPrimitive } from '@base-ui/react/dialog';
import { Command as CommandPrimitive } from 'cmdk';
import { Switch as SwitchPrimitive } from '@base-ui/react/switch';
import { Toggle as TogglePrimitive } from '@base-ui/react/toggle';
import { ToggleGroup as ToggleGroupPrimitive } from '@base-ui/react/toggle-group';
function Button(props: ButtonPrimitive.Props) { return <ButtonPrimitive data-slot="button" {...props} />; }
export { Button };
export function Sheet() { return <SheetPrimitive.Root data-slot="sheet" />; }
export function Command() { return <CommandPrimitive.Input data-slot="command-input" />; }
export const MotionSwitch = () => <SwitchPrimitive.Root data-slot="switch" />;
export function ToggleGroup() {
    return <ToggleGroupPrimitive data-slot="toggle-group"><TogglePrimitive data-slot="toggle-group-item" /></ToggleGroupPrimitive>;
}"#;
        let result = run(&[file(path, source)], path)?;
        assert!(result.parsed && result.parse_errors.is_empty());
        assert!(result.indirections.is_empty(), "{:?}", result.indirections);
        assert_eq!(result.imports.len(), 6);
        assert!(
            result
                .imports
                .iter()
                .any(|i| i.external && i.symbols == "Dialog")
        );
        Ok(())
    }

    #[test]
    fn jsx_composition_is_independent_of_library_attributes_and_alias_names() -> Result<()> {
        let path = "controls.tsx";
        for (import, body) in [
            (
                "Button as Base",
                "export function Button(props) { return <Base {...props} />; }",
            ),
            (
                "Dialog as Overlay",
                "export const Sheet = props => <Overlay.Root aria-modal {...props} />;",
            ),
            (
                "Toggle as Control",
                "export function ToggleGroupItem({ className, ...rest }) { return <Control className={className} {...rest} />; }",
            ),
            (
                "Select as Choice",
                "function SelectGroup(props: Choice.Group.Props) { return <Choice.Group {...props} />; } export { SelectGroup };",
            ),
            (
                "Command as Widget",
                "export function Palette({className, ...rest}: ComponentProps<typeof Widget>) { return (<Widget className={className} {...rest} />); }",
            ),
        ] {
            let source = format!("import {{ {import} }} from 'external-controls';\n{body}");
            let result = run(&[file(path, &source)], path)?;
            assert!(result.parsed && result.parse_errors.is_empty());
            assert!(
                result.indirections.is_empty(),
                "{source}: {:?}",
                result.indirections
            );
        }
        Ok(())
    }

    #[test]
    fn jsx_composition_follows_returned_values_and_forwarded_parameters() -> Result<()> {
        let path = "button.tsx";
        for body in [
            "export function Button(p) { return p.hidden ? null : <Base {...p} />; }",
            "export const Button = p => p.visible && <Base {...p} />;",
            "export const Button = p => p.override || <Base {...p} />;",
            "export const Button = p => (record(), <Base {...p} />);",
            "export const Button = p => p.override ?? (<Base {...p} /> satisfies JSX.Element);",
            "export const Panel = p => <Base role='switch' disabled={p.disabled} />;",
            "export const Panel = p => <Base role='switch'>{p.children}</Base>;",
            "export const Button = p => <div>{<Base {...p} />}</div>;",
            "export const Button = p => <><div>{p.visible && <Base {...p} />}</div></>;",
            "export function Button(p) { return <Base disabled={p.disabled} />; }",
            "export function Button({disabled: off}) { return <Base disabled={off} />; }",
            "export function Button({children}) { return <Base>{children}</Base>; }",
            "export const Button = p => <Base>{p.children}</Base>;",
            "export const Button = function render(p) { return <Base {...p} />; };",
            "function Button(p) { return <Base {...p} />; } export default Button;",
            "export function Button(p: Props): JSX.Element; export function Button(p: Props) { return <Base {...p} />; }",
            "export function Button(p) { if (p.hidden) return null; return <Base {...p} />; }",
        ] {
            let source = format!("import {{ Button as Base }} from 'external-controls';\n{body}");
            let result = run(&[file(path, &source)], path)?;
            assert!(result.parsed && result.parse_errors.is_empty(), "{source}");
            assert!(
                result.indirections.is_empty(),
                "{source}: {:?}",
                result.indirections
            );
        }
        Ok(())
    }

    #[test]
    fn jsx_composition_rejects_discarded_components_and_unrelated_values() -> Result<()> {
        let path = "button.tsx";
        for body in [
            "export const { name: Button } = function render(p) { return <Base {...p} />; };",
            "const { name: Button } = p => <Base {...p} />; export { Button };",
            "export const Button = p => <Base {...p} /> ? null : false;",
            "export const Button = p => <Base {...p} /> && null;",
            "export const Button = p => (<Base {...p} />, null);",
            "export const Button = p => <Other value={<Base {...p} />} />;",
            "export const Button = p => <Other>{() => <Base {...p} />}</Other>;",
            "function Button(p) { return <Base {...p} />; } export type {Button};",
            "export const Dashboard = p => <Base disabled={p.disabled} />;",
            "export const Dashboard = p => <Base>{p.children}</Base>;",
            "export function Button(p) { if (ready) { const p = other; return <Base value={p.value} />; } return null; }",
            "export function Button({ children }) { if (ready) { const children = other; return <Base>{children}</Base>; } return null; }",
            "export function Button(p) { return <Base disabled={other.disabled} />; }",
            "export function Button(p) { return <Base value={other[p.key]} />; }",
            "export function Button(p) { return <Base onClick={() => read(p)} />; }",
            "export const Button = p => false && <Base {...p} />;",
            "export const Button = p => true || <Base {...p} />;",
            "export const Button = p => 'x' ?? <Base {...p} />;",
            "export const Button = p => true ? null : <Base {...p} />;",
            "export const Button = p => false ? <Base {...p} /> : null;",
            "const OFF = false; export const Button = p => OFF && <Base {...p} />;",
            "export function Button(p) { return null; return <Base {...p} />; }",
            "export function Button(p) { if (false) return <Base {...p} />; return null; }",
            "export function Button(p) { if (true) return null; return <Base {...p} />; }",
            "export function Button(p) { try { return <Base {...p} />; } finally { return null; } }",
            "export const Button = p => <div>{false && <Base {...p} />}</div>;",
        ] {
            let source = format!("import {{ Button as Base }} from 'external-controls';\n{body}");
            let result = run(&[file(path, &source)], path)?;
            assert!(result.parsed && result.parse_errors.is_empty(), "{source}");
            assert!(
                result
                    .indirections
                    .iter()
                    .any(|i| i.kind == IndirectionKind::Alias),
                "{source}"
            );
        }
        Ok(())
    }

    #[test]
    fn jsx_composition_requires_a_returned_tag_and_the_imported_binding() -> Result<()> {
        let path = "button.tsx";
        for body in [
            "export function Button() { const unused = <ButtonPrimitive data-slot='x' />; return null; }",
            "export function Button() { const mirror = () => <ButtonPrimitive data-slot='x' />; return null; }",
            "export function Button(props) { return <button data-slot='x' value={ButtonPrimitive} {...props} />; }",
            "export function Button(props) { const ButtonPrimitive = local; return <ButtonPrimitive data-slot='x' {...props} />; }",
            "export function Button(props) { audit(ButtonPrimitive); return <ButtonPrimitive data-slot='x' {...props} />; }",
            "export function Dashboard() { return <ButtonPrimitive data-slot='x' />; }",
            "export function Dashboard(props) { return <ButtonPrimitive {...props} />; }",
            "export function Dashboard() { return <ButtonPrimitive aria-hidden {...unrelated} />; }",
            "export function Button(props) { return <ButtonPrimitive {...defaults} {...settings} />; }",
            "export function Button(props) { return <ButtonPrimitive data-slot='button' {...props} />; } consume(ButtonPrimitive);",
        ] {
            let source = format!(
                "import {{ Button as ButtonPrimitive }} from '@base-ui/react/button';\n{body}"
            );
            let result = run(&[file(path, &source)], path)?;
            assert!(result.parsed && result.parse_errors.is_empty());
            assert!(
                result
                    .indirections
                    .iter()
                    .any(|i| i.kind == IndirectionKind::Alias),
                "{source}"
            );
        }
        let broken = run(
            &[file(
                path,
                "import { Button as Base } from 'ui'; export function Button(p) { return <Base {...p}>; }",
            )],
            path,
        )?;
        assert!(!broken.parsed || !broken.parse_errors.is_empty());
        Ok(())
    }

    #[test]
    fn primitive_composition_cannot_mask_a_local_owner_or_reexport() -> Result<()> {
        let path = "ui/button.tsx";
        let source = r#"import { Button as ButtonPrimitive } from '@base-ui/react/button';
export function Button() { return <ButtonPrimitive data-slot="button" />; }
export { ButtonPrimitive };"#;
        let result = run(&[file(path, source)], path)?;
        assert!(result.parsed && result.parse_errors.is_empty());
        assert!(
            result
                .indirections
                .iter()
                .any(|i| i.kind == IndirectionKind::ReExport)
        );
        let local = run(
            &[
                file(path, source),
                file(
                    "tsconfig.json",
                    r#"{"compilerOptions":{"paths":{"@base-ui/react/*":["./local/*"]}}}"#,
                ),
                file("local/button.ts", "export const Button = 1;"),
            ],
            path,
        )?;
        assert!(local.parsed && local.parse_errors.is_empty());
        assert!(
            local
                .indirections
                .iter()
                .any(|i| i.kind == IndirectionKind::Alias)
        );
        Ok(())
    }

    #[test]
    fn primitive_spelling_does_not_excuse_unrelated_aliases() -> Result<()> {
        let path = "components/ui/button.tsx";
        for (import, body) in [
            (
                "Button as Wrong",
                "export function Button() { return <Wrong data-slot='button' />; }",
            ),
            (
                "Button as ButtonPrimitive",
                "export function Button(ButtonPrimitive) { return <ButtonPrimitive data-slot='button' />; }",
            ),
            (
                "Button as ButtonPrimitive",
                "export function Button() { return <div data-slot='button'>{ButtonPrimitive}</div>; }",
            ),
            (
                "Button as ButtonPrimitive",
                "export function Button() { return <ButtonPrimitive />; }",
            ),
            (
                "Button as ButtonPrimitive",
                "function Button() { return <ButtonPrimitive data-slot='button' />; }",
            ),
            (
                "Button as ButtonPrimitive",
                "export const Example = <ButtonPrimitive data-slot='button' />;",
            ),
            (
                "type Button as ButtonPrimitive",
                "export type Props = ButtonPrimitive.Props;",
            ),
        ] {
            let source = format!("import {{ {import} }} from '@base-ui/react/button';\n{body}");
            let result = run(&[file(path, &source)], path)?;
            assert!(result.parsed && result.parse_errors.is_empty());
            assert!(
                result
                    .indirections
                    .iter()
                    .any(|i| i.kind == IndirectionKind::Alias),
                "{source}"
            );
        }
        for specifier in ["./button-core", "@base-ui/reactive/button", "other", "cmdk"] {
            let source = format!(
                "import {{ Button as ButtonPrimitive }} from '{specifier}';\nexport function Button() {{ return <ButtonPrimitive data-slot='button' />; }}"
            );
            let result = run(&[file(path, &source)], path)?;
            assert!(result.parsed && result.parse_errors.is_empty());
            assert!(
                result
                    .indirections
                    .iter()
                    .any(|i| i.kind == IndirectionKind::Alias),
                "{source}"
            );
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn overlay_disk_fallback_preserves_symlink_metadata() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let target = temp.path().join("target.ts");
        let link = temp.path().join("link.ts");
        std::fs::write(&target, "export const target = 1;\n")?;
        std::os::unix::fs::symlink(&target, &link)?;
        let overlay = OverlayFs::with_files(temp.path(), &[], &[]);
        let followed = overlay.metadata(&link)?;
        let unfollowed = overlay.symlink_metadata(&link)?;
        if !followed.is_file()
            || followed.is_symlink()
            || unfollowed.is_file()
            || !unfollowed.is_symlink()
        {
            bail!(
                "unexpected link metadata: followed file={} symlink={}, no-follow file={} symlink={}",
                followed.is_file(),
                followed.is_symlink(),
                unfollowed.is_file(),
                unfollowed.is_symlink()
            );
        }
        Ok(())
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
    fn jest_default_test_match_follows_the_documented_globs() -> Result<()> {
        let selected = [
            "pkg/__tests__/InvalidHooksRule-test.ts",
            "pkg/__tests__/utils/helper.js",
            "src/a.test.ts",
            "src/a.b.spec.tsx",
            "test.mjs",
            "src/spec.cts",
            "src/a.spectest.ts",
            "src/a.testspec.tsx",
            "spectest.js",
        ];
        let skipped = [
            "src/a.ts",
            "src/__tests__/notes.md",
            "src/latest.ts",
            "src/a.test.d.rs",
            "node_modules/x/__tests__/a.js",
            "src/a.tests.ts",
        ];
        let jest = JestMatcher::defaults()?;
        for path in selected {
            if !jest.selects(path) {
                bail!("Jest's default testMatch selects {path}");
            }
        }
        for path in skipped {
            if jest.selects(path) {
                bail!("Jest's default testMatch does not select {path}");
            }
        }
        let custom = JestMatcher::new(&JestRootConfig {
            root: "packages/app".to_string(),
            test_match: Some(vec!["<rootDir>/tests/**/*.check.ts".to_string()]),
            test_regex: Vec::new(),
            roots: vec!["<rootDir>/tests".to_string()],
            test_path_ignore_patterns: Some(vec!["/fixtures/".to_string()]),
        })?;
        if !custom.selects("packages/app/tests/a.check.ts") {
            bail!("custom testMatch must select packages/app/tests/a.check.ts");
        }
        if custom.selects("packages/app/tests/fixtures/a.check.ts")
            || custom.selects("packages/app/src/a.test.ts")
        {
            bail!("custom Jest config must enforce testPathIgnorePatterns and testMatch");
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

    #[test]
    fn oxc_jest_test_fn_names_match_pinned_upstream_source() -> Result<()> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let upstream = std::fs::read_to_string(root.join("schemas/oxc-linter-jest.upstream"))?;
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_rust::LANGUAGE.into())?;
        let tree = parser.parse(&upstream, None).ok_or_else(|| {
            anyhow::anyhow!("tree-sitter-rust failed to parse oxc-linter-jest.upstream")
        })?;
        let mut expected = Vec::new();
        let mut stack = vec![tree.root_node()];
        while let Some(node) = stack.pop() {
            if node.kind() == "match_arm" {
                let text = upstream.get(node.byte_range()).unwrap_or_default();
                if (text.contains("JestGeneralFnKind::Describe")
                    || text.contains("JestGeneralFnKind::Test"))
                    && let Some(pat) = node.child_by_field_name("pattern")
                {
                    let mut pat_stack = vec![pat];
                    while let Some(p) = pat_stack.pop() {
                        if p.kind() == "string_literal" {
                            let raw = upstream.get(p.byte_range()).unwrap_or_default();
                            if let Some(s) = raw.strip_prefix('"').and_then(|r| r.strip_suffix('"'))
                            {
                                expected.push(s.to_string());
                            }
                        } else {
                            let mut c = p.walk();
                            let children: Vec<_> = p.children(&mut c).collect();
                            for child in children.into_iter().rev() {
                                pat_stack.push(child);
                            }
                        }
                    }
                }
                continue;
            }
            let mut c = node.walk();
            let children: Vec<_> = node.children(&mut c).collect();
            for child in children.into_iter().rev() {
                stack.push(child);
            }
        }
        expected.sort();
        let mut actual: Vec<String> = super::jest_test_fn_names()
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        actual.sort();
        if actual.is_empty() || actual != expected {
            bail!(
                "compiled Jest test fn names {actual:?} differ from schemas/oxc-linter-jest.upstream {expected:?}"
            );
        }
        Ok(())
    }
}
