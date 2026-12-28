use crate::support::Fixture;
use crate::support::typescript;
use anyhow::Result;
use anyhow::anyhow;
use anyhow::bail;
use codemap::generated::antigravity_hooks::AntigravityPreToolUseDecision;
use codemap::generated::antigravity_hooks::AntigravityPreToolUseOutput;
use codemap::generated::claude_code_hooks::SyncHookJsonOutputHookSpecificOutput;
use codemap::render::BoundaryViolation;
use codemap::render::Diagnostics;
use codemap::render::Impact;
use codemap::render::UnresolvedImport;

#[test]
fn reexport_impact_matches_consumed_and_exposed_names() -> Result<()> {
    for (rename, import, other) in [
        ("{ A as B }", "{ B }", "{ A }"),
        ("{ A as default }", "B", "{ A }"),
        ("*", "{ A }", "{ Z }"),
    ] {
        let f = Fixture::new()?;
        f.init()?;
        f.write("owner.ts", "export const A = 1;")?;
        f.write("first.ts", "export { A } from './owner';")?;
        f.write("second.ts", &format!("export {rename} from './first';"))?;
        f.write("user.ts", &format!("import {import} from './second';"))?;
        f.write("other.ts", &format!("import {other} from './second';"))?;
        f.write("unused.ts", "export { Z } from './first';")?;
        let impact = || f.json::<Impact>(&["impact", "owner.ts"]);
        let reached = impact()?;
        let names: Vec<_> = reached.dependents.iter().map(|d| d.path.as_str()).collect();
        assert!(names.contains(&"user.ts"), "{rename}: {names:?}");
        assert!(!names.contains(&"unused.ts"));
        if rename != "*" {
            assert!(!names.contains(&"other.ts"));
        }
        f.json::<crate::support::IndexOutput>(&["index", "--full"])?;
        assert_eq!(impact()?, reached);
    }
    Ok(())
}

#[test]
fn jsx_composition_matches_proposed_and_persisted_alias_diagnostics() -> Result<()> {
    use codemap::hooks::policy::ProposedFileArg;

    let f = Fixture::new()?;
    f.init()?;
    let path = "button.tsx";
    for (body, allowed) in [
        (
            "export function Button(p) { return p.hidden ? null : <Base data-slot='button' {...p} />; }",
            true,
        ),
        (
            "export const { name: Button } = p => <Base {...p} />;",
            false,
        ),
        (
            "export function Button({disabled, children}) { return <Base disabled={disabled}>{children}</Base>; }",
            true,
        ),
        (
            "export function Button(p) { return <Base disabled={other.disabled} />; }",
            false,
        ),
        (
            "export const Button = p => false && <Base {...p} />;",
            false,
        ),
        (
            "export const Button = p => true ? null : <Base {...p} />;",
            false,
        ),
        (
            "export function Button(p) { return null; return <Base {...p} />; }",
            false,
        ),
        (
            "export function Button(p) { if (p.hidden) return null; return <Base {...p} />; }",
            true,
        ),
    ] {
        let source = format!("import {{ Button as Base }} from 'external-controls';\n{body}");
        let request = serde_json::to_string(&[ProposedFileArg::Write {
            path: path.into(),
            content: source.clone(),
        }])?;
        let proposed = f.codemap(&["check", "--json", "--stdin-json"], &request)?;
        f.write(path, &source)?;
        let checked = f.codemap(&["check", "--json", path], "")?;
        for response in [proposed, checked] {
            let report: serde_json::Value = serde_json::from_slice(&response.stdout)?;
            assert_eq!(response.status.success(), allowed, "{source}: {report}");
            assert_eq!(report["ok"], allowed, "{source}: {report}");
            if !allowed {
                assert_eq!(report["diagnostics"][0]["code"], "codemap/alias");
            }
        }
        let report: Diagnostics = f.json(&["diagnostics"])?;
        assert!(
            report.page.coverage_complete && !report.truncated && report.parse_errors.is_empty()
        );
        assert_eq!(report.indirections.len(), usize::from(!allowed), "{source}");
        if let Some(finding) = report.indirections.first() {
            assert_eq!(finding.path, path);
            assert_eq!(finding.kind, "alias");
            assert_eq!(finding.name, "Button");
        }
    }
    Ok(())
}

