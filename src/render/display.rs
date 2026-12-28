use std::{collections::BTreeMap, fmt};

use super::{Diagnostics, FileContext, Impact, Ownership, Page, ProjectInfo, RepoMap, SymbolHits};

fn list(f: &mut fmt::Formatter<'_>, title: &str, items: &[String]) -> fmt::Result {
    if !items.is_empty() {
        writeln!(f, "{title}:")?;
        for i in items {
            writeln!(f, "  {i}")?;
        }
    }
    Ok(())
}

fn dominant_dir_prefix(paths: &[&str]) -> Option<String> {
    if paths.len() < 4 {
        return None;
    }
    let threshold = (paths.len() * 6).div_ceil(10);
    let mut prefix_segs: Vec<&str> = Vec::new();
    loop {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for &p in paths {
            let mut segs = p.split('/');
            let mut ok = true;
            for &want in &prefix_segs {
                if segs.next() != Some(want) {
                    ok = false;
                    break;
                }
            }
            if !ok {
                continue;
            }
            if let Some(next) = segs.next()
                && segs.next().is_some()
            {
                *counts.entry(next).or_insert(0) += 1;
            }
        }
        let best = counts.into_iter().max_by_key(|&(_, c)| c);
        match best {
            Some((seg, count)) if count >= threshold => prefix_segs.push(seg),
            _ => break,
        }
    }
    let joined = prefix_segs.join("/");
    (joined.len() >= 15).then_some(joined)
}

fn single_line_sig(sig: &str) -> String {
    let mut out = String::with_capacity(sig.len().min(200));
    let mut in_space = false;
    for ch in sig.trim().chars() {
        if ch.is_whitespace() {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out
}

impl fmt::Display for Page {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.coverage_complete {
            writeln!(
                f,
                "Incomplete index coverage ({} unparsed files, {} recovered errors)",
                self.unparsed_count, self.parse_error_count
            )?;
        }
        list(f, "index notes", &self.index_notes)?;
        for (name, omitted) in &self.omitted {
            if *omitted > 0 {
                writeln!(
                    f,
                    "{name}: {} total, {omitted} omitted on this page",
                    self.totals[name]
                )?;
            }
        }
        if let Some(cursor) = &self.next_cursor {
            writeln!(f, "Continue with --cursor {cursor}")?;
        }
        if let Some(required) = self.required_max_chars {
            writeln!(f, "Retry this page with --max-chars {required}")?;
        }
        Ok(())
    }
}

impl fmt::Display for RepoMap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.root)?;
        if !self.focus.is_empty() {
            write!(f, " [focus: {}]", self.focus.join(", "))?;
        }
        write!(f, ": {} parsed files", self.indexed_files)?;
        if self.unparsed_files > 0 {
            if self.unparsed_reasons.is_empty() {
                write!(f, " ({} unparsed)", self.unparsed_files)?;
            } else {
                let breakdown: Vec<String> = self
                    .unparsed_reasons
                    .iter()
                    .map(|(k, v)| format!("{v} {k}"))
                    .collect();
                write!(
                    f,
                    " ({} unparsed: {})",
                    self.unparsed_files,
                    breakdown.join(", ")
                )?;
            }
        }
        writeln!(
            f,
            "; {} import cycles, {} boundary violations, {} unresolved imports",
            self.import_cycles, self.boundary_violations, self.unresolved_imports
        )?;
        if !self.entry_points.is_empty() {
            list(
                f,
                &format!("entry points ({})", self.entry_points.len()),
                &self.entry_points,
            )?;
        }
        for (idx, file) in self.files.iter().enumerate() {
            writeln!(
                f,
                "\n## {}. {} ({}, rank {:.5}, {} direct / {} transitive dependents{}{})",
                idx + 1,
                file.path,
                file.lang,
                file.rank,
                file.importers,
                file.transitive_dependents,
                if file.entry_point {
                    ", entry point"
                } else {
                    ""
                },
                if file.truncated { ", truncated" } else { "" }
            )?;
            for line in file.skeleton.lines() {
                writeln!(f, "  {line}")?;
            }
        }
        write!(f, "{}", self.page)
    }
}

