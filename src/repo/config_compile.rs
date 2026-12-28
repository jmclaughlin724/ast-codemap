use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use schemars::Schema;

use super::{
    CONFIG_FILE, CompiledBoundaryRule, Config, Coupling, HistoryConfig, LOCAL_CONFIG_FILE,
    MissingConfig, PageRankConfig, SessionStartConfig,
};
use crate::facts::SymbolKind;

#[derive(Debug)]
pub(super) struct CompiledBoundary {
    name: String,
    from: GlobSet,
    deny: GlobSet,
    transitive: bool,
    ignore_type_only: bool,
}

#[derive(Debug)]
pub(super) struct CompiledSingleOwner {
    name: String,
    paths: GlobSet,
    owner: GlobSet,
    owner_pattern: String,
    kinds: Vec<SymbolKind>,
}

pub(super) fn nullable_to_any_of(schema: &mut Schema) {
    let Some(types) = schema.remove("type").and_then(|value| match value {
        serde_json::Value::Array(types)
            if types.len() > 1 && types.iter().any(|item| item == "null") =>
        {
            Some(types)
        }
        other => {
            schema.insert("type".to_string(), other);
            None
        }
    }) else {
        return;
    };
    let non_null: Vec<serde_json::Value> = types.into_iter().filter(|t| t != "null").collect();
    if non_null.is_empty() {
        schema.insert(
            "type".to_string(),
            serde_json::Value::String("null".to_string()),
        );
        return;
    }
    let mut branch = serde_json::Map::new();
    if non_null.len() == 1 {
        if let Some(single) = non_null.into_iter().next() {
            branch.insert("type".to_string(), single);
        }
    } else {
        branch.insert("type".to_string(), serde_json::Value::Array(non_null));
    }
    if let Some(obj) = schema.as_object_mut() {
        for key in [
            "minimum",
            "maximum",
            "exclusiveMinimum",
            "exclusiveMaximum",
            "format",
            "items",
            "properties",
            "required",
            "additionalProperties",
            "minLength",
            "maxLength",
            "pattern",
            "minItems",
            "maxItems",
        ] {
            if let Some(val) = obj.remove(key) {
                branch.insert(key.to_string(), val);
            }
        }
    }
    let mut null_branch = serde_json::Map::new();
    null_branch.insert(
        "type".to_string(),
        serde_json::Value::String("null".to_string()),
    );
    schema.insert(
        "anyOf".to_string(),
        serde_json::Value::Array(vec![
            serde_json::Value::Object(branch),
            serde_json::Value::Object(null_branch),
        ]),
    );
}

fn globset(patterns: &[String]) -> Result<GlobSet> {
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        b.add(
            GlobBuilder::new(p)
                .literal_separator(true)
                .build()
                .with_context(|| format!("invalid glob {p:?} in .codemap.toml"))?,
        );
    }
    Ok(b.build()?)
}

impl Config {
    pub fn recommended() -> Config {
        Config {
            exclude: Vec::new(),
            source_path: PathBuf::new(),
            source_digest: None,
            boundaries: Vec::new(),
            single_owner: Vec::new(),
            coupling: Coupling::default(),
            history: HistoryConfig::default(),
            session_start: SessionStartConfig::default(),
            pagerank: PageRankConfig::default(),
            compiled: Vec::new(),
            compiled_single_owner: Vec::new(),
            excluded_authors: None,
        }
    }