#[test]
fn typescript_diagnostics_distinguish_load_time_cycles_boundaries_and_unresolved_imports()
-> Result<()> {
    let f = typescript()?;
    let d: Diagnostics = f.json(&["diagnostics"])?;
    if d.import_cycles != vec![vec!["src/a.ts".to_string(), "src/b.ts".to_string()]] {
        bail!(
            "type-only t1 <-> t2 is not a load-time cycle: {:?}",
            d.import_cycles
        );
    }
    if d.boundary_violations
        != vec![BoundaryViolation {
            rule: "ui-no-db".to_string(),
            from: "src/ui/view.ts".to_string(),
            to: "src/db/query.ts".to_string(),
            line: 1,
            chain: Vec::new(),
        }]
    {
        bail!(
            "unexpected boundary_violations: {:?}",
            d.boundary_violations
        );
    }
    if d.unresolved_imports
        != vec![UnresolvedImport {
            path: "src/ui/view.ts".to_string(),
            specifier: "./missing".to_string(),
            line: 2,
        }]
    {
        bail!("unexpected unresolved_imports: {:?}", d.unresolved_imports);
    }
    if !d.codeowners_errors.is_empty() {
        bail!("unexpected codeowners_errors: {:?}", d.codeowners_errors);
    }
    Ok(())
}

