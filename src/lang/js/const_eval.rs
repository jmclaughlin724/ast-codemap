use oxc::{
    ast::{AstKind, ast::Expression},
    semantic::Semantic,
    syntax::operator::{LogicalOperator, UnaryOperator},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ConstVal {
    Truthy,
    FalsyDefined,
    Nullish,
    Unknown,
}

impl ConstVal {
    pub(super) fn to_bool(self) -> Option<bool> {
        match self {
            ConstVal::Truthy => Some(true),
            ConstVal::FalsyDefined | ConstVal::Nullish => Some(false),
            ConstVal::Unknown => None,
        }
    }

    pub(super) fn is_nullish(self) -> Option<bool> {
        match self {
            ConstVal::Nullish => Some(true),
            ConstVal::Truthy | ConstVal::FalsyDefined => Some(false),
            ConstVal::Unknown => None,
        }
    }
}

pub(super) fn eval_const_val(
    expr: &Expression<'_>,
    semantic: &Semantic<'_>,
    depth: u8,
) -> ConstVal {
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

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use anyhow::Result;

    use crate::{
        facts::{Extracted, IndirectionKind},
        lang::js::{Resolvers, WorkspacePkg, extract},
    };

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
}
