use std::collections::{HashMap, HashSet};

use anyhow::Result;
use oxc::{
    ast::{
        AstKind,
        ast::{
            Argument, AssignmentTarget, BindingPattern, Expression, ObjectPropertyKind, Program,
            Statement,
        },
    },
    semantic::Semantic,
};

use super::literal;
use crate::facts::{Indirection, IndirectionKind, Lines};

fn is_require_expr(expr: &Expression<'_>) -> bool {
    let inner = expr.get_inner_expression();
    match inner {
        Expression::CallExpression(call) => call.is_require_call(),
        _ => inner
            .as_member_expression()
            .is_some_and(|member| is_require_expr(member.object())),
    }
}

pub(super) fn collect_require_bindings(
    program: &Program<'_>,
    root_require_allowed: bool,
) -> HashSet<String> {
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

pub(super) fn has_create_require_binding(program: &Program<'_>) -> bool {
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

pub(super) fn collect_commonjs_exports(semantic: &Semantic<'_>, exported: &mut HashSet<String>) {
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

pub(super) fn commonjs_reexports(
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