#[test]
fn nextjs_app_router_exports_and_route_props_avoid_false_duplicate_blocks() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "src/app/api/realtime/channel/route.ts",
        concat!(
            "export const dynamic = \"force-dynamic\";\n",
            "export const runtime = \"nodejs\";\n",
            "export const revalidate = 0;\n",
            "export async function GET(): Promise<Response> { return new Response(\"ok\"); }\n",
        ),
    )?;
    f.write(
        "src/app/(blank)/pages/misc/forbidden-403/page.tsx",
        concat!(
            "export const dynamic = \"force-dynamic\";\n",
            "export const metadata = { title: \"Forbidden\", robots: { index: false, follow: false } };\n",
            "export default function ForbiddenPage() { return null; }\n",
        ),
    )?;
    f.write(
        "src/app/(marketing)/blog/[slug]/page.tsx",
        concat!(
            "type Props = { readonly params: Promise<{ readonly slug: string }> };\n",
            "export const dynamicParams = false;\n",
            "export async function generateStaticParams() { return []; }\n",
            "export async function generateMetadata({ params }: Props) { return { title: (await params).slug }; }\n",
            "export default async function BlogPostPage({ params }: Props) { return (await params).slug; }\n",
        ),
    )?;
    f.write(
        "src/app/(sites)/l/[slug]/opengraph-image.tsx",
        concat!(
            "export const alt = \"Shared Property Co-Branded Financing Preview Card\";\n",
            "export const size = { width: 1200, height: 630 };\n",
            "export const contentType = \"image/png\";\n",
            "type OpenGraphProps = {\n",
            "  readonly params: Promise<{ readonly slug: string }>;\n",
            "};\n",
            "export default async function OpenGraphImage({ params }: OpenGraphProps) { return (await params).slug; }\n",
        ),
    )?;
    f.write(
        "src/lib/domain-types.ts",
        concat!(
            "export type BorrowerLoanSummary = {\n",
            "  readonly loanId: string;\n",
            "  readonly borrowerFullName: string;\n",
            "  readonly propertyStreetAddress: string;\n",
            "  readonly principalAmountCents: number;\n",
            "  readonly annualPercentageRateBps: number;\n",
            "};\n",
            "export const metadata = { schemaVersion: 1 };\n",
            "export function computeDebtRatio(debt: number, income: number): number {\n",
            "  if (income <= 0) { return 0; }\n",
            "  return Math.round((debt / income) * 10_000) / 100;\n",
            "}\n",
        ),
    )?;
    f.init()?;
    f.commit_all("Ada", "initial")?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let new_route_content = concat!(
        "export const dynamic = \"force-dynamic\";\n",
        "export const revalidate = 0;\n",
        "export const metadata = { title: \"Forbidden\", robots: { index: false, follow: false } };\n",
        "type EmbedProps = {\n",
        "  readonly params: Promise<{ readonly slug: string }>;\n",
        "  readonly searchParams: Promise<{ readonly theme?: string }>;\n",
        "};\n",
        "export async function generateMetadata({ params }: EmbedProps) { return { title: (await params).slug }; }\n",
        "export default async function EmbedPage({ params }: EmbedProps) { return (await params).slug; }\n",
    );
    let agy_pre = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "c-next-route",
            "stepIdx": 1,
            "toolCall": {
                "id": "call-next-1",
                "name": "write_file",
                "args": {
                    "Path": "src/app/(blank)/embed/l/[slug]/page.tsx",
                    "Content": new_route_content
                }
            }
        }))?,
    )?;
    let agy_pre_out: AntigravityPreToolUseOutput = serde_json::from_slice(&agy_pre.stdout)?;
    if agy_pre_out.decision != Some(AntigravityPreToolUseDecision::Allow) {
        bail!("Next.js route exports/Props must be allowed: {agy_pre_out:?}");
    }

    f.write("src/app/(blank)/embed/l/[slug]/page.tsx", new_route_content)?;
    f.write(
        "src/app/(sites)/l/[slug]/twitter-image.tsx",
        concat!(
            "export const alt = \"Shared Property Co-Branded Financing Preview Card\";\n",
            "export const size = { width: 1200, height: 630 };\n",
            "export const contentType = \"image/png\";\n",
            "type TwitterProps = { readonly params: Promise<{ readonly slug: string }> };\n",
            "export default async function TwitterImage({ params }: TwitterProps) { return (await params).slug; }\n",
        ),
    )?;
    let check = f.codemap(&["--json", "check"], "")?;
    if !check.status.success() {
        bail!(
            "codemap check falsely flagged Next.js route conventions: {}",
            String::from_utf8_lossy(&check.stdout)
        );
    }

    let dup_domain_type = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "c-next-route",
            "stepIdx": 2,
            "toolCall": {
                "id": "call-next-2",
                "name": "write_file",
                "args": {
                    "Path": "src/lib/copied-summary.ts",
                    "Content": concat!(
                        "export type CopiedLoanSummary = {\n",
                        "  readonly loanId: string;\n",
                        "  readonly borrowerFullName: string;\n",
                        "  readonly propertyStreetAddress: string;\n",
                        "  readonly principalAmountCents: number;\n",
                        "  readonly annualPercentageRateBps: number;\n",
                        "};\n",
                    )
                }
            }
        }))?,
    )?;
    let dup_type_out: AntigravityPreToolUseOutput =
        serde_json::from_slice(&dup_domain_type.stdout)?;
    if dup_type_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !dup_type_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("codemap/duplicate-body")
    {
        bail!("substantial duplicated domain type must still be denied: {dup_type_out:?}");
    }

    let dup_lib_meta = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "c-next-route",
            "stepIdx": 3,
            "toolCall": {
                "id": "call-next-3",
                "name": "write_file",
                "args": {
                    "Path": "src/lib/other-meta.ts",
                    "Content": "export const metadata = { schemaVersion: 2 };\n"
                }
            }
        }))?,
    )?;
    let dup_meta_out: AntigravityPreToolUseOutput = serde_json::from_slice(&dup_lib_meta.stdout)?;
    if dup_meta_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !dup_meta_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("codemap/duplicate-symbol")
    {
        bail!("non-route metadata export must still be denied: {dup_meta_out:?}");
    }

    let dup_route_fn = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "c-next-route",
            "stepIdx": 4,
            "toolCall": {
                "id": "call-next-4",
                "name": "write_file",
                "args": {
                    "Path": "src/app/calc/page.tsx",
                    "Content": "export function computeDebtRatio(d: number, i: number): number { return d / i; }\n"
                }
            }
        }))?,
    )?;
    let dup_fn_out: AntigravityPreToolUseOutput = serde_json::from_slice(&dup_route_fn.stdout)?;
    if dup_fn_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !dup_fn_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains("codemap/duplicate-symbol")
    {
        bail!("duplicated domain function inside page.tsx must still be denied: {dup_fn_out:?}");
    }
    Ok(())
}

