use std::path::Path;

use anyhow::{Context, Result, bail};

fn is_allowed_type_query(ty: &oxc::ast::ast::TSType<'_>) -> bool {
    match ty {
        oxc::ast::ast::TSType::TSTypeQuery(_) => true,
        oxc::ast::ast::TSType::TSTypeReference(tr) => {
            if let oxc::ast::ast::TSTypeName::IdentifierReference(id) = &tr.type_name
                && matches!(id.name.as_str(), "ReturnType" | "Parameters" | "Awaited")
                && let Some(args) = &tr.type_arguments
                && let Some(first) = args.params.first()
            {
                is_allowed_type_query(first)
            } else {
                false
            }
        }
        _ => false,
    }
}

pub(super) struct JsTsAudit {
    pub(super) findings: Vec<(u32, String)>,
    pub(super) runtime_exports: Vec<(u32, String)>,
    pub(super) imported_symbols: Vec<(String, Option<String>)>,
}

pub(super) fn check_js_ts_source(
    rel: &str,
    src: &str,
    source_type: oxc::span::SourceType,
) -> Result<JsTsAudit> {
    use oxc::{
        allocator::Allocator,
        ast::{
            AstKind,
            ast::{
                Argument, AssignmentTarget, BindingPattern, Expression, ObjectPropertyKind,
                PropertyKey, SimpleAssignmentTarget, TSType, TSTypeName, VariableDeclarationKind,
            },
        },
        parser::Parser,
        semantic::SemanticBuilder,
    };

    let alloc = Allocator::default();
    let ret = Parser::new(&alloc, src, source_type)
        .with_options(oxc::parser::ParseOptions {
            build_module_record: true,
            ..Default::default()
        })
        .parse();
    if ret.fatal_error {
        bail!("oxc failed to parse {rel}");
    }
    let lines = codemap::facts::Lines::new(src);
    let mut findings: Vec<(u32, String)> = Vec::new();
    let mut runtime_exports: Vec<(u32, String)> = Vec::new();
    let mut imported_symbols: Vec<(String, Option<String>)> = Vec::new();
    for comment in &ret.program.comments {
        let line = lines.line_of(usize::try_from(comment.span.start)?);
        findings.push((
            line,
            format!("{rel}:{line}: comment disallowed (zero comment budget)"),
        ));
    }
    let module = ret
        .module_record
        .as_ref()
        .with_context(|| format!("oxc omitted the requested module record for {rel}"))?;
    for entry in &module.local_export_entries {
        if let (
            oxc::syntax::module_record::ExportExportName::Name(exported),
            oxc::syntax::module_record::ExportLocalName::Name(local),
        ) = (&entry.export_name, &entry.local_name)
            && exported.name != local.name
        {
            let line = lines.line_of(usize::try_from(entry.span.start)?);
            findings.push((
                line,
                format!(
                    "{rel}:{line}: export rename alias `{} as {}` disallowed",
                    local.name, exported.name
                ),
            ));
        }
        if !entry.is_type {
            let name = match &entry.export_name {
                oxc::syntax::module_record::ExportExportName::Name(ns) => Some(ns.name.as_str()),
                oxc::syntax::module_record::ExportExportName::Default(_) => Some("default"),
                oxc::syntax::module_record::ExportExportName::Null => None,
            };
            if let Some(name) = name {
                let line = lines.line_of(usize::try_from(entry.span.start)?);
                runtime_exports.push((line, name.to_string()));
            }
        }
    }
    for entry in &module.import_entries {
        if let oxc::syntax::module_record::ImportImportName::Name(imported) = &entry.import_name
            && imported.name != entry.local_name.name
        {
            let line = lines.line_of(usize::try_from(entry.local_name.span.start)?);
            findings.push((
                line,
                format!(
                    "{rel}:{line}: import rename alias `{} as {}` disallowed",
                    imported.name, entry.local_name.name
                ),
            ));
        }
        if !entry.is_type {
            let spec = entry.module_request.name.as_str();
            let sym = match &entry.import_name {
                oxc::syntax::module_record::ImportImportName::Name(ns) => Some(ns.name.to_string()),
                oxc::syntax::module_record::ImportImportName::Default(_) => {
                    Some("default".to_string())
                }
                oxc::syntax::module_record::ImportImportName::NamespaceObject
                | oxc::syntax::module_record::ImportImportName::Source(_) => None,
            };
            imported_symbols.push((spec.to_string(), sym));
        }
    }
    for entry in &module.indirect_export_entries {
        if entry.module_request.is_some() {
            let line = lines.line_of(usize::try_from(entry.span.start)?);
            findings.push((
                line,
                format!("{rel}:{line}: re-export `export {{ ... }} from` disallowed"),
            ));
        }
    }
    let semantic = SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&ret.program)
        .semantic;
    let mut as_const_bindings: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();
    let is_const_as_expr = |expr: &Expression<'_>| -> bool {
        let candidate = match expr {
            Expression::TSSatisfiesExpression(sat) => &sat.expression,
            other => other,
        };
        matches!(
            candidate,
            Expression::TSAsExpression(as_expr)
                if matches!(
                    &as_expr.type_annotation,
                    TSType::TSTypeReference(tr)
                        if matches!(&tr.type_name, TSTypeName::IdentifierReference(id) if id.name == "const")
                )
        )
    };
    for node in semantic.nodes().iter() {
        match node.kind() {
            AstKind::TSTypePredicate(pred) => {
                let line = lines.line_of(usize::try_from(pred.span.start)?);
                findings.push((line, format!("{rel}:{line}: restricted TSTypePredicate")));
            }
            AstKind::TSAsExpression(as_expr) => {
                let is_const = matches!(
                    &as_expr.type_annotation,
                    TSType::TSTypeReference(tr)
                        if matches!(&tr.type_name, TSTypeName::IdentifierReference(id) if id.name == "const")
                );
                if !is_const {
                    let line = lines.line_of(usize::try_from(as_expr.span.start)?);
                    findings.push((
                        line,
                        format!("{rel}:{line}: type assertion `as T` disallowed"),
                    ));
                } else {
                    let mut parent_id = semantic.nodes().parent_id(node.id());
                    if matches!(
                        semantic.nodes().kind(parent_id),
                        AstKind::TSSatisfiesExpression(_)
                    ) {
                        parent_id = semantic.nodes().parent_id(parent_id);
                    }
                    match semantic.nodes().kind(parent_id) {
                        AstKind::VariableDeclarator(decl) => {
                            let decl_parent = semantic.nodes().parent_id(parent_id);
                            if let AstKind::VariableDeclaration(var_decl) =
                                semantic.nodes().kind(decl_parent)
                            {
                                let line = lines.line_of(usize::try_from(as_expr.span.start)?);
                                if var_decl.kind != VariableDeclarationKind::Const {
                                    findings.push((
                                        line,
                                        format!(
                                            "{rel}:{line}: `as const` on mutable binding disallowed"
                                        ),
                                    ));
                                } else {
                                    let is_module_level =
                                        semantic.nodes().get_node(decl_parent).scope_id()
                                            == semantic.scoping().root_scope_id();
                                    if !is_module_level {
                                        findings.push((
                                            line,
                                            format!(
                                                "{rel}:{line}: non-module-level `as const` binding disallowed"
                                            ),
                                        ));
                                    } else if let BindingPattern::BindingIdentifier(id) = &decl.id {
                                        as_const_bindings.insert(id.name.to_string());
                                    }
                                }
                            }
                        }
                        AstKind::ReturnStatement(_) => {
                            if !matches!(&as_expr.expression, Expression::ArrayExpression(_)) {
                                let line = lines.line_of(usize::try_from(as_expr.span.start)?);
                                findings.push((
                                    line,
                                    format!(
                                        "{rel}:{line}: return `as const` is allowed only for tuple returns"
                                    ),
                                ));
                            }
                        }
                        AstKind::ArrowFunctionExpression(_) => {
                            if !matches!(&as_expr.expression, Expression::ArrayExpression(_)) {
                                let line = lines.line_of(usize::try_from(as_expr.span.start)?);
                                findings.push((
                                    line,
                                    format!(
                                        "{rel}:{line}: `as const` is allowed only on module-level lists/tables and tuple returns"
                                    ),
                                ));
                            }
                        }
                        AstKind::CallExpression(_) | AstKind::ObjectProperty(_) => {}
                        _ => {
                            let line = lines.line_of(usize::try_from(as_expr.span.start)?);
                            findings.push((
                                line,
                                format!(
                                    "{rel}:{line}: `as const` is allowed only on module-level lists/tables and tuple returns"
                                ),
                            ));
                        }
                    }
                }
            }
            AstKind::TSTypeAssertion(ta) => {
                let line = lines.line_of(usize::try_from(ta.span.start)?);
                findings.push((
                    line,
                    format!("{rel}:{line}: angle-bracket type assertion `<T>x` disallowed"),
                ));
            }
            AstKind::TSNonNullExpression(nn) => {
                let line = lines.line_of(usize::try_from(nn.span.start)?);
                findings.push((
                    line,
                    format!("{rel}:{line}: non-null assertion `!` disallowed"),
                ));
            }
            AstKind::VariableDeclarator(decl) => {
                if decl.type_annotation.is_some()
                    && let Some(init) = &decl.init
                    && is_const_as_expr(init)
                {
                    let line = lines.line_of(usize::try_from(decl.span.start)?);
                    findings.push((
                        line,
                        format!("{rel}:{line}: redundant `as const` on annotated variable"),
                    ));
                }
            }
            AstKind::ObjectProperty(prop) => {
                if is_const_as_expr(&prop.value) {
                    let line = lines.line_of(usize::try_from(prop.span.start)?);
                    findings.push((
                        line,
                        format!(
                            "{rel}:{line}: property `as const` disallowed; type the enclosing value"
                        ),
                    ));
                }
            }
            AstKind::CallExpression(call) => {
                if call.type_arguments.is_some()
                    && let Expression::StaticMemberExpression(member) = &call.callee
                    && member.property.name == "compile"
                    && let Some(Argument::ObjectExpression(obj)) = call.arguments.first()
                {
                    let is_ref_only = obj.properties.len() == 1
                        && matches!(
                            obj.properties.first(),
                            Some(ObjectPropertyKind::ObjectProperty(prop))
                                if matches!(&prop.key, PropertyKey::StaticIdentifier(id) if id.name == "$ref")
                        );
                    if !is_ref_only {
                        let line = lines.line_of(usize::try_from(call.span.start)?);
                        findings.push((
                            line,
                            format!("{rel}:{line}: inline object schema passed to compile<T>()"),
                        ));
                    }
                }
                for arg in &call.arguments {
                    let is_const_arg = match arg {
                        Argument::TSAsExpression(as_expr) => matches!(
                            &as_expr.type_annotation,
                            TSType::TSTypeReference(tr)
                                if matches!(&tr.type_name, TSTypeName::IdentifierReference(id) if id.name == "const")
                        ),
                        Argument::TSSatisfiesExpression(sat) => is_const_as_expr(&sat.expression),
                        _ => false,
                    };
                    if is_const_arg {
                        let line = lines.line_of(usize::try_from(call.span.start)?);
                        findings.push((
                            line,
                            format!("{rel}:{line}: inline `as const` in call argument"),
                        ));
                    }
                }
            }
            AstKind::TSTypeReference(tr) => {
                if let TSTypeName::IdentifierReference(id) = &tr.type_name
                    && matches!(id.name.as_str(), "ReturnType" | "Parameters" | "Awaited")
                    && let Some(args) = &tr.type_arguments
                    && let Some(first) = args.params.first()
                    && !is_allowed_type_query(first)
                {
                    let line = lines.line_of(usize::try_from(tr.span.start)?);
                    findings.push((
                        line,
                        format!(
                            "{rel}:{line}: {}<> must wrap typeof or another owner-reading type query",
                            id.name
                        ),
                    ));
                }
            }
            AstKind::RegExpLiteral(re) => {
                let line = lines.line_of(usize::try_from(re.span.start)?);
                findings.push((line, format!("{rel}:{line}: regex literal disallowed")));
            }
            _ => {}
        }
    }
    if !as_const_bindings.is_empty() {
        for node in semantic.nodes().iter() {
            match node.kind() {
                AstKind::AssignmentExpression(assign) => {
                    let mutated = match &assign.left {
                        AssignmentTarget::StaticMemberExpression(member) => match &member.object {
                            Expression::Identifier(id) => Some(id.name.as_str()),
                            _ => None,
                        },
                        AssignmentTarget::ComputedMemberExpression(member) => {
                            match &member.object {
                                Expression::Identifier(id) => Some(id.name.as_str()),
                                _ => None,
                            }
                        }
                        _ => None,
                    };
                    if let Some(name) = mutated
                        && as_const_bindings.contains(name)
                    {
                        let line = lines.line_of(usize::try_from(assign.span.start)?);
                        findings.push((
                            line,
                            format!(
                                "{rel}:{line}: mutating `as const` binding `{name}` disallowed"
                            ),
                        ));
                    }
                }
                AstKind::UpdateExpression(update) => {
                    let mutated = match &update.argument {
                        SimpleAssignmentTarget::StaticMemberExpression(member) => {
                            match &member.object {
                                Expression::Identifier(id) => Some(id.name.as_str()),
                                _ => None,
                            }
                        }
                        SimpleAssignmentTarget::ComputedMemberExpression(member) => {
                            match &member.object {
                                Expression::Identifier(id) => Some(id.name.as_str()),
                                _ => None,
                            }
                        }
                        _ => None,
                    };
                    if let Some(name) = mutated
                        && as_const_bindings.contains(name)
                    {
                        let line = lines.line_of(usize::try_from(update.span.start)?);
                        findings.push((
                            line,
                            format!(
                                "{rel}:{line}: mutating `as const` binding `{name}` disallowed"
                            ),
                        ));
                    }
                }
                AstKind::CallExpression(call) => {
                    if let Expression::StaticMemberExpression(member) = &call.callee
                        && let Expression::Identifier(id) = &member.object
                        && as_const_bindings.contains(id.name.as_str())
                        && matches!(
                            member.property.name.as_str(),
                            "push"
                                | "pop"
                                | "shift"
                                | "unshift"
                                | "splice"
                                | "sort"
                                | "reverse"
                                | "fill"
                                | "copyWithin"
                        )
                    {
                        let line = lines.line_of(usize::try_from(call.span.start)?);
                        findings.push((
                            line,
                            format!(
                                "{rel}:{line}: mutating `as const` binding `{}` via `.{}()` disallowed",
                                id.name, member.property.name
                            ),
                        ));
                    }
                }
                _ => {}
            }
        }
    }
    findings.sort_by_key(|(line, _)| *line);
    Ok(JsTsAudit {
        findings,
        runtime_exports,
        imported_symbols,
    })
}

