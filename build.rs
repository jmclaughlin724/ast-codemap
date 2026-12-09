//! Generates Rust types from the JSON Schemas in `schemas/` with typify
//! (https://github.com/oxidecomputer/typify, `TypeSpace::add_root_schema` + `to_stream`).
//! `npm run generate` in `schemas/` refreshes those schemas from their upstream sources.
//!
//! Every `schemas/<name>.schema.json` becomes `$OUT_DIR/<name with underscores>.rs`; the
//! subdirectories of `schemas/` hold schemas for other consumers and are not read here.

use std::{env, fs, path::Path};

use schemars::schema::RootSchema;
use typify::{TypeSpace, TypeSpaceSettings};

const SCHEMA_SUFFIX: &str = ".schema.json";

fn main() {
    let out = env::var_os("OUT_DIR").expect("cargo sets OUT_DIR");
    println!("cargo::rerun-if-changed=schemas/package.json");

    let mut schemas: Vec<(String, String)> = fs::read_dir("schemas")
        .expect("schemas/ is readable")
        .map(|entry| entry.expect("schemas/ entry is readable"))
        .filter(|entry| entry.path().is_file())
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let stem = name.strip_suffix(SCHEMA_SUFFIX)?;
            Some((
                format!("schemas/{name}"),
                format!("{}.rs", stem.replace('-', "_")),
            ))
        })
        .collect();
    schemas.sort();
    assert!(
        !schemas.is_empty(),
        "schemas/ holds no *{SCHEMA_SUFFIX} file"
    );

    for (schema, file) in &schemas {
        println!("cargo::rerun-if-changed={schema}");
        let root: RootSchema =
            serde_json::from_str(&fs::read_to_string(schema).expect(schema)).expect(schema);
        let mut space = TypeSpace::new(&TypeSpaceSettings::default());
        space
            .add_root_schema(root)
            .unwrap_or_else(|e| panic!("typify rejected {schema}: {e}"));
        let generated = syn::parse2::<syn::File>(
            space
                .to_stream()
                .unwrap_or_else(|e| panic!("typify failed streaming {schema}: {e}")),
        )
        .unwrap_or_else(|e| panic!("typify emitted invalid Rust for {schema}: {e}"));
        fs::write(
            Path::new(&out).join(file),
            prettyplease::unparse(&generated),
        )
        .expect("writing generated types");
    }
}
