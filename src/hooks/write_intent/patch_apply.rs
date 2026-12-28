use anyhow::{Context, Result, anyhow, bail};
use etalii_lark::{Node, Tree};

#[derive(Clone, Copy)]
enum LineEnding {
    Lf,
    CrLf,
    Cr,
}

impl LineEnding {
    fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
            Self::Cr => "\r",
        }
    }
}

struct SourceLine {
    text: String,
    ending: Option<LineEnding>,
}

struct SourceFile {
    lines: Vec<SourceLine>,
    preferred_ending: LineEnding,
}

impl SourceFile {
    fn parse(contents: &str) -> Self {
        let mut lines = Vec::new();
        let mut preferred_ending = None;
        let mut line_start = 0usize;
        let mut cursor = 0usize;
        let bytes = contents.as_bytes();
        while cursor < bytes.len() {
            let (ending, ending_len) = match bytes.get(cursor) {
                Some(b'\r') if bytes.get(cursor + 1) == Some(&b'\n') => (LineEnding::CrLf, 2),
                Some(b'\r') => (LineEnding::Cr, 1),
                Some(b'\n') => (LineEnding::Lf, 1),
                _ => {
                    cursor += 1;
                    continue;
                }
            };
            preferred_ending.get_or_insert(ending);
            if let Some(slice) = contents.get(line_start..cursor) {
                lines.push(SourceLine {
                    text: slice.to_owned(),
                    ending: Some(ending),
                });
            }
            cursor += ending_len;
            line_start = cursor;
        }
        if line_start < contents.len()
            && let Some(slice) = contents.get(line_start..)
        {
            lines.push(SourceLine {
                text: slice.to_owned(),
                ending: None,
            });
        }
        Self {
            lines,
            preferred_ending: preferred_ending.unwrap_or(LineEnding::Lf),
        }
    }

    fn line_texts(&self) -> Vec<String> {
        self.lines.iter().map(|line| line.text.clone()).collect()
    }

    fn apply_replacements(&mut self, replacements: &[(usize, usize, Vec<String>)]) -> Option<()> {
        let mut source_lines = std::mem::take(&mut self.lines).into_iter();
        let mut new_lines = Vec::new();
        let mut source_index = 0usize;
        for (start_idx, old_len, new_segment) in replacements {
            let skip = start_idx.checked_sub(source_index)?;
            new_lines.extend(source_lines.by_ref().take(skip));
            for _ in source_lines.by_ref().take(*old_len) {}
            new_lines.extend(new_segment.iter().map(|text| SourceLine {
                text: text.clone(),
                ending: Some(self.preferred_ending),
            }));
            source_index = start_idx.checked_add(*old_len)?;
        }
        new_lines.extend(source_lines);
        for line in &mut new_lines {
            line.ending.get_or_insert(self.preferred_ending);
        }
        self.lines = new_lines;
        Some(())
    }

    fn into_contents(self) -> String {
        let mut contents = String::new();
        for line in self.lines {
            contents.push_str(&line.text);
            if let Some(ending) = line.ending {
                contents.push_str(ending.as_str());
            }
        }
        contents
    }
}

#[derive(Default)]
pub(super) struct PatchChunk {
    anchor: Option<String>,
    old_lines: Vec<String>,
    new_lines: Vec<String>,
    context_line_indices: Vec<(usize, usize)>,
    has_lines: bool,
    eof: bool,
}

fn normalise_patch_line(s: &str) -> String {
    s.trim()
        .chars()
        .map(|c| match c {
            '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}'
            | '\u{2212}' => '-',
            '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => '\'',
            '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' => '"',
            '\u{00A0}' | '\u{2002}' | '\u{2003}' | '\u{2004}' | '\u{2005}' | '\u{2006}'
            | '\u{2007}' | '\u{2008}' | '\u{2009}' | '\u{200A}' | '\u{202F}' | '\u{205F}'
            | '\u{3000}' => ' ',
            other => other,
        })
        .collect()
}

fn seek_sequence(lines: &[String], pattern: &[String], start: usize, eof: bool) -> Option<usize> {
    if pattern.is_empty() {
        return Some(start);
    }
    let max_start = lines.len().checked_sub(pattern.len())?;
    let search_start = if eof { max_start.max(start) } else { start };
    if search_start > max_start {
        return None;
    }
    for i in search_start..=max_start {
        if lines.get(i..i + pattern.len()) == Some(pattern) {
            return Some(i);
        }
    }
    for i in search_start..=max_start {
        if lines.get(i..i + pattern.len()).is_some_and(|window| {
            window
                .iter()
                .zip(pattern)
                .all(|(lhs, rhs)| lhs.trim_end() == rhs.trim_end())
        }) {
            return Some(i);
        }
    }
    for i in search_start..=max_start {
        if lines.get(i..i + pattern.len()).is_some_and(|window| {
            window
                .iter()
                .zip(pattern)
                .all(|(lhs, rhs)| lhs.trim() == rhs.trim())
        }) {
            return Some(i);
        }
    }
    for i in search_start..=max_start {
        if lines.get(i..i + pattern.len()).is_some_and(|window| {
            window
                .iter()
                .zip(pattern)
                .all(|(lhs, rhs)| normalise_patch_line(lhs) == normalise_patch_line(rhs))
        }) {
            return Some(i);
        }
    }
    None
}