impl fmt::Display for FileContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let parse_note = if self.parsed {
            String::new()
        } else if let Some(r) = &self.unparsed_reason {
            format!(", not parsed: {r}")
        } else {
            ", not parsed".to_string()
        };
        writeln!(
            f,
            "{} ({}, {} commits{}{})",
            self.path,
            self.lang.as_deref().unwrap_or("non-code"),
            self.revisions,
            if self.generated { ", generated" } else { "" },
            parse_note
        )?;
        if let Some(p) = &self.package {
            writeln!(f, "package: {p}")?;
        }
        list(
            f,
            &format!("imports ({})", self.imports.len()),
            &self
                .imports
                .iter()
                .map(|d| format!("{} ({}, L{})", d.path, d.kind, d.line))
                .collect::<Vec<_>>(),
        )?;
        if !self.external_imports.is_empty() {
            writeln!(
                f,
                "external imports ({}): {}",
                self.external_imports.len(),
                self.external_imports.join(", ")
            )?;
        }
        list(
            f,
            &format!("unresolved imports ({})", self.unresolved_imports.len()),
            &self
                .unresolved_imports
                .iter()
                .map(|u| format!("{} (L{})", u.specifier, u.line))
                .collect::<Vec<_>>(),
        )?;
        let dep_title = if self.dependents.len() < self.direct_dependents {
            format!(
                "dependents ({} direct [showing {}], {} transitive)",
                self.direct_dependents,
                self.dependents.len(),
                self.transitive_dependents
            )
        } else {
            format!(
                "dependents ({} direct, {} transitive)",
                self.direct_dependents, self.transitive_dependents
            )
        };
        list(
            f,
            &dep_title,
            &self
                .dependents
                .iter()
                .map(|d| format!("{} ({}, L{})", d.path, d.kind, d.line))
                .collect::<Vec<_>>(),
        )?;
        list(f, &format!("tests ({})", self.tests.len()), &self.tests)?;
        if let Some(o) = &self.codeowners {
            writeln!(
                f,
                "codeowners: {} (pattern {})",
                if o.owners.is_empty() {
                    "none".into()
                } else {
                    o.owners.join(" ")
                },
                o.pattern
            )?;
        }
        if let Some(d) = &self.main_developer {
            writeln!(
                f,
                "main developer: {} ({} of {} commits, {}%)",
                d.name, d.revisions, d.total_revisions, d.ownership
            )?;
        }
        list(
            f,
            &format!("changes together with ({})", self.co_changes.len()),
            &self
                .co_changes
                .iter()
                .map(|c| {
                    format!(
                        "{} ({}% of {} commits)",
                        c.path, c.strength.degree, c.strength.average_revisions
                    )
                })
                .collect::<Vec<_>>(),
        )?;
        let sym_title = if self.symbols.len() < self.total_symbols {
            format!(
                "symbols ({} total, showing {})",
                self.total_symbols,
                self.symbols.len()
            )
        } else {
            format!("symbols ({})", self.total_symbols)
        };
        list(
            f,
            &sym_title,
            &self
                .symbols
                .iter()
                .map(|s| {
                    let sig = single_line_sig(&s.signature);
                    if sig.is_empty() {
                        format!(
                            "L{} {} {}{}",
                            s.line,
                            s.kind,
                            s.name,
                            if s.exported { " (exported)" } else { "" }
                        )
                    } else {
                        format!(
                            "L{} {} {}{} — {}",
                            s.line,
                            s.kind,
                            s.name,
                            if s.exported { " (exported)" } else { "" },
                            sig
                        )
                    }
                })
                .collect::<Vec<_>>(),
        )?;
        write!(f, "{}", self.page)
    }
}

impl fmt::Display for SymbolHits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.total_hits == 0 {
            writeln!(f, "no definitions match {:?}", self.query)?;
            return write!(f, "{}", self.page);
        }
        if self.hits.len() < self.total_hits {
            writeln!(
                f,
                "{} symbol declarations matching {:?} (showing {}):",
                self.total_hits,
                self.query,
                self.hits.len()
            )?;
        } else {
            writeln!(
                f,
                "{} symbol declarations matching {:?}:",
                self.total_hits, self.query
            )?;
        }
        for h in &self.hits {
            let sig = single_line_sig(&h.signature);
            if sig.is_empty() {
                writeln!(
                    f,
                    "{}:{} {} {}{}{}",
                    h.path,
                    h.line,
                    h.kind,
                    h.name,
                    if h.exported { " (exported)" } else { "" },
                    if h.generated { " [generated]" } else { "" }
                )?;
            } else {
                writeln!(
                    f,
                    "{}:{} {} {}{}{} — {}",
                    h.path,
                    h.line,
                    h.kind,
                    h.name,
                    if h.exported { " (exported)" } else { "" },
                    if h.generated { " [generated]" } else { "" },
                    sig
                )?;
            }
        }
        write!(f, "{}", self.page)
    }
}

