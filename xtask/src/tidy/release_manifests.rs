use anyhow::{Context, Result, anyhow, bail};

use super::{CargoLock, VersionedManifest, crate_version};
use crate::repo_root;

#[test]
fn registry_schema_and_cargo_ownership_match_the_release() -> Result<()> {
    let root = repo_root()?;
    let version = crate_version(root)?;
    let schema: serde_json::Value = serde_json::from_slice(&std::fs::read(
        root.join("schemas/manifests/mcp-registry-server.schema.json"),
    )?)?;
    let validator = jsonschema::draft7::options()
        .should_validate_formats(true)
        .build(&schema)?;
    let server: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("server.json"))?)?;
    validator
        .validate(&server)
        .map_err(|error| anyhow!("server.json: {error}"))?;
    let name = server["name"].as_str().context("missing registry name")?;
    let token = format!("mcp-name: {name}");
    if !std::fs::read_to_string(root.join("README.md"))?
        .lines()
        .any(|line| line.trim() == token)
    {
        bail!("missing standalone registry ownership token in README.md");
    }
    let packages = server["packages"]
        .as_array()
        .context("missing registry packages")?;
    if !packages.iter().any(|p| {
        p["registryType"] == "cargo"
            && p["identifier"] == "ast-codemap"
            && p.get("registryBaseUrl")
                .is_none_or(|url| url == "https://crates.io")
    }) || packages.iter().any(|p| p["version"] != version)
    {
        bail!("server.json must identify the crates.io package and pin each package to {version}");
    }
    let icons = server["icons"]
        .as_array()
        .context("missing registry icons")?;
    let release = format!("/v{version}/");
    if icons.is_empty()
        || icons.iter().any(|icon| {
            !icon["src"].as_str().is_some_and(|src| {
                src.contains(&release) && !src.contains("/main/") && !src.contains("/master/")
            })
        })
    {
        bail!("server.json icons must pin release v{version}");
    }
    Ok(())
}