    pub fn find_path(root: &Path) -> Result<Option<PathBuf>> {
        for name in [CONFIG_FILE, LOCAL_CONFIG_FILE] {
            let path = root.join(name);
            match path.symlink_metadata() {
                Ok(_) => return Ok(Some(path)),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(error).with_context(|| format!("inspecting {}", path.display()));
                }
            }
        }
        Ok(None)
    }

    pub(crate) fn verify_source(&self, root: &Path) -> Result<()> {
        let Some(expected) = self.source_digest else {
            return Ok(());
        };
        if Self::find_path(root)?.as_ref() != Some(&self.source_path)
            || blake3::hash(
                &fs::read(&self.source_path)
                    .with_context(|| format!("reading {}", self.source_path.display()))?,
            ) != expected
        {
            bail!("repository configuration changed during index preparation; retry sync");
        }
        Ok(())
    }

    pub fn load(root: &Path) -> Result<Config> {
        let path = Self::find_path(root)?.ok_or_else(|| MissingConfig {
            path: root.join(CONFIG_FILE),
        })?;
        let text =
            fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        Config::parse(&path, &text)
            .with_context(|| format!("invalid configuration at {}", path.display()))
    }

    pub fn parse(path: &Path, text: &str) -> Result<Config> {
        let mut config: Config =
            toml::from_str(text).with_context(|| format!("parsing {}", path.display()))?;
        config.source_path = path.to_path_buf();
        config.source_digest = Some(blake3::hash(text.as_bytes()));
        if config.coupling.min_coupling > 100 {
            bail!(
                "{}: coupling.min_coupling must be <= 100, got {}",
                path.display(),
                config.coupling.min_coupling
            );
        }
        if config.coupling.max_coupling > 100 {
            bail!(
                "{}: coupling.max_coupling must be <= 100, got {}",
                path.display(),
                config.coupling.max_coupling
            );
        }
        if config.coupling.min_coupling > config.coupling.max_coupling {
            bail!(
                "{}: coupling.min_coupling ({}) must be <= coupling.max_coupling ({})",
                path.display(),
                config.coupling.min_coupling,
                config.coupling.max_coupling
            );
        }
        if !config.pagerank.alpha.is_finite()
            || config.pagerank.alpha <= 0.0
            || config.pagerank.alpha >= 1.0
        {
            bail!(
                "{}: pagerank.alpha must be strictly between 0 and 1, got {}",
                path.display(),
                config.pagerank.alpha
            );
        }
        if config.pagerank.max_iter == 0 {
            bail!("{}: pagerank.max_iter must be >= 1", path.display());
        }
        if !config.pagerank.tol.is_finite() || config.pagerank.tol <= 0.0 {
            bail!(
                "{}: pagerank.tol must be a finite number > 0, got {}",
                path.display(),
                config.pagerank.tol
            );
        }
        config.compiled = config
            .boundaries
            .iter()
            .map(|r| {
                Ok(CompiledBoundary {
                    name: r.name.clone(),
                    from: globset(&r.from)?,
                    deny: globset(&r.deny)?,
                    transitive: r.transitive,
                    ignore_type_only: r.ignore_type_only,
                })
            })
            .collect::<Result<_>>()?;
        config.compiled_single_owner = config
            .single_owner
            .iter()
            .map(|r| {
                if r.owner.trim().is_empty() {
                    bail!(
                        "{}: single_owner.{}.owner must not be empty",
                        path.display(),
                        r.name
                    );
                }
                Ok(CompiledSingleOwner {
                    name: r.name.clone(),
                    paths: globset(&r.paths)?,
                    owner: globset(std::slice::from_ref(&r.owner))?,
                    owner_pattern: r.owner.clone(),
                    kinds: r.kinds.clone(),
                })
            })
            .collect::<Result<_>>()?;
        if !config.history.exclude_authors.is_empty() {
            config.excluded_authors = Some(globset(&config.history.exclude_authors)?);
        }
        Ok(config)
    }

    pub fn has_transitive_boundaries(&self) -> bool {
        self.compiled.iter().any(|r| r.transitive)
    }

    pub fn transitive_boundaries(&self) -> impl Iterator<Item = CompiledBoundaryRule<'_>> {
        self.compiled
            .iter()
            .filter(|r| r.transitive)
            .map(|r| CompiledBoundaryRule {
                name: r.name.as_str(),
                from: &r.from,
                deny: &r.deny,
                ignore_type_only: r.ignore_type_only,
            })
    }

    pub fn violated_rules(&self, from: &str, to: &str, type_only: bool) -> Vec<&str> {
        self.compiled
            .iter()
            .filter(|r| {
                (!type_only || !r.ignore_type_only) && r.from.is_match(from) && r.deny.is_match(to)
            })
            .map(|r| r.name.as_str())
            .collect()
    }

    pub fn violated_single_owner_rules(&self, path: &str, kind: SymbolKind) -> Vec<(&str, &str)> {
        self.compiled_single_owner
            .iter()
            .filter(|r| {
                r.paths.is_match(path)
                    && !r.owner.is_match(path)
                    && (r.kinds.is_empty() || r.kinds.contains(&kind))
            })
            .map(|r| (r.name.as_str(), r.owner_pattern.as_str()))
            .collect()
    }

    pub fn author_excluded(&self, identity: &str) -> bool {
        self.excluded_authors
            .as_ref()
            .is_some_and(|g| g.is_match(identity))
    }
}

#[cfg(test)]
mod tests {
    use std::{io::ErrorKind, path::Path};

    use anyhow::{Context, Result, bail};

    use crate::repo::{BoundaryRule, CONFIG_FILE, Config, Coupling, config_schema_json};

    #[test]
    fn config_rejects_unknown_keys_and_defaults_omitted_keys() -> Result<()> {
        let Err(err) = toml::from_str::<Config>("hub = 3") else {
            bail!("expected unknown key error");
        };
        if !err.to_string().contains("unknown field") {
            bail!("unexpected error: {err}");
        }
        let recommended = toml::to_string(&Config::recommended())?;
        let without_pagerank = recommended.replace("[pagerank]", "[unused]");
        let Err(err) = toml::from_str::<Config>(&without_pagerank) else {
            bail!("expected unknown section error");
        };
        if !err.to_string().contains("unknown field `unused`") {
            bail!("unexpected error: {err}");
        }
        let partial: Config = toml::from_str("")?;
        if partial.coupling != Coupling::default() {
            bail!("unexpected coupling default");
        }
        if partial.history.max_commits != 10_000 {
            bail!("unexpected max_commits: {}", partial.history.max_commits);
        }
        if partial.session_start.hubs != 10 {
            bail!("unexpected hubs: {}", partial.session_start.hubs);
        }
        if (partial.pagerank.alpha - 0.85).abs() >= 1e-12 {
            bail!("unexpected alpha: {}", partial.pagerank.alpha);
        }
        Ok(())
    }