#[test]
fn transitive_runtime_boundaries_catch_multi_hop_leaks_and_allow_type_only() -> Result<()> {
    let f = Fixture::new()?;
    f.write(
        "src/engines/metrics-trid-governance.ts",
        concat!(
            "export type GovernanceRule = { readonly id: string };\n",
            "export function evaluateGovernance(): string { return \"private-loan-field\"; }\n",
        ),
    )?;
    f.write(
        "src/engines/list-up-v12.ts",
        concat!(
            "import type { GovernanceRule } from \"./metrics-trid-governance\";\n",
            "export function summarizeListing(rule: GovernanceRule): string { return rule.id; }\n",
        ),
    )?;
    f.write(
        "src/components/list-up/partner-list-up-portal-panel.tsx",
        concat!(
            "import { summarizeListing } from \"../../engines/list-up-v12\";\n",
            "export function PartnerListUpPortalPanel(): string { return summarizeListing({ id: \"ok\" }); }\n",
        ),
    )?;
    f.write(
        "src/views/portal/partner-portal-view.tsx",
        concat!(
            "import { PartnerListUpPortalPanel } from \"../../components/list-up/partner-list-up-portal-panel\";\n",
            "export function PartnerPortalView(): string { return PartnerListUpPortalPanel(); }\n",
        ),
    )?;
    f.init()?;
    f.write(
        ".codemap.toml",
        concat!(
            "[[boundaries]]\n",
            "name = \"portal-isolated\"\n",
            "from = [\"src/views/portal/**\"]\n",
            "deny = [\"src/engines/metrics-trid-governance*\"]\n",
            "transitive = true\n",
            "ignore_type_only = true\n",
        ),
    )?;
    f.commit_all("Ada", "initial")?;
    let root = f.root()?;
    f.json::<serde_json::Value>(&["index"])?;

    let clean_diag: Diagnostics = f.json(&["diagnostics"])?;
    if !clean_diag.boundary_violations.is_empty() {
        bail!(
            "type-only 3-hop chain must be allowed when ignore_type_only = true: {:?}",
            clean_diag.boundary_violations
        );
    }

    let leaky_list_up = concat!(
        "import { evaluateGovernance } from \"./metrics-trid-governance\";\n",
        "export function summarizeListing(): string { return evaluateGovernance(); }\n",
    );
    let expected_chain = concat!(
        "src/views/portal/partner-portal-view.tsx -> ",
        "src/components/list-up/partner-list-up-portal-panel.tsx -> ",
        "src/engines/list-up-v12.ts -> ",
        "src/engines/metrics-trid-governance.ts",
    );

    let pre = f.codemap(
        &["hook", "--agent", "antigravity", "pre-edit"],
        &serde_json::to_string(&serde_json::json!({
            "hookEventName": "PreToolUse",
            "cwd": root,
            "conversationId": "c-trans",
            "stepIdx": 1,
            "toolCall": {
                "id": "call-trans-1",
                "name": "write_file",
                "args": {
                    "Path": "src/engines/list-up-v12.ts",
                    "Content": leaky_list_up
                }
            }
        }))?,
    )?;
    let pre_out: AntigravityPreToolUseOutput = serde_json::from_slice(&pre.stdout)?;
    if pre_out.decision != Some(AntigravityPreToolUseDecision::Deny)
        || !pre_out
            .reason
            .as_deref()
            .unwrap_or_default()
            .contains(expected_chain)
    {
        bail!("PreToolUse must deny 3-hop transitive runtime leak with full chain: {pre_out:?}");
    }

    f.write("src/engines/list-up-v12.ts", leaky_list_up)?;

    let post = f
        .claude_hook(
            "post-edit",
            &serde_json::json!({
                "session_id": "s-trans",
                "transcript_path": "/t",
                "cwd": root,
                "hook_event_name": "PostToolUse",
                "tool_name": "Write",
                "tool_input": {
                    "file_path": root.join("src/engines/list-up-v12.ts").display().to_string(),
                    "content": leaky_list_up
                },
                "tool_response": {},
                "tool_use_id": "u-trans"
            }),
        )?
        .ok_or_else(|| anyhow!("PostToolUse must report 3-hop transitive runtime leak"))?;
    assert!(post.decision.is_none() && post.reason.is_none());
    let Some(SyncHookJsonOutputHookSpecificOutput::PostToolUseHookSpecificOutput(report)) =
        post.hook_specific_output
    else {
        bail!("missing PostToolUse diagnostics");
    };
    let post_text = report.additional_context.unwrap_or_default();
    if !post_text.contains("[codemap/boundary]") || !post_text.contains(expected_chain) {
        bail!("PostToolUse missed transitive hop chain: {post_text}");
    }

    let diag: Diagnostics = f.json(&["diagnostics"])?;
    if diag.boundary_violations
        != vec![BoundaryViolation {
            rule: "portal-isolated".to_string(),
            from: "src/views/portal/partner-portal-view.tsx".to_string(),
            to: "src/engines/metrics-trid-governance.ts".to_string(),
            line: 1,
            chain: vec![
                "src/views/portal/partner-portal-view.tsx".to_string(),
                "src/components/list-up/partner-list-up-portal-panel.tsx".to_string(),
                "src/engines/list-up-v12.ts".to_string(),
                "src/engines/metrics-trid-governance.ts".to_string(),
            ],
        }]
    {
        bail!(
            "unexpected transitive diagnostics: {:?}",
            diag.boundary_violations
        );
    }

    let diag_text_out = f.codemap(&["diagnostics"], "")?;
    let diag_text = String::from_utf8(diag_text_out.stdout)?;
    if !diag_text.contains(expected_chain) {
        bail!("diagnostics text missing transitive hop chain: {diag_text}");
    }

    let check = f.codemap(&["--json", "check"], "")?;
    let check_text = String::from_utf8(check.stdout)?;
    if check.status.success()
        || !check_text.contains("codemap/boundary")
        || !check_text.contains(expected_chain)
    {
        bail!("codemap check missed transitive runtime boundary: {check_text}");
    }

    f.write(
        "src/engines/list-up-v12.ts",
        concat!(
            "import type { GovernanceRule } from \"./metrics-trid-governance\";\n",
            "export function summarizeListing(rule: GovernanceRule): string { return rule.id; }\n",
        ),
    )?;
    f.write(
        ".codemap.toml",
        concat!(
            "[[boundaries]]\n",
            "name = \"portal-all-edges\"\n",
            "from = [\"src/views/portal/**\"]\n",
            "deny = [\"src/engines/metrics-trid-governance*\"]\n",
            "transitive = true\n",
            "ignore_type_only = false\n",
        ),
    )?;
    let type_edge_diag: Diagnostics = f.json(&["diagnostics"])?;
    if type_edge_diag.boundary_violations.len() != 1
        || type_edge_diag.boundary_violations[0].rule != "portal-all-edges"
    {
        bail!(
            "transitive rule with ignore_type_only = false must catch type-only chain: {:?}",
            type_edge_diag.boundary_violations
        );
    }
    Ok(())
}