pub(super) fn extract_patch_chunks(change_tree: &Tree, source: &str) -> Result<Vec<PatchChunk>> {
    let mut chunks: Vec<PatchChunk> = Vec::new();
    for child in &change_tree.children {
        let Node::Tree(sub) = child else {
            continue;
        };
        match sub.data.as_str() {
            "change_context" => {
                let start = sub
                    .meta()
                    .container_start_pos
                    .context("missing hunk start")?;
                let end = sub.meta().container_end_pos.context("missing hunk end")?;
                let header = source
                    .get(start..end)
                    .context("invalid hunk span")?
                    .trim_end_matches('\n');
                chunks.push(PatchChunk {
                    anchor: match header {
                        "@@" => None,
                        _ => Some(
                            header
                                .strip_prefix("@@ ")
                                .context("invalid hunk context")?
                                .to_owned(),
                        ),
                    },
                    ..PatchChunk::default()
                });
            }
            "eof_line" => {
                chunks.last_mut().context("EOF without a hunk")?.eof = true;
            }
            "change_line" => {
                if chunks.is_empty() {
                    chunks.push(PatchChunk::default());
                }
                let raw_line = match (sub.meta().container_start_pos, sub.meta().container_end_pos)
                {
                    (Some(start), Some(end)) => source.get(start..end).ok_or_else(|| {
                        anyhow!("apply_patch change_line span {start}..{end} out of bounds")
                    })?,
                    _ => bail!("apply_patch change_line missing source span"),
                };
                let stripped = raw_line.trim_end_matches('\n');
                if let Some(chunk) = chunks.last_mut() {
                    chunk.has_lines = true;
                    if let Some(rest) = stripped.strip_prefix('+') {
                        chunk.new_lines.push(rest.to_string());
                    } else if let Some(rest) = stripped.strip_prefix('-') {
                        chunk.old_lines.push(rest.to_string());
                    } else {
                        let text = stripped.strip_prefix(' ').unwrap_or(stripped).to_string();
                        chunk
                            .context_line_indices
                            .push((chunk.old_lines.len(), chunk.new_lines.len()));
                        chunk.old_lines.push(text.clone());
                        chunk.new_lines.push(text);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(chunks)
}

pub(super) fn apply_patch_chunks(existing: &str, chunks: &[PatchChunk]) -> Option<String> {
    let mut source_file = SourceFile::parse(existing);
    let original_lines = source_file.line_texts();
    let mut replacements: Vec<(usize, usize, Vec<String>)> = Vec::new();
    let mut line_index = 0usize;
    for chunk in chunks {
        if !chunk.has_lines {
            return None;
        }
        if let Some(anchor) = &chunk.anchor {
            let idx = seek_sequence(
                &original_lines,
                std::slice::from_ref(anchor),
                line_index,
                false,
            )?;
            line_index = idx + 1;
        }
        if chunk.old_lines.is_empty() {
            replacements.push((original_lines.len(), 0, chunk.new_lines.clone()));
            continue;
        }
        let mut pattern: &[String] = &chunk.old_lines;
        let mut new_slice: &[String] = &chunk.new_lines;
        let mut found = seek_sequence(&original_lines, pattern, line_index, chunk.eof);
        if found.is_none() && pattern.last().is_some_and(String::is_empty) {
            pattern = pattern.get(..pattern.len().checked_sub(1)?)?;
            if new_slice.last().is_some_and(String::is_empty) {
                new_slice = new_slice.get(..new_slice.len().checked_sub(1)?)?;
            }
            found = seek_sequence(&original_lines, pattern, line_index, chunk.eof);
        }
        let start_idx = found?;
        let mut old_start = 0usize;
        let mut new_start = 0usize;
        for &(old_context, new_context) in &chunk.context_line_indices {
            if old_context >= pattern.len() || new_context >= new_slice.len() {
                break;
            }
            if old_start != old_context || new_start != new_context {
                replacements.push((
                    start_idx + old_start,
                    old_context.checked_sub(old_start)?,
                    new_slice.get(new_start..new_context)?.to_vec(),
                ));
            }
            old_start = old_context + 1;
            new_start = new_context + 1;
        }
        if old_start != pattern.len() || new_start != new_slice.len() {
            replacements.push((
                start_idx + old_start,
                pattern.len().checked_sub(old_start)?,
                new_slice.get(new_start..)?.to_vec(),
            ));
        }
        line_index = start_idx + pattern.len();
    }
    replacements.sort_by_key(|(index, _, _)| *index);
    source_file.apply_replacements(&replacements)?;
    Some(source_file.into_contents())
}