impl fmt::Display for Impact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(b) = &self.base {
            writeln!(f, "compared with {b}")?;
        }
        if !self.selection_complete {
            writeln!(
                f,
                "incomplete impact: dependent counts exclude paths without graph nodes"
            )?;
        }
        if self.changed.is_empty() && self.changed_not_indexed.is_empty() && !self.truncated {
            writeln!(f, "no changes")?;
            return write!(f, "{}", self.page);
        }
        list(
            f,
            &format!("changed ({})", self.changed.len()),
            &self.changed,
        )?;
        list(
            f,
            &format!("changed (not indexed, {})", self.changed_not_indexed.len()),
            &self.changed_not_indexed,
        )?;
        if self.total_dependents > 0 {
            if self.dependents.len() < self.total_dependents {
                writeln!(
                    f,
                    "dependents ({} total, {} direct; showing {}):",
                    self.total_dependents,
                    self.direct_dependents,
                    self.dependents.len()
                )?;
            } else {
                writeln!(
                    f,
                    "dependents ({} total, {} direct):",
                    self.total_dependents, self.direct_dependents
                )?;
            }
            let dep_paths: Vec<&str> = self.dependents.iter().map(|d| d.path.as_str()).collect();
            let base = dominant_dir_prefix(&dep_paths);
            let base_slash = base.as_deref().map(|b| format!("{b}/"));
            if let Some(b) = &base {
                writeln!(f, "  [base: {b}/]")?;
            }
            let mut by_depth: BTreeMap<u32, (Vec<&str>, Vec<&str>)> = BTreeMap::new();
            for d in &self.dependents {
                let entry = by_depth.entry(d.depth).or_default();
                if let Some(bs) = &base_slash
                    && let Some(rel) = d.path.strip_prefix(bs.as_str())
                {
                    entry.0.push(rel);
                } else {
                    entry.1.push(d.path.as_str());
                }
            }
            for (depth, (under_base, other)) in by_depth {
                let total_at_depth = under_base.len() + other.len();
                let mut combined: Vec<String> = Vec::with_capacity(total_at_depth);
                combined.extend(under_base.into_iter().map(str::to_string));
                combined.extend(other.into_iter().map(|p| {
                    if base.is_some() {
                        format!("/{p}")
                    } else {
                        p.to_string()
                    }
                }));
                writeln!(
                    f,
                    "  depth {depth} ({total_at_depth}): {}",
                    combined.join(", ")
                )?;
            }
        }
        list(f, &format!("tests ({})", self.total_tests), &self.tests)?;
        list(
            f,
            &format!("reviewers ({})", self.reviewers.len()),
            &self.reviewers,
        )?;
        write!(f, "{}", self.page)
    }
}

impl fmt::Display for Ownership {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for o in &self.files {
            let owners = o.codeowners.as_ref().map(|c| {
                if c.owners.is_empty() {
                    "none".into()
                } else {
                    c.owners.join(" ")
                }
            });
            let dev = o
                .main_developer
                .as_ref()
                .map(|d| format!("{} {}%", d.name, d.ownership));
            writeln!(
                f,
                "{}{} — {} commits; codeowners: {}; main developer: {}",
                o.path,
                if o.generated { " [generated]" } else { "" },
                o.revisions,
                owners.unwrap_or("-".into()),
                dev.unwrap_or("-".into())
            )?;
        }
        list(
            f,
            "coupled pairs",
            &self
                .couplings
                .iter()
                .map(|c| {
                    format!(
                        "{} <-> {} ({}% of {} commits)",
                        c.a, c.b, c.strength.degree, c.strength.average_revisions
                    )
                })
                .collect::<Vec<_>>(),
        )?;
        write!(f, "{}", self.page)
    }
}

