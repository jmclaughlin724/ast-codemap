use std::{env, ffi::OsString, fs, path::Path};

use schemars::schema::RootSchema;
use typify::{TypeSpace, TypeSpaceSettings};

const SCHEMA_SUFFIX: &str = ".schema.json";
const OXC_JEST_UPSTREAM: &str = "schemas/oxc-linter-jest.upstream";

const MANIFEST_HOOK_SCHEMAS: [&str; 3] = [
    "antigravity-hooks-manifest.schema.json",
    "claude-plugin-hooks.schema.json",
    "codex-plugin-hooks.schema.json",
];

fn main() {
    println!("cargo::rerun-if-changed=schemas");
    println!("cargo::rerun-if-changed=schemas/package.json");
    if let Err(message) = generate() {
        for line in message.lines() {
            println!("cargo::error={line}");
        }
    }
}

fn generate() -> Result<(), String> {
    let out = env::var_os("OUT_DIR").ok_or("Cargo did not set OUT_DIR")?;
    let schemas = schema_files()?;
    for (schema, file) in &schemas {
        println!("cargo::rerun-if-changed={schema}");
        write_types(schema, &out, file)?;
    }
    println!("cargo::rerun-if-changed={OXC_JEST_UPSTREAM}");
    write_oxc_jest_test_fns(OXC_JEST_UPSTREAM, &out)?;
    write_oxcgen_edits(&out)
}

fn write_oxcgen_edits(out: &OsString) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;

    let source = "schemas/oxcgen-patch.upstream";
    println!("cargo::rerun-if-changed={source}");
    println!("cargo::rerun-if-changed=package.json");
    let manifest: serde_json::Value = serde_json::from_str(include_str!("package.json"))
        .map_err(|e| format!("parsing package.json: {e}"))?;
    let version = manifest["devDependencies"]["oxcgen"]
        .as_str()
        .ok_or("missing devDependencies.oxcgen")?;
    let input = fs::read_to_string(source).map_err(|e| format!("reading {source}: {e}"))?;
    let (header, text) = input.split_once('\n').ok_or("missing oxcgen provenance")?;
    let fields = header.split(' ').collect::<Vec<_>>();
    let [snapshot, revision, expected] = fields.as_slice() else {
        return Err("invalid oxcgen patch provenance".into());
    };
    let mut digest = String::with_capacity(64);
    for byte in Sha256::digest(text.as_bytes()) {
        write!(digest, "{byte:02x}").map_err(|e| e.to_string())?;
    }
    if *snapshot != version
        || digest != *expected
        || revision.len() != 40
        || !revision.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(format!(
            "oxcgen {version} patch source drift: {source} must match the pinned upstream revision and SHA-256"
        ));
    }
    let mut file = syn::parse_file(text).map_err(|e| format!("parsing {source}: {e}"))?;
    file.items.retain(|item| match item {
        syn::Item::Struct(s) => s.ident != "V4aHunk",
        syn::Item::Enum(e) => e.ident != "PatchOperation",
        syn::Item::Fn(f) => !matches!(
            f.sig.ident.to_string().as_str(),
            "fuzzy_find_and_replace" | "canonical_string" | "project_path" | "confined_entry"
        ),
        _ => true,
    });
    let target = Path::new(out).join("oxcgen_edits.rs");
    fs::write(&target, prettyplease::unparse(&file))
        .map_err(|e| format!("writing {}: {e}", target.display()))
}

fn schema_files() -> Result<Vec<(String, String)>, String> {
    let mut schemas = Vec::new();
    for entry in fs::read_dir("schemas").map_err(|e| format!("reading schemas/: {e}"))? {
        let entry = entry.map_err(|e| format!("reading an entry of schemas/: {e}"))?;
        if !entry.path().is_file() {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|name| format!("non-UTF-8 schema name: {name:?}"))?;
        if let Some(stem) = name.strip_suffix(SCHEMA_SUFFIX) {
            schemas.push((
                format!("schemas/{name}"),
                format!("{}.rs", stem.replace('-', "_")),
            ));
        }
    }
    for name in MANIFEST_HOOK_SCHEMAS {
        if let Some(stem) = name.strip_suffix(SCHEMA_SUFFIX) {
            schemas.push((
                format!("schemas/manifests/{name}"),
                format!("{}.rs", stem.replace('-', "_")),
            ));
        }
    }
    schemas.sort();
    if schemas.is_empty() {
        return Err(format!("schemas/ holds no *{SCHEMA_SUFFIX} file"));
    }
    Ok(schemas)
}

