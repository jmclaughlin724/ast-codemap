use std::{fs, path::Path};

use anyhow::{Context, Result, bail};
use data_encoding::HEXLOWER;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use xtask::repo_root;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HermesSource {
    revision: String,
    imports_sha256: String,
    schemas_sha256: String,
}

impl HermesSource {
    fn read(root: &Path) -> Result<Self> {
        let schemas = root.join("schemas");
        let pin: Self = serde_json::from_slice(&fs::read(schemas.join("hermes-source.json"))?)?;
        if HEXLOWER.decode(pin.revision.as_bytes())?.len() != 20 {
            bail!("Hermes source must pin a full lowercase Git revision");
        }
        if HEXLOWER.decode(pin.imports_sha256.as_bytes())?.len() != 32 {
            bail!("Hermes imports must have a SHA-256 digest");
        }
        let mut hash = pin.revision_hash();
        for path in [
            "hermes-hooks.schema.json",
            "manifests/hermes-usage.schema.json",
        ] {
            hash.update(Sha256::digest(fs::read(schemas.join(path))?));
        }
        if HEXLOWER.encode(&hash.finalize()) != pin.schemas_sha256 {
            bail!(
                "Hermes schemas do not match the reviewed pair for {}",
                pin.revision
            );
        }
        Ok(pin)
    }

    fn revision_hash(&self) -> Sha256 {
        Sha256::new()
            .chain_update(self.revision.as_bytes())
            .chain_update([0])
    }

    fn verify_imports(&self, root: &Path) -> Result<()> {
        if !fs::symlink_metadata(root)?.is_dir() {
            bail!("expected a regular Hermes import directory");
        }
        let mut files = Vec::new();
        collect_files(root, root, &mut files)?;
        files.sort_unstable();
        let mut tree = Sha256::new();
        for relative in files {
            tree.update(relative.as_bytes());
            tree.update([0]);
            tree.update(Sha256::digest(fs::read(root.join(relative))?));
        }
        let digest = self
            .revision_hash()
            .chain_update(tree.finalize())
            .finalize();
        if HEXLOWER.encode(&digest) != self.imports_sha256 {
            bail!("Hermes imports SHA-256 mismatch for {}", self.revision);
        }
        Ok(())
    }
}

fn collect_files(root: &Path, dir: &Path, files: &mut Vec<String>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let kind = entry.file_type()?;
        if dir == root
            && (!kind.is_dir()
                || (entry.file_name() != "agent" && entry.file_name() != "hermes_cli"))
        {
            bail!("unexpected Hermes package: {}", path.display());
        }
        if kind.is_dir() {
            collect_files(root, &path, files)?;
        } else if kind.is_file() {
            files.push(
                path.strip_prefix(root)?
                    .to_str()
                    .context("non-UTF-8 Hermes path")?
                    .to_owned(),
            );
        } else {
            bail!("invalid Hermes import entry: {}", path.display());
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let root = repo_root()?;
    let pin = HermesSource::read(root)?;
    match std::env::args_os().skip(1).collect::<Vec<_>>().as_slice() {
        [] => {}
        [arg] if arg == "--print-revision" => {
            println!("{}", pin.revision);
            return Ok(());
        }
        _ => bail!("usage: hermes-imports [--print-revision]"),
    }
    pin.verify_imports(&root.join("target/python/hermes-imports"))
        .context("cannot use target/python/hermes-imports; see ADR-0003 for the pinned inputs")?;
    println!("Verified Hermes schemas and imports at {}", pin.revision);
    Ok(())
}

#[test]
fn reviewed_schemas_share_the_hermes_revision() -> Result<()> {
    let root = repo_root()?;
    let pin = HermesSource::read(root)?;
    let fixture = tempfile::tempdir()?;
    let schemas = fixture.path().join("schemas");
    fs::create_dir_all(schemas.join("manifests"))?;
    for file in [
        "hermes-source.json",
        "hermes-hooks.schema.json",
        "manifests/hermes-usage.schema.json",
    ] {
        fs::copy(root.join("schemas").join(file), schemas.join(file))?;
    }
    let source = schemas.join("hermes-source.json");
    let original = fs::read_to_string(&source)?;
    for invalid in [
        original.replace(&pin.revision, "main"),
        original.replace(&pin.imports_sha256, "not-a-digest"),
    ] {
        fs::write(&source, invalid)?;
        if HermesSource::read(fixture.path()).is_ok() {
            bail!("accepted invalid Hermes source metadata");
        }
    }
    fs::write(&source, original)?;
    HermesSource::read(fixture.path())?;
    fs::write(schemas.join("hermes-hooks.schema.json"), "{}")?;
    if HermesSource::read(fixture.path()).is_ok() {
        bail!("accepted a different hook contract for the pinned revision");
    }
    Ok(())
}

#[test]
fn import_digest_binds_revision_sorted_paths_and_file_contents() -> Result<()> {
    let fixture = tempfile::tempdir()?;
    let root = fixture.path();
    let mut pin = HermesSource {
        revision: "0123456789abcdef0123456789abcdef01234567".into(),
        imports_sha256: "8842408c3bd7924ff093459bb90215d00f5d1f5874594de70fd76af59a09cd8b".into(),
        schemas_sha256: String::new(),
    };
    fs::create_dir(root.join("hermes_cli"))?;
    fs::write(root.join("hermes_cli/plugin.py"), "plugin")?;
    if pin.verify_imports(root).is_ok() {
        bail!("accepted an incomplete package set");
    }
    fs::create_dir(root.join("agent"))?;
    fs::write(root.join("agent/z.py"), "z")?;
    fs::write(root.join("agent/a.py"), "a")?;
    pin.verify_imports(root)?;
    fs::write(root.join("agent/a.py"), "b")?;
    if pin.verify_imports(root).is_ok() {
        bail!("accepted modified cache bytes");
    }
    fs::write(root.join("agent/a.py"), "a")?;
    fs::rename(root.join("agent/z.py"), root.join("agent/y.py"))?;
    if pin.verify_imports(root).is_ok() {
        bail!("accepted a renamed import");
    }
    fs::rename(root.join("agent/y.py"), root.join("agent/z.py"))?;
    pin.revision.replace_range(0..1, "1");
    if pin.verify_imports(root).is_ok() {
        bail!("accepted imports from a different revision");
    }
    pin.revision.replace_range(0..1, "0");
    std::os::unix::fs::symlink(root.join("agent/a.py"), root.join("agent/link.py"))?;
    if pin.verify_imports(root).is_ok() {
        bail!("accepted a symlink in cached imports");
    }
    Ok(())
}
