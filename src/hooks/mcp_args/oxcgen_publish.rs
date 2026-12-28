use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    io::ErrorKind,
    path::Path,
};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::McpWriteAnalysis;

fn deserialize_required_nullable_string<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExpectedEntry {
    path: String,
    #[serde(deserialize_with = "deserialize_required_nullable_string")]
    sha256: Option<String>,
}

fn parse_optional_hash(value: serde_json::Value, error_message: &str) -> Result<Option<String>> {
    match value {
        serde_json::Value::Null => Ok(None),
        serde_json::Value::String(hex) => Ok(Some(hex)),
        _ => bail!("{error_message}"),
    }
}

fn normalize_publish_input(raw: &serde_json::Value) -> Result<Cow<'_, serde_json::Value>> {
    let raw_obj = raw
        .as_object()
        .context("oxcgen_publish requires an object")?;
    let mut has_non_object_expected = false;
    let mut has_inline_expected_hash = false;
    for (key, value) in raw_obj {
        if key == "expectedHashes" {
            bail!("invalid oxcgen_publish request: use expected, not expectedHashes");
        }
        if key == "expected" && !value.is_object() {
            has_non_object_expected = true;
        }
        if key == "artifacts" {
            for item in value
                .as_array()
                .context("oxcgen_publish requires an artifact list")?
            {
                for (field, input) in item.as_object().context("invalid oxcgen artifact")? {
                    if field == "edits"
                        && let Some(operations) = input.as_array()
                        && operations.iter().any(|op| !op.is_object())
                    {
                        bail!("oxcgen edits must be objects");
                    }
                    if field == "expectedHash" {
                        has_inline_expected_hash = true;
                    }
                }
            }
        }
    }
    if !has_non_object_expected && !has_inline_expected_hash {
        return Ok(Cow::Borrowed(raw));
    }
    let mut root_map = raw_obj.clone();
    let mut merged: BTreeMap<String, (String, Option<String>)> = BTreeMap::new();
    match root_map.remove("expected") {
        Some(serde_json::Value::Array(items)) => {
            for item in items {
                let entry = ExpectedEntry::deserialize(item).map_err(|_| {
                    anyhow::anyhow!(
                        "invalid oxcgen_publish request: expected array items must be {{ path, sha256 }}"
                    )
                })?;
                let rel = oxcgen_edits::assert_project_relative(&entry.path)
                    .map_err(anyhow::Error::msg)?;
                let norm_key = oxcgen_edits::protected_path(&rel);
                if let Some((_, prev)) = merged.get(&norm_key) {
                    if prev != &entry.sha256 {
                        bail!("Conflicting expected source state: {rel}");
                    }
                    bail!("Duplicate expected source state: {rel}");
                }
                merged.insert(norm_key, (rel, entry.sha256));
            }
        }
        Some(serde_json::Value::Object(exp_map)) => {
            for (raw_path, val) in exp_map {
                let hash = parse_optional_hash(
                    val,
                    "invalid oxcgen_publish request: check cwd, artifacts, expected hashes, fix and format",
                )?;
                let rel =
                    oxcgen_edits::assert_project_relative(&raw_path).map_err(anyhow::Error::msg)?;
                let norm_key = oxcgen_edits::protected_path(&rel);
                if let Some((_, prev)) = merged.get(&norm_key)
                    && prev != &hash
                {
                    bail!("Conflicting expected source state: {rel}");
                }
                merged.insert(norm_key, (rel, hash));
            }
        }
        Some(serde_json::Value::Null) | None if has_inline_expected_hash => {}
        _ => {
            bail!(
                "invalid oxcgen_publish request: check cwd, artifacts, expected hashes, fix and format"
            );
        }
    }
    for (key, top_val) in &mut root_map {
        if key != "artifacts" {
            continue;
        }
        let items = top_val
            .as_array_mut()
            .context("oxcgen_publish requires an artifact list")?;
        for item in items {
            let item_obj = item.as_object_mut().context("invalid oxcgen artifact")?;
            let Some(inline_val) = item_obj.remove("expectedHash") else {
                continue;
            };
            let inline_hash = parse_optional_hash(
                inline_val,
                "invalid oxcgen_publish request: expectedHash must be a SHA-256 hex string or null",
            )?;
            let raw_path = item_obj
                .iter()
                .find_map(|(k, v)| (k == "path").then(|| v.as_str()).flatten())
                .context(
                    "invalid oxcgen_publish request: artifact with expectedHash requires a string path",
                )?;
            let rel =
                oxcgen_edits::assert_project_relative(raw_path).map_err(anyhow::Error::msg)?;
            let norm_key = oxcgen_edits::protected_path(&rel);
            if let Some((_, prev)) = merged.get(&norm_key) {
                if prev != &inline_hash {
                    bail!("Conflicting expected source state: {rel}");
                }
            } else {
                merged.insert(norm_key, (rel, inline_hash));
            }
        }
    }
    let mut expected_obj = serde_json::Map::with_capacity(merged.len());
    for (_, (rel, hash)) in merged {
        let val = match hash {
            Some(hex) => serde_json::Value::String(hex),
            None => serde_json::Value::Null,
        };
        expected_obj.insert(rel, val);
    }
    root_map.insert(
        "expected".to_string(),
        serde_json::Value::Object(expected_obj),
    );
    Ok(Cow::Owned(serde_json::Value::Object(root_map)))
}