fn write_types(schema: &str, out: &OsString, file: &str) -> Result<(), String> {
    let text = fs::read_to_string(schema).map_err(|e| format!("reading {schema}: {e}"))?;
    let root: RootSchema =
        serde_json::from_str(&text).map_err(|e| format!("parsing {schema}: {e}"))?;
    let mut space = TypeSpace::new(&TypeSpaceSettings::default());
    space
        .add_root_schema(root)
        .map_err(|e| format!("typify rejected {schema}: {e}"))?;
    let stream = space
        .to_stream()
        .map_err(|e| format!("typify failed streaming {schema}: {e}"))?;
    let generated = syn::parse2::<syn::File>(stream)
        .map_err(|e| format!("typify emitted invalid Rust for {schema}: {e}"))?;
    let target = Path::new(out).join(file);
    fs::write(&target, prettyplease::unparse(&generated))
        .map_err(|e| format!("writing {}: {e}", target.display()))
}

fn write_oxc_jest_test_fns(source_path: &str, out: &OsString) -> Result<(), String> {
    let text =
        fs::read_to_string(source_path).map_err(|e| format!("reading {source_path}: {e}"))?;
    let parsed =
        syn::parse_file(&text).map_err(|e| format!("parsing {source_path} with syn: {e}"))?;
    let mut describe_names = Vec::new();
    let mut test_names = Vec::new();
    let mut found_from = false;
    for item in &parsed.items {
        let syn::Item::Impl(imp) = item else {
            continue;
        };
        let syn::Type::Path(ty) = imp.self_ty.as_ref() else {
            continue;
        };
        if !ty
            .path
            .segments
            .last()
            .is_some_and(|seg| seg.ident == "JestFnKind")
        {
            continue;
        }
        for impl_item in &imp.items {
            let syn::ImplItem::Fn(func) = impl_item else {
                continue;
            };
            if func.sig.ident != "from" {
                continue;
            }
            found_from = true;
            for stmt in &func.block.stmts {
                let syn::Stmt::Expr(syn::Expr::Match(expr_match), _) = stmt else {
                    continue;
                };
                for arm in &expr_match.arms {
                    match jest_general_kind(&arm.body) {
                        Some("Describe") => collect_pat_strings(&arm.pat, &mut describe_names),
                        Some("Test") => collect_pat_strings(&arm.pat, &mut test_names),
                        _ => {}
                    }
                }
            }
        }
    }
    if !found_from {
        return Err(format!(
            "{source_path} has no `impl JestFnKind {{ fn from }}`"
        ));
    }
    if describe_names.is_empty() || test_names.is_empty() {
        return Err(format!(
            "{source_path} JestFnKind::from yielded incomplete names (describe={describe_names:?}, test={test_names:?})"
        ));
    }
    let mut all = Vec::with_capacity(describe_names.len() + test_names.len());
    all.extend(describe_names);
    all.extend(test_names);
    let rendered = all
        .iter()
        .map(|s| format!("{s:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    let code = format!("const OXC_JEST_TEST_FNS: &[&str] = &[{rendered}];\n");
    let generated = syn::parse_file(&code)
        .map_err(|e| format!("parsing generated oxc_jest_test_fns.rs: {e}"))?;
    let target = Path::new(out).join("oxc_jest_test_fns.rs");
    fs::write(&target, prettyplease::unparse(&generated))
        .map_err(|e| format!("writing {}: {e}", target.display()))
}

fn jest_general_kind(expr: &syn::Expr) -> Option<&'static str> {
    let inner = match expr {
        syn::Expr::Block(block) if block.block.stmts.len() == 1 => {
            match block.block.stmts.first()? {
                syn::Stmt::Expr(e, None) => e,
                _ => return None,
            }
        }
        other => other,
    };
    let syn::Expr::Call(call) = inner else {
        return None;
    };
    let syn::Expr::Path(func_path) = call.func.as_ref() else {
        return None;
    };
    let func_segs: Vec<String> = func_path
        .path
        .segments
        .iter()
        .map(|s| s.ident.to_string())
        .collect();
    if func_segs != ["Self", "General"] && func_segs != ["JestFnKind", "General"] {
        return None;
    }
    if call.args.len() != 1 {
        return None;
    }
    let syn::Expr::Path(arg_path) = call.args.first()? else {
        return None;
    };
    let arg_segs: Vec<String> = arg_path
        .path
        .segments
        .iter()
        .map(|s| s.ident.to_string())
        .collect();
    match arg_segs.as_slice() {
        [owner, variant] if owner == "JestGeneralFnKind" => match variant.as_str() {
            "Describe" => Some("Describe"),
            "Test" => Some("Test"),
            _ => None,
        },
        _ => None,
    }
}

fn collect_pat_strings(pat: &syn::Pat, out: &mut Vec<String>) {
    match pat {
        syn::Pat::Lit(lit) => {
            if let syn::Lit::Str(s) = &lit.lit {
                out.push(s.value());
            }
        }
        syn::Pat::Or(or) => {
            for case in &or.cases {
                collect_pat_strings(case, out);
            }
        }
        _ => {}
    }
}