impl fmt::Display for Diagnostics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        list(
            f,
            "import cycles",
            &self
                .import_cycles
                .iter()
                .map(|c| c.join(", "))
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            "boundary violations",
            &self
                .boundary_violations
                .iter()
                .map(|v| {
                    if v.chain.is_empty() {
                        format!("[{}] {}:{} imports {}", v.rule, v.from, v.line, v.to)
                    } else {
                        format!(
                            "[{}] {}:{} transitively imports {} ({})",
                            v.rule,
                            v.from,
                            v.line,
                            v.to,
                            v.chain.join(" -> ")
                        )
                    }
                })
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            "unresolved imports",
            &self
                .unresolved_imports
                .iter()
                .map(|u| format!("{}:{} {}", u.path, u.line, u.specifier))
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            "re-exports and glob imports",
            &self
                .indirections
                .iter()
                .map(|x| {
                    format!(
                        "[{}] {}:{} {} from {}",
                        x.kind, x.path, x.line, x.name, x.specifier
                    )
                })
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            "indirect imports",
            &self
                .indirect_imports
                .iter()
                .map(|x| {
                    format!(
                        "{}:{} {} from {} (declared in {})",
                        x.path,
                        x.line,
                        x.name,
                        x.target,
                        x.declared_in.join(", ")
                    )
                })
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            "unparsed files",
            &self
                .unparsed_files
                .iter()
                .map(|u| format!("{} ({})", u.path, u.reason))
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            "recovered parse errors",
            &self
                .parse_errors
                .iter()
                .map(|r| format!("{}:{} {}", r.path, r.line, r.reason))
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            "CODEOWNERS errors",
            &self
                .codeowners_errors
                .iter()
                .map(|e| format!("{}:{} {}", e.file, e.line, e.message))
                .collect::<Vec<_>>(),
        )?;
        list(
            f,
            "pass-through wrappers",
            &self
                .pass_through_wrappers
                .iter()
                .map(|w| format!("{}:{} {} forwards to {}", w.path, w.line, w.name, w.callee))
                .collect::<Vec<_>>(),
        )?;
        if !self.truncated
            && self.page.coverage_complete
            && self.indirections.is_empty()
            && self.indirect_imports.is_empty()
            && self.pass_through_wrappers.is_empty()
            && self.import_cycles.is_empty()
            && self.boundary_violations.is_empty()
            && self.unresolved_imports.is_empty()
            && self.unparsed_files.is_empty()
            && self.parse_errors.is_empty()
            && self.codeowners_errors.is_empty()
        {
            writeln!(f, "no diagnostics")?;
        }
        write!(f, "{}", self.page)
    }
}

impl fmt::Display for ProjectInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "{}", self.root)?;
        writeln!(f, "{} ({})", self.config_path, self.readiness_reason)?;
        writeln!(
            f,
            "branch: {}  head: {}",
            self.git.branch.as_deref().unwrap_or("-"),
            self.git.head.as_deref().unwrap_or("-")
        )?;
        list(f, "changed files", &self.git.changed_files)?;
        writeln!(
            f,
            "languages: {}",
            self.languages
                .iter()
                .map(|(l, n)| format!("{l} {n}"))
                .collect::<Vec<_>>()
                .join(", ")
        )?;
        if self.other_files > 0 {
            writeln!(f, "other tracked files: {}", self.other_files)?;
        }
        for m in &self.manifests {
            writeln!(
                f,
                "\n{} ({}{}{})",
                m.path,
                m.ecosystem,
                m.name
                    .as_deref()
                    .map(|n| format!(" {n}"))
                    .unwrap_or_default(),
                m.runner
                    .as_deref()
                    .map(|r| format!(", runner {r}"))
                    .unwrap_or_default()
            )?;
            if let Some(err) = &m.error {
                writeln!(f, "  error: {err}")?;
            }
            list(
                f,
                "scripts",
                &m.scripts
                    .iter()
                    .map(|s| format!("{}: {}", s.name, s.command))
                    .collect::<Vec<_>>(),
            )?;
            list(f, "entry points", &m.entry_points)?;
            list(f, "members", &m.members)?;
        }
        write!(f, "{}", self.page)
    }
}
