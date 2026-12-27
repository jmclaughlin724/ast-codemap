use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Hash,
    strum::Display,
    strum::EnumIter,
    strum::EnumString,
    strum::IntoStaticStr,
)]
#[strum(serialize_all = "snake_case")]
pub enum ImportKind {
    Static,
    Type,
    ReExport,
    Dynamic,
    Require,
    Mod,
    Use,
    Python,
    PythonType,
    Go,
    Include,
}

impl ImportKind {
    pub fn is_load_time(self) -> bool {
        matches!(
            self,
            ImportKind::Static
                | ImportKind::ReExport
                | ImportKind::Require
                | ImportKind::Python
                | ImportKind::Go
                | ImportKind::Include
        )
    }

    pub fn is_type_only(self) -> bool {
        matches!(self, ImportKind::Type | ImportKind::PythonType)
    }

    pub fn propagates(self) -> bool {
        self != ImportKind::Mod
    }
}

pub struct Lines {
    starts: Vec<usize>,
}

impl Lines {
    pub fn new(src: &str) -> Lines {
        Lines {
            starts: std::iter::once(0)
                .chain(src.match_indices('\n').map(|(i, _)| i + 1))
                .collect(),
        }
    }

    fn index(&self, byte: usize) -> usize {
        self.starts
            .partition_point(|&s| s <= byte)
            .saturating_sub(1)
    }

    pub fn line_of(&self, byte: usize) -> u32 {
        u32::try_from(self.index(byte) + 1).unwrap_or(u32::MAX)
    }

    pub fn text<'a>(&self, src: &'a str, byte: usize) -> &'a str {
        let i = self.index(byte);
        let start = self.starts.get(i).copied().unwrap_or(0);
        let end = self
            .starts
            .get(i + 1)
            .map_or(src.len(), |e| e.saturating_sub(1));
        src.get(start..end)
            .unwrap_or_default()
            .trim_end_matches('\r')
    }
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
    strum::Display,
    strum::EnumString,
    strum::IntoStaticStr,
    strum::VariantNames,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
#[schemars(
    description = "What a definition declares. Its text form is the `kind` column of `symbols` and the value that\nthe `kind` filter of `symbols` and `symbol_search` accepts."
)]
pub enum SymbolKind {
    Class,
    Function,
    Method,
    Interface,
    Type,
    Enum,
    Namespace,
    Variable,
    Struct,
    Union,
    Trait,
    Module,
    Macro,
    #[schemars(description = "A Python module-level constant (tree-sitter-python `tags.scm`).")]
    Constant,
}

#[derive(Clone)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub line: u32,
    pub end_line: u32,
    pub exported: bool,
    pub test_only: bool,
    pub signature: String,
    pub body_hash: String,
}

const MIN_NORMALIZED_BODY_BYTES: usize = 48;
const MIN_NORMALIZED_TYPE_BODY_BYTES: usize = 96;

#[derive(Default)]
pub struct BodySyntax {
    comments: Vec<std::ops::Range<usize>>,
    literals: Vec<std::ops::Range<usize>>,
}

impl BodySyntax {
    pub fn new(
        comments: Vec<std::ops::Range<usize>>,
        mut literals: Vec<std::ops::Range<usize>>,
    ) -> BodySyntax {
        let mut comments = comments;
        comments.sort_unstable_by_key(|range| range.start);
        literals.sort_unstable_by(|a, b| a.start.cmp(&b.start).then_with(|| b.end.cmp(&a.end)));
        let mut merged: Vec<std::ops::Range<usize>> = Vec::with_capacity(literals.len());
        for range in literals.into_iter().filter(|range| range.start < range.end) {
            if let Some(last) = merged.last_mut()
                && range.start < last.end
            {
                last.end = last.end.max(range.end);
                continue;
            }
            merged.push(range);
        }
        BodySyntax {
            comments,
            literals: merged,
        }
    }

    fn range_at(
        ranges: &[std::ops::Range<usize>],
        offset: usize,
    ) -> Option<&std::ops::Range<usize>> {
        let next = ranges.partition_point(|range| range.start <= offset);
        if next > 0 {
            let previous = &ranges[next - 1];
            if previous.end > offset {
                return Some(previous);
            }
        }
        ranges.get(next).filter(|range| range.start == offset)
    }

