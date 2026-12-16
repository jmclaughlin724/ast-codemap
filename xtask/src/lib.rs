#[cfg(test)]
mod codegen;
#[cfg(test)]
mod tidy;

#[cfg(test)]
pub(crate) fn repo_root() -> anyhow::Result<&'static std::path::Path> {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or_else(|| anyhow::anyhow!("xtask manifest has no parent repository root"))
}
