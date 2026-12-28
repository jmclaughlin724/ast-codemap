use std::collections::{HashMap, HashSet};

use anyhow::Result;
use oxc::{
    ast::{
        AstKind,
        ast::{
            Argument, ArrowFunctionBody, BindingPattern, CallExpression, ChainElement, Declaration,
            Expression, FormalParameters, FunctionBody, ObjectPropertyKind, Program, Statement,
            TSImportTypeQualifier, TSInterfaceDeclaration, TSModuleReference, TSType,
            TSTypeAliasDeclaration, TSTypeName, TSTypeQueryExprName, VariableDeclaration,
            VariableDeclarator,
        },
    },
    syntax::module_record::{
        ExportExportName, ExportImportName, ExportLocalName, ImportImportName, ModuleRecord,
    },
};

use super::{
    JsModuleView,
    commonjs::commonjs_reexports,
    jsx_composition::{collect_exported_reachable_jsx, composes_external_jsx},
    literal,
};
use crate::facts::{Import, Indirection, IndirectionKind};

fn single_returned_expression<'b, 'a>(body: &'b FunctionBody<'a>) -> Option<&'b Expression<'a>> {
    let [Statement::ReturnStatement(returned)] = body.statements.as_slice() else {
        return None;
    };
    returned.argument.as_ref()
}

pub(super) enum Forwarded {
    Call(String),
    Alias(String),
}

#[derive(Clone)]
pub(super) enum AliasOf<'s> {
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

pub(super) fn expression_alias<'s>(expr: &'s Expression<'_>) -> Option<AliasOf<'s>> {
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

pub(super) struct ModuleAliases<'s> {
    imports: HashMap<&'s str, (String, String)>,
    locals: HashMap<&'s str, AliasOf<'s>>,
}

impl<'s> ModuleAliases<'s> {
    pub(super) fn new(module: &'s ModuleRecord<'_>, program: &'s Program<'_>) -> ModuleAliases<'s> {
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

    pub(super) fn imported(&self, local: &str) -> Option<(String, String)> {
        self.resolve(&AliasOf::Local(local))
    }

    pub(super) fn resolve(&self, alias: &AliasOf<'_>) -> Option<(String, String)> {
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

pub(super) fn forwarded_callee_of_declaration(decl: AstKind<'_>) -> Option<Forwarded> {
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

pub(super) fn indirections(
    view: &JsModuleView<'_>,
    aliases: &ModuleAliases<'_>,
    imports: &[Import],
) -> Result<Vec<Indirection>> {
    let line_of = |offset: u32| -> Result<u32> { Ok(view.lines.line_of(usize::try_from(offset)?)) };
    let mut out = Vec::new();
    for entry in &view.module.star_export_entries {
        if let Some(request) = &entry.module_request {
            out.push(Indirection {
                kind: IndirectionKind::ReExport,
                name: "*".to_string(),
                specifier: request.name.to_string(),
                line: line_of(entry.span.start)?,
            });
        }
    }
    for entry in &view.module.indirect_export_entries {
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
    for stmt in &view.program.body {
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
    let scope = view.semantic.scoping();
    let mut exported_values = HashSet::new();
    for entry in &view.module.local_export_entries {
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
    for stmt in &view.program.body {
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
    let has_renamed_value_import = view.module.import_entries.iter().any(|entry| {
        !entry.is_type
            && matches!(
                &entry.import_name,
                ImportImportName::Name(imported) if imported.name != entry.local_name.name
            )
    });
    let reachable_jsx = if has_renamed_value_import {
        collect_exported_reachable_jsx(view.program, &exported_values, view.semantic)
    } else {
        HashMap::new()
    };
    for entry in &view.module.import_entries {
        if let ImportImportName::Name(imported) = &entry.import_name
            && imported.name != entry.local_name.name
            && !composes_external_jsx(
                entry,
                imported.name.as_str(),
                imports,
                &reachable_jsx,
                view.semantic,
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
    if view.root_require_allowed {
        commonjs_reexports(view.program, view.lines, &mut out)?;
    }
    Ok(out)
}