fn astro_frontmatter(src: &str) -> Option<&str> {
    let rest = src
        .strip_prefix("---\n")
        .or_else(|| src.strip_prefix("---\r\n"))?;
    let end = rest.find("\n---")?;
    Some(&rest[..end])
}

pub(super) fn js_ts_violations(
    root: &Path,
    tracked: &[String],
    pkg_json_raw: &str,
) -> Result<Vec<String>> {
    use codemap::facts::ImportKind;
    use codemap::lang::js::{Resolvers, resolve_specifier};
    use std::collections::{BTreeMap, BTreeSet, HashMap};

    let resolvers = Resolvers::default();
    let resolver = resolvers.of(ImportKind::Static);
    let workspaces = HashMap::new();
    let mut violations = Vec::new();
    let mut exports_by_file = BTreeMap::new();
    let mut imported_by_target: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut wildcard_targets = BTreeSet::new();
    for rel in tracked {
        if rel.starts_with("docs/_generated/") {
            continue;
        }
        let abs = root.join(rel);
        if !abs.is_file() {
            continue;
        }
        let astro = rel.ends_with(".astro");
        let audit = if astro {
            let content = std::fs::read_to_string(&abs)?;
            let Some(frontmatter) = astro_frontmatter(&content) else {
                continue;
            };
            check_js_ts_source(rel, frontmatter, oxc::span::SourceType::ts())?
        } else {
            let Ok(st) = oxc::span::SourceType::from_path(&abs) else {
                continue;
            };
            check_js_ts_source(rel, &std::fs::read_to_string(&abs)?, st)?
        };
        violations.extend(audit.findings.into_iter().map(|(_, msg)| msg));
        for (specifier, symbol) in audit.imported_symbols {
            let (Some(target), false) =
                resolve_specifier(&specifier, &abs, root, resolver, &workspaces)
                    .with_context(|| format!("resolving {specifier} from {rel}"))?
            else {
                continue;
            };
            if let Some(name) = symbol {
                imported_by_target.entry(target).or_default().insert(name);
            } else {
                wildcard_targets.insert(target);
            }
        }
        if astro {
            continue;
        }
        let is_internal_lib = (rel == "schema-validation.mts"
            || rel.starts_with("components/")
            || rel.starts_with(".claude/hooks/"))
            && !rel.ends_with(".cases.mts")
            && !rel.ends_with(".client.ts")
            && !rel.ends_with("/index.mts")
            && !rel.ends_with(".generated.mts")
            && rel != ".claude/hooks/generate.mts"
            && rel != ".claude/hooks/render.mts"
            && !pkg_json_raw.contains(rel);
        if is_internal_lib && !audit.runtime_exports.is_empty() {
            exports_by_file.insert(rel.clone(), audit.runtime_exports);
        }
    }
    for (rel, exports) in exports_by_file {
        if wildcard_targets.contains(&rel) {
            continue;
        }
        let used = imported_by_target.get(&rel);
        for (line, name) in exports {
            if !used.is_some_and(|set| set.contains(&name)) {
                violations.push(format!(
                    "{rel}:{line}: unused runtime export `{name}` (not imported by any tracked TS/MTS/Astro file)"
                ));
            }
        }
    }
    Ok(violations)
}
