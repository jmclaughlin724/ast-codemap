pub mod js;
pub mod tags;
use crate::{
    facts::Extracted,
    repo::{Lang, Repo},
};
use anyhow::Result;
use std::{collections::HashMap, path::Path};

pub struct Extractors {
    pub(crate) resolvers: js::Resolvers,
    tags: tags::Configs,
}

impl Extractors {
    pub fn new() -> Result<Extractors> {
        Ok(Extractors {
            resolvers: js::Resolvers::default(),
            tags: tags::Configs::new()?,
        })
    }

    pub(crate) fn extract(
        &self,
        repo: &Repo,
        lang: Lang,
        abs: &Path,
        bytes: &[u8],
        js_workspaces: &HashMap<String, js::WorkspacePkg>,
        worker: &mut tags::Worker,
    ) -> Result<Extracted> {
        let Ok(src) = std::str::from_utf8(bytes) else {
            return Ok(Extracted::unparsed("non-utf8"));
        };
        match lang {
            Lang::TypeScript | Lang::JavaScript => {
                js::extract(abs, &repo.root, src, &self.resolvers, js_workspaces)
            }
            Lang::Rust | Lang::Python | Lang::Go => {
                tags::extract(lang, abs, src, &self.tags, worker)
            }
        }
    }
}
