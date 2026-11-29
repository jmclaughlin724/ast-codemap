//! Generates Rust types from the JSON Schemas in `schemas/` with typify
//! (https://github.com/oxidecomputer/typify, `TypeSpace::add_root_schema` + `to_stream`).
//! `npm run generate` in `schemas/` refreshes those schemas from their upstream sources.

use std::{env, fs, path::Path};

use schemars::schema::RootSchema;
use serde_json::{Map, Value};
use typify::{TypeSpace, TypeSpaceSettings};

/// The package.json fields codemap reads. SchemaStore's whole schema references other files
/// (`ava.json`, `eslintrc.json`, ...) that typify cannot resolve, so only these properties and the
/// local definitions they reference are generated.
const PACKAGE_JSON_FIELDS: [&str; 7] = [
    "name",
    "packageManager",
    "scripts",
    "bin",
    "main",
    "exports",
    "workspaces",
];

fn main() {
    let out = env::var_os("OUT_DIR").expect("cargo sets OUT_DIR");
    for (schema, file) in [
        (
            "schemas/claude-code-hooks.schema.json",
            "claude_code_hooks.rs",
        ),
        (
            "schemas/claude-code-tools.schema.json",
            "claude_code_tools.rs",
        ),
    ] {
        println!("cargo::rerun-if-changed={schema}");
        let root: RootSchema =
            serde_json::from_str(&fs::read_to_string(schema).expect(schema)).expect(schema);
        write(&root, &Path::new(&out).join(file));
    }
    let schema = "schemas/schemastore-package.schema.json";
    println!("cargo::rerun-if-changed={schema}");
    let full: Value =
        serde_json::from_str(&fs::read_to_string(schema).expect(schema)).expect(schema);
    let root: RootSchema =
        serde_json::from_value(select(&full, &PACKAGE_JSON_FIELDS)).expect(schema);
    write(&root, &Path::new(&out).join("package_json.rs"));
}

fn write(root: &RootSchema, path: &Path) {
    let mut space = TypeSpace::new(&TypeSpaceSettings::default());
    space
        .add_root_schema(root.clone())
        .expect("typify accepts the schema");
    let file = syn::parse2::<syn::File>(space.to_stream().expect("typify generates the types"))
        .expect("typify emits valid Rust");
    fs::write(path, prettyplease::unparse(&file)).expect("writing generated types");
}

/// `schema` reduced to the top-level `properties` named in `fields`, with every local
/// `#/definitions/...` they reference, transitively.
fn select(schema: &Value, fields: &[&str]) -> Value {
    let properties: Map<String, Value> = fields
        .iter()
        .map(|f| ((*f).to_string(), schema["properties"][*f].clone()))
        .collect();
    let all = schema["definitions"]
        .as_object()
        .expect("SchemaStore package.json has definitions");
    let mut definitions = Map::new();
    let mut pending: Vec<Value> = properties.values().cloned().collect();
    while let Some(node) = pending.pop() {
        match node {
            Value::Object(o) => {
                if let Some(name) = o
                    .get("$ref")
                    .and_then(Value::as_str)
                    .and_then(|r| r.strip_prefix("#/definitions/"))
                    && !definitions.contains_key(name)
                {
                    definitions.insert(name.to_string(), all[name].clone());
                    pending.push(all[name].clone());
                }
                pending.extend(o.into_values());
            }
            Value::Array(a) => pending.extend(a),
            _ => {}
        }
    }
    let mut root = Map::new();
    root.insert("title".into(), schema["title"].clone());
    root.insert("type".into(), "object".into());
    root.insert("properties".into(), Value::Object(properties));
    root.insert("definitions".into(), Value::Object(definitions));
    Value::Object(root)
}