#[test]
fn plugin_manifests_and_versions_are_consistent() -> Result<()> {
    let root = repo_root()?;
    let version = crate_version(root)?;

    for required in [
        "LICENSE",
        "README.md",
        "assets/logo.svg",
        "assets/icon.png",
        "claude/ast-codemap/scripts/codemap",
        "codex/ast-codemap/scripts/codemap",
        "antigravity/ast-codemap/scripts/codemap",
        "hermes/ast-codemap/scripts/codemap",
        "skills/ast-codemap/SKILL.md",
        "antigravity/ast-codemap/plugin.json",
    ] {
        if !root.join(required).is_file() {
            bail!("missing required file {required}");
        }
    }

    for npm_file in [
        "package.json",
        "package-lock.json",
        "npm-shrinkwrap.json",
        "bun.lock",
    ] {
        let path = root.join("claude/ast-codemap").join(npm_file);
        if path.exists() {
            bail!(
                "{} would make Claude Code install npm packages into the plugin",
                path.display()
            );
        }
    }

    {
        let icon = "assets/icon.png";
        let bytes = std::fs::read(root.join(icon))?;
        if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
            bail!("{icon} must be a valid PNG");
        }
        let width = u32::from_be_bytes(bytes[16..20].try_into()?);
        let height = u32::from_be_bytes(bytes[20..24].try_into()?);
        if width != height {
            bail!("{icon} must be square ({width}x{height})");
        }
        if !(512..=2048).contains(&width) {
            bail!("{icon} dimensions {width}x{height} must be within 512..=2048");
        }
    }

    let mut versioned_manifests: Vec<String> = vec!["plugin.json".into(), "server.json".into()];
    let mut json_manifests: Vec<String> = vec![
        "mcp.json".into(),
        "glama.json".into(),
        ".claude-plugin/marketplace.json".into(),
        ".agents/plugins/marketplace.json".into(),
    ];
    for plugin_folder in [
        "claude/ast-codemap",
        "codex/ast-codemap",
        "antigravity/ast-codemap",
        "hermes/ast-codemap",
    ] {
        let mut stack = vec![root.join(plugin_folder)];
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir)? {
                let path = entry?.path();
                let rel = path
                    .strip_prefix(root)?
                    .to_string_lossy()
                    .replace('\\', "/");
                let file_name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                if path.is_dir() {
                    if matches!(file_name, "results" | "target" | "node_modules") {
                        bail!("dev or output directory must not live inside plugin folder: {rel}");
                    }
                    if file_name == "evals" && plugin_folder != "claude/ast-codemap" {
                        bail!(
                            "evals directory must not live inside non-Claude plugin folder: {rel}"
                        );
                    }
                    stack.push(path);
                    continue;
                }
                if matches!(
                    file_name,
                    "package.json"
                        | "package-lock.json"
                        | "npm-shrinkwrap.json"
                        | "bun.lock"
                        | "report.html"
                        | "aggregate-result.json"
                        | "latest.json"
                ) || file_name.contains(".cases.")
                {
                    bail!("dev or output artifact must not live inside plugin folder: {rel}");
                }
                if file_name == "plugin.json" {
                    versioned_manifests.push(rel);
                } else if file_name.ends_with(".json") {
                    json_manifests.push(rel);
                }
            }
        }
    }
    versioned_manifests.sort();
    json_manifests.sort();

    for superseded in [
        "hermes/ast-codemap/plugin.json",
        "hermes/ast-codemap/mcp.json",
    ] {
        if root.join(superseded).exists() {
            bail!("superseded Hermes portable manifest must not exist: {superseded}");
        }
    }
    let hermes_yaml = std::fs::read_to_string(root.join("hermes/ast-codemap/plugin.yaml"))
        .context("missing native hermes/ast-codemap/plugin.yaml")?;
    if !hermes_yaml.contains("manifest_version: 2")
        || !hermes_yaml.contains("api_version: 1")
        || !hermes_yaml.contains(&format!("version: \"{version}\""))
    {
        bail!(
            "hermes/ast-codemap/plugin.yaml must declare manifest_version: 2, api_version: 1, and version: \"{version}\""
        );
    }
    if !root.join("hermes/ast-codemap/__init__.py").is_file()
        || !root.join("hermes/ast-codemap/desktop/plugin.js").is_file()
    {
        bail!("hermes/ast-codemap must provide __init__.py and desktop/plugin.js");
    }
    if !json_manifests
        .iter()
        .any(|p| p == "antigravity/ast-codemap/hooks.json")
    {
        bail!("antigravity/ast-codemap/hooks.json must be discovered and JSON-checked");
    }

    for versioned in &versioned_manifests {
        let raw = std::fs::read_to_string(root.join(versioned))?;
        let val: VersionedManifest =
            serde_json::from_str(&raw).with_context(|| format!("invalid JSON in {versioned}"))?;
        if val.version != version {
            bail!(
                "{versioned} version ({}) must match Cargo.toml ({version})",
                val.version
            );
        }
    }

    for json_file in &json_manifests {
        let raw = std::fs::read_to_string(root.join(json_file))?;
        let _: serde_json::Value =
            serde_json::from_str(&raw).with_context(|| format!("invalid JSON in {json_file}"))?;
    }

    for doc in [
        "README.md",
        "marketing/tier-1-registries/agent-ecosystems.md",
        "marketing/tier-2-launch/reddit-posts.md",
    ] {
        let text = std::fs::read_to_string(root.join(doc))?;
        let pins: Vec<&str> = ["--branch v", "refs/tags/v"]
            .iter()
            .flat_map(|marker| text.split(marker).skip(1))
            .filter_map(|rest| rest.split_whitespace().next())
            .collect();
        if pins.is_empty() || pins.iter().any(|pin| *pin != version) {
            bail!("{doc} must install plugins from v{version}, found {pins:?}");
        }
    }

    let lock_raw = std::fs::read_to_string(root.join("Cargo.lock"))?;
    let lock: CargoLock = toml::from_str(&lock_raw).context("Cargo.lock must be valid TOML")?;
    let lock_ver = lock
        .package
        .iter()
        .find(|p| p.name == "ast-codemap")
        .map(|p| p.version.as_str());
    if lock_ver != Some(version.as_str()) {
        bail!("Cargo.lock ast-codemap version ({lock_ver:?}) must match Cargo.toml ({version})");
    }

    let changelog_rel = format!("docs/changelog/v{}.mdx", version.replace('.', "-"));
    let changelog_raw = std::fs::read_to_string(root.join(&changelog_rel))
        .with_context(|| format!("missing changelog {changelog_rel} for v{version}"))?;
    if !changelog_raw.contains(&format!("version: {version}")) {
        bail!("{changelog_rel} frontmatter must declare `version: {version}`");
    }
    if changelog_raw
        .lines()
        .any(|line| line.trim() == "draft: true")
    {
        bail!("{changelog_rel} must not set `draft: true` once v{version} is active");
    }
    Ok(())
}