    #[test]
    fn boundary_globs_do_not_cross_directories_with_single_star() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut config = Config::recommended();
        config.boundaries.push(BoundaryRule {
            name: "ui-no-db".into(),
            from: vec!["src/ui/*".into()],
            deny: vec!["src/db/**".into()],
            transitive: false,
            ignore_type_only: false,
        });
        std::fs::write(dir.path().join(CONFIG_FILE), toml::to_string(&config)?)?;
        let c = Config::load(dir.path())?;
        if c.violated_rules("src/ui/card.ts", "src/db/client.ts", false) != vec!["ui-no-db"] {
            bail!("expected ui-no-db violation");
        }
        if !c
            .violated_rules("src/ui/nested/card.ts", "src/db/client.ts", false)
            .is_empty()
        {
            bail!("single star should not cross directories");
        }
        if !c
            .violated_rules("src/ui/card.ts", "src/api/client.ts", false)
            .is_empty()
        {
            bail!("unexpected violation on api import");
        }
        Ok(())
    }

    #[test]
    fn boundary_rule_supports_transitive_and_ignore_type_only_flags() -> Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(
            dir.path().join(CONFIG_FILE),
            concat!(
                "[[boundaries]]\n",
                "name = \"portal-runtime\"\n",
                "from = [\"src/views/portal/**\"]\n",
                "deny = [\"src/engines/metrics*\"]\n",
                "transitive = true\n",
                "ignore_type_only = true\n\n",
                "[[boundaries]]\n",
                "name = \"portal-all\"\n",
                "from = [\"src/views/portal/**\"]\n",
                "deny = [\"src/engines/metrics*\"]\n",
            ),
        )?;
        let c = Config::load(dir.path())?;
        if !c.has_transitive_boundaries() {
            bail!("expected transitive boundary flag");
        }
        if c.violated_rules("src/views/portal/p.tsx", "src/engines/metrics.ts", true)
            != vec!["portal-all"]
        {
            bail!("ignore_type_only rule should skip type-only imports");
        }
        if c.violated_rules("src/views/portal/p.tsx", "src/engines/metrics.ts", false)
            != vec!["portal-runtime", "portal-all"]
        {
            bail!("runtime import should trigger both rules");
        }
        Ok(())
    }

    #[test]
    fn config_rejects_out_of_range_numeric_bounds() -> Result<()> {
        let invalid_cases = [
            "[pagerank]\nalpha = 0.0\n",
            "[pagerank]\nalpha = 1.0\n",
            "[pagerank]\nalpha = -0.5\n",
            "[pagerank]\nalpha = 1.5\n",
            "[pagerank]\nalpha = nan\n",
            "[pagerank]\nalpha = inf\n",
            "[pagerank]\nmax_iter = 0\n",
            "[pagerank]\ntol = 0.0\n",
            "[pagerank]\ntol = -1e-6\n",
            "[pagerank]\ntol = nan\n",
            "[coupling]\nmin_coupling = 101\n",
            "[coupling]\nmax_coupling = 101\n",
            "[coupling]\nmin_coupling = 80\nmax_coupling = 50\n",
        ];
        for raw in invalid_cases {
            let dir = tempfile::tempdir()?;
            std::fs::write(dir.path().join(CONFIG_FILE), raw)?;
            if Config::load(dir.path()).is_ok() {
                bail!("expected Config::load to reject:\n{raw}");
            }
        }
        Ok(())
    }

    #[test]
    fn docs_config_schema_is_current() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/_generated/config.schema.json");
        let expected = format!("{}\n", config_schema_json()?);
        let on_disk = match std::fs::read_to_string(&path) {
            Ok(text) => Some(text),
            Err(err) if err.kind() == ErrorKind::NotFound => None,
            Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
        };
        let matches = match on_disk.as_deref() {
            Some(disk) => {
                let a: serde_json::Value = serde_json::from_str(disk)?;
                let b: serde_json::Value = serde_json::from_str(&expected)?;
                a == b
            }
            None => false,
        };
        if !matches {
            if std::env::var_os("CODEMAP_UPDATE_DOCS").is_some() {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&path, expected)?;
            } else {
                bail!(
                    "stale config schema {} (rerun with CODEMAP_UPDATE_DOCS=1)",
                    path.display()
                );
            }
        }
        Ok(())
    }
}
