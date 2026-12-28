use std::collections::{HashMap, HashSet};

use oxc::{
    ast::{
        AstKind,
        ast::{
            ArrowFunctionBody, BindingPattern, Declaration, ExportDefaultDeclarationKind,
            Expression, FormalParameters, JSXAttributeItem, JSXAttributeValue, JSXChild,
            JSXElement, JSXElementName, Program, Statement, VariableDeclarator,
        },
    },
    semantic::Semantic,
    span::Span,
    syntax::{module_record::ImportEntry, operator::LogicalOperator, symbol::SymbolId},
};

use super::{OXC_JEST_TEST_FNS, const_eval::eval_const_val};
use crate::facts::Import;

pub(super) fn is_test_call(callee: &Expression<'_>, semantic: &Semantic<'_>) -> bool {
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

#[derive(Clone, Copy)]
pub(super) struct ReachableJsx<'a> {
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

pub(super) fn collect_exported_reachable_jsx<'a>(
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

pub(super) fn composes_external_jsx(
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