    pub fn normalized_body_hash(
        &self,
        src: &str,
        decl_range: std::ops::Range<usize>,
        name_range: std::ops::Range<usize>,
        kind: SymbolKind,
    ) -> String {
        if src.get(decl_range.clone()).is_none() {
            return String::new();
        }
        let mask_name = name_range.start >= decl_range.start
            && name_range.end <= decl_range.end
            && name_range.start < name_range.end;
        let mut out = String::with_capacity(decl_range.len());
        let mut i = decl_range.start;
        let mut pending_space = false;
        while i < decl_range.end {
            if mask_name && i == name_range.start {
                if pending_space && !out.is_empty() {
                    out.push(' ');
                }
                pending_space = false;
                out.push_str("<SYM>");
                i = name_range.end;
                continue;
            }
            if let Some(comment) = Self::range_at(&self.comments, i) {
                i = comment.end.min(decl_range.end);
                pending_space = true;
                continue;
            }
            if let Some(literal) = Self::range_at(&self.literals, i) {
                if pending_space && !out.is_empty() {
                    out.push(' ');
                }
                pending_space = false;
                let next_comment = self.comments.partition_point(|range| range.start <= i);
                let end = self
                    .comments
                    .get(next_comment)
                    .map_or(literal.end, |comment| literal.end.min(comment.start))
                    .min(decl_range.end);
                if end > i {
                    out.push_str(src.get(i..end).unwrap_or_default());
                    i = end;
                    continue;
                }
            }
            let b = src.as_bytes()[i];
            if b.is_ascii_whitespace() {
                pending_space = true;
                i += 1;
                continue;
            }
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            let next = src
                .get(i..)
                .and_then(|rest| rest.chars().next())
                .map_or(1, char::len_utf8);
            out.push_str(src.get(i..i + next).unwrap_or_default());
            i += next;
        }
        let min_bytes = match kind {
            SymbolKind::Type | SymbolKind::Interface => MIN_NORMALIZED_TYPE_BODY_BYTES,
            _ => MIN_NORMALIZED_BODY_BYTES,
        };
        if out.len() < min_bytes {
            return String::new();
        }
        blake3::hash(out.as_bytes()).to_hex().to_string()
    }
}

#[derive(Debug)]
pub struct Import {
    pub specifier: String,
    pub target: Option<String>,
    pub kind: ImportKind,
    pub line: u32,
    pub external: bool,
    pub weight: u32,
    pub symbols: String,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, strum::Display, strum::EnumString, strum::IntoStaticStr,
)]
#[strum(serialize_all = "snake_case")]
pub enum RustItemKind {
    Mod,
    ModPath,
    Use,
    Path,
    BinExe,
    Include,
    ManifestInclude,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RustInlineMod {
    pub name: String,
    pub path: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct RustItem {
    pub kind: RustItemKind,
    pub inline: Vec<RustInlineMod>,
    pub text: String,
    pub line: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PythonItem {
    pub module: String,
    pub names: Vec<String>,
    pub level: u32,
    pub type_only: bool,
    pub line: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub struct GoItem {
    pub path: String,
    pub embed: bool,
    pub line: u32,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ParseError {
    pub line: u32,
    pub reason: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Forwarder {
    pub name: String,
    pub line: u32,
    pub callee: String,
    pub specifier: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportBinding {
    pub name: String,
    pub origin: String,
    pub line: u32,
}

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    strum::Display,
    strum::EnumString,
    strum::IntoStaticStr,
)]
#[strum(serialize_all = "snake_case")]
pub enum IndirectionKind {
    Alias,
    TypeAssertion,
    ReExport,
    GlobImport,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Indirection {
    pub kind: IndirectionKind,
    pub name: String,
    pub specifier: String,
    pub line: u32,
}

#[derive(Default)]
pub(crate) struct Component {
    pub(crate) entries: BTreeSet<String>,
    pub(crate) private: BTreeSet<String>,
    pub(crate) imports: BTreeSet<String>,
}

pub(crate) enum Bindings {
    SyntaxOnly,
    Rust {
        public_functions: Vec<(String, u32, String)>,
    },
    Incomplete,
    Resolved(Vec<Component>),
}

pub struct Extracted {
    pub(crate) bindings: Bindings,
    pub(crate) callable_variables: BTreeSet<String>,
    pub parsed: bool,
    pub unparsed_reason: Option<String>,
    pub parse_errors: Vec<ParseError>,
    pub has_tests: bool,
    pub go_is_main: bool,
    pub symbols: Vec<Symbol>,
    pub imports: Vec<Import>,
    pub forwarders: Vec<Forwarder>,
    pub indirections: Vec<Indirection>,
    pub import_bindings: Vec<ImportBinding>,
    pub skeleton: Option<String>,
    pub rust_items: Vec<RustItem>,
    pub python_items: Vec<PythonItem>,
    pub go_items: Vec<GoItem>,
}

impl Extracted {
    pub fn unparsed(reason: &str) -> Extracted {
        Extracted {
            bindings: Bindings::Incomplete,
            callable_variables: BTreeSet::new(),
            parsed: false,
            unparsed_reason: Some(reason.to_string()),
            parse_errors: Vec::new(),
            has_tests: false,
            go_is_main: false,
            symbols: Vec::new(),
            imports: Vec::new(),
            forwarders: Vec::new(),
            indirections: Vec::new(),
            import_bindings: Vec::new(),
            skeleton: None,
            rust_items: Vec::new(),
            python_items: Vec::new(),
            go_items: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Lines;
    use anyhow::{Result, bail};
    #[test]
    fn lines_map_offsets() -> Result<()> {
        let src = "a\nbc\n\nd";
        let l = Lines::new(src);
        let got = (
            l.line_of(0),
            l.line_of(2),
            l.line_of(3),
            l.line_of(5),
            l.line_of(6),
        );
        if got != (1, 2, 2, 3, 4) {
            bail!("unexpected lines: {got:?}");
        }
        if l.text(src, 3) != "bc" || l.text(src, 6) != "d" {
            bail!("unexpected line text");
        }
        let crlf = "fn a() {}\r\nfn b() {}\r\n";
        let lc = Lines::new(crlf);
        if lc.text(crlf, 0) != "fn a() {}" || lc.text(crlf, 11) != "fn b() {}" {
            bail!("unexpected crlf line text");
        }
        Ok(())
    }
}
