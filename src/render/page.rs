use anyhow::{Context, Result, bail};
use serde::Serialize;

use super::{Ctx, Page};
use crate::{
    inventory::{index_notes, persistence::compute_files_revision},
    store::get_meta,
};

pub(super) trait Shrink {
    fn sizes(&self) -> Result<Vec<usize>>;
    fn retain_page(&mut self, start: usize, count: usize);
}

impl<T: Serialize> Shrink for Vec<T> {
    fn sizes(&self) -> Result<Vec<usize>> {
        self.iter()
            .map(|v| Ok(serde_json::value::to_raw_value(v)?.get().chars().count()))
            .collect()
    }

    fn retain_page(&mut self, start: usize, count: usize) {
        self.truncate(start + count);
        self.drain(..start);
    }
}

impl Page {
    pub(super) fn load(ctx: &Ctx<'_>) -> Result<Self> {
        let conn = ctx.store.conn();
        let index_notes = index_notes(conn)?;
        let (unparsed_count, parse_error_count) = conn.query_row(
            "SELECT count(*), (SELECT count(*) FROM parse_errors) FROM files WHERE lang IS NOT NULL AND parsed = 0",
            [],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
        )?;
        let unparsed_count = usize::try_from(unparsed_count)?;
        let parse_error_count = usize::try_from(parse_error_count)?;
        Ok(Self {
            coverage_complete: index_notes.is_empty()
                && unparsed_count == 0
                && parse_error_count == 0,
            index_notes,
            unparsed_count,
            parse_error_count,
            totals: std::collections::BTreeMap::new(),
            omitted: std::collections::BTreeMap::new(),
            next_cursor: None,
            required_max_chars: None,
        })
    }

    pub(super) fn position(
        ctx: &Ctx<'_>,
        query: impl Serialize,
        count: usize,
    ) -> Result<(usize, String)> {
        let files_rev = match get_meta(ctx.store.conn(), "files_revision")? {
            Some(cached) => cached,
            None => compute_files_revision(ctx.store.conn())?,
        };
        let mut digest = blake3::Hasher::new();
        serde_json::to_writer(
            &mut digest,
            &(&ctx.repo.root, &ctx.repo.config, query, files_rev),
        )?;
        let revision = digest.finalize().to_hex().to_string();
        let Some(cursor) = &ctx.repo.query_cursor else {
            return Ok((0, revision));
        };
        let (token, offset) = cursor.split_once(':').context("invalid cursor")?;
        let start: usize = offset.parse().context("invalid cursor offset")?;
        if token != revision || start == 0 || start >= count {
            bail!("stale or invalid cursor: restart the query against the current index");
        }
        Ok((start, revision))
    }

    pub(super) fn fit(
        &mut self,
        ctx: &Ctx<'_>,
        full: String,
        max: usize,
        limit: Option<usize>,
        lists: &mut [(&str, &mut dyn Shrink)],
    ) -> Result<bool> {
        if limit == Some(0) {
            bail!("limit must be positive");
        }
        let original = serde_json::to_string(self)?.chars().count();
        let mut header = full.chars().count() - original;
        let mut sizes = Vec::new();
        let mut count = 0;
        for (name, list) in lists.iter() {
            let lengths = list.sizes()?;
            count += lengths.len();
            header -= lengths.iter().sum::<usize>() + lengths.len().saturating_sub(1);
            self.totals.insert((*name).to_string(), lengths.len());
            sizes.push(lengths);
        }
        self.omitted.clone_from(&self.totals);
        let metadata = serde_json::to_string(self)?.chars().count();
        let total = full.chars().count() + metadata - original;
        if ctx.repo.query_cursor.is_none() && total <= max && limit.is_none_or(|n| n >= count) {
            self.omitted.values_mut().for_each(|n| *n = 0);
            return Ok(false);
        }
        let (start, revision) = Self::position(ctx, full, count)?;
        let reserve = revision.len() + count.to_string().len() + 1;
        let mut used = header + metadata;
        let mut skip = start;
        let mut end = start;
        let mut stopped = false;
        for ((name, list), lengths) in lists.iter_mut().zip(sizes) {
            let first = skip.min(lengths.len());
            skip -= first;
            let mut take = 0;
            for size in &lengths[first..] {
                if stopped || limit.is_some_and(|n| end - start >= n) {
                    break;
                }
                let next = used + size + usize::from(take > 0);
                let required = if end + 1 == count {
                    next
                } else {
                    next + reserve
                };
                if required > max {
                    if end == start {
                        self.required_max_chars = Some(required);
                    }
                    stopped = true;
                    break;
                }
                used = next;
                end += 1;
                take += 1;
            }
            self.omitted
                .insert((*name).to_string(), lengths.len() - take);
            list.retain_page(first, take);
        }
        if end < count && end > start {
            self.next_cursor = Some(format!("{revision}:{end}"));
        } else if count == 0 && used > max {
            self.required_max_chars = Some(used);
        }
        Ok(start > 0 || end < count)
    }
}
