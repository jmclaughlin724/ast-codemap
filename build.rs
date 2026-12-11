//! Generates Rust types from the JSON Schemas in `schemas/` with typify
//! (https://github.com/oxidecomputer/typify, `TypeSpace::add_root_schema` + `to_stream`).
//! `npm run generate` in `schemas/` refreshes those schemas from their upstream sources.
//!
//! Every `schemas/<name>.schema.json` becomes `$OUT_DIR/<name with underscores>.rs`; the
//! subdirectories of `schemas/` hold schemas for other consumers and are not read here.
//!
//! A failure is reported with `cargo::error`, which Cargo displays after the script ends and
//! which fails the build (Cargo book, "Build Scripts", `cargo::error=MESSAGE`).

use std::{env, ffi::OsString, fs, path::Path};

use schemars::schema::RootSchema;
use typify::{TypeSpace, TypeSpaceSettings};

const SCHEMA_SUFFIX: &str = ".schema.json";

fn main() {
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
    Ok(())
}

/// Each `schemas/*.schema.json` with the name of the Rust file its types go to, sorted.
fn schema_files() -> Result<Vec<(String, String)>, String> {
    let mut schemas = Vec::new();
    for entry in fs::read_dir("schemas").map_err(|e| format!("reading schemas/: {e}"))? {
        let entry = entry.map_err(|e| format!("reading an entry of schemas/: {e}"))?;
        if !entry.path().is_file() {
            continue;
        }
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if let Some(stem) = name.strip_suffix(SCHEMA_SUFFIX) {
            schemas.push((
                format!("schemas/{name}"),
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