mod oxcgen_edits {
    use icu_normalizer::ComposingNormalizerBorrowed;
    use std::path::{Component, Path, PathBuf};
    use tsrs_core::tspath;
    use tsrs_vfs::osvfs;

    include!(concat!(env!("OUT_DIR"), "/oxcgen_edits.rs"));

    pub(super) fn reserved(path: &str) -> bool {
        let key = protected_path(path);
        key.split('/').any(|name| {
            INTERNAL_DIRECTORIES.contains(&name) || RESERVED_DIRECTORIES.contains(&name)
        }) || RESERVED_LAUNCHERS
            .iter()
            .any(|name| Path::new(&key).ends_with(name))
            || key.rsplit('/').next().is_some_and(|name| {
                OXCGEN_CONFIG_FILES.contains(&name)
                    || RESERVED_JS_OXCGEN_CONFIG_FILES.contains(&name)
                    || RESERVED_FILE_NAMES.contains(&name)
            })
    }
}

pub(super) fn publication(
    cwd: &str,
    raw: &serde_json::Value,
    compute_contents: bool,
) -> Result<McpWriteAnalysis> {
    use oxcgen_edits::{
        PublishArtifact, PublishParams, assert_project_relative, confined_path, is_sha256_hex,
        normalize_expected_map, protected_path,
    };

    let normalized = normalize_publish_input(raw)?;
    let args = PublishParams::deserialize(normalized.as_ref()).map_err(|_| {
        anyhow::anyhow!(
            "invalid oxcgen_publish request: check cwd, artifacts, expected hashes, fix and format"
        )
    })?;
    if args.request.artifacts.is_empty() {
        bail!("oxcgen_publish requires non-empty artifacts");
    }
    let root = Path::new(cwd).join(args.cwd.as_deref().unwrap_or(""));
    if !root.is_absolute() {
        bail!("oxcgen_publish requires an absolute working directory");
    }
    let expected = normalize_expected_map(&args.request.expected).map_err(anyhow::Error::msg)?;
    let mut seen = BTreeSet::new();
    let mut intent = McpWriteAnalysis::default();
    let mut preimages = Vec::new();
    for PublishArtifact {
        path,
        content,
        edits,
        content_hash,
    } in args.request.artifacts
    {
        let rel = assert_project_relative(&path).map_err(anyhow::Error::msg)?;
        let key = protected_path(&rel);
        if !seen.insert(key.clone()) {
            bail!("Duplicate publication path: {rel}");
        }
        let hash = expected
            .get(&key)
            .with_context(|| format!("Missing expected source state: {rel}"))?
            .as_deref();
        if hash.is_some_and(|s| !is_sha256_hex(s))
            || content_hash
                .flatten()
                .as_deref()
                .is_some_and(|s| !is_sha256_hex(s))
        {
            bail!("Invalid publication hash: {rel}");
        }
        let target = confined_path(&root, &rel, false).map_err(anyhow::Error::msg)?;
        let canonical = oxcgen_edits::canonical_best_effort(&target);
        let resolved = canonical
            .strip_prefix(root.canonicalize()?)
            .context("publication target escaped its root")?;
        if oxcgen_edits::reserved(&rel)
            || oxcgen_edits::reserved(resolved.to_str().context("non-UTF-8 publication path")?)
        {
            bail!("Reserved publication path: {rel}");
        }
        intent.targets.push(target.clone());
        let operations = match (content, edits) {
            (Some(Some(text)), None) => {
                intent.proposed_contents.push((target.clone(), text));
                None
            }
            (Some(None), None) => {
                intent.removed_paths.push(target.clone());
                None
            }
            (None, Some(operations)) if !operations.is_empty() => {
                hash.with_context(|| format!("Missing expected hash for edits: {rel}"))?;
                Some(operations)
            }
            _ => bail!("oxcgen artifact {rel} requires content or non-empty edits, not both"),
        };
        if compute_contents {
            preimages.push((target, hash, operations));
        }
    }
    if let Some(extra) = expected.keys().find(|key| !seen.contains(*key)) {
        bail!("Unexpected preimage outside publication targets: {extra}");
    }
    for (target, expected, operations) in preimages {
        let current = match std::fs::read(&target) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == ErrorKind::NotFound && expected.is_none() => continue,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                bail!("Stale source: missing target {}", target.display())
            }
            Err(err) => return Err(err).with_context(|| format!("reading {}", target.display())),
        };
        let mut digest = String::with_capacity(64);
        for byte in Sha256::digest(&current) {
            write!(digest, "{byte:02x}")?;
        }
        if Some(digest.as_str()) != expected {
            bail!("Stale source: {}", target.display());
        }
        let Some(operations) = operations else {
            continue;
        };
        let current = std::str::from_utf8(&current)
            .with_context(|| format!("reading {}", target.display()))?;
        let updated = oxcgen_edits::apply_edits(current, &operations).map_err(|_| {
            anyhow::anyhow!(
                "oxcgen edits did not match uniquely in {}",
                target.display()
            )
        })?;
        intent.proposed_contents.push((target, updated));
    }
    Ok(intent)
}
