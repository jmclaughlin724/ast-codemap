//! SQL AST extraction via `sqlparser` (pure Safe Rust, multi-dialect).
//!
//! Extracts:
//! * DDL symbols (`table`, `view`, `materialized_view`, `function`, `procedure`, `type`,
//!   `trigger`, `index`, `sequence`, `schema`, `policy`) with accurate 1-based line spans;
//! * structural DDL skeletons (columns and key constraints for tables; clean headers without
//!   query or procedural bodies for views, functions, procedures, triggers, indexes, and policies);
//! * raw catalog definitions (`Def`), CTE-scope-aware catalog object references (`Ref`), and
//!   client script file includes (`IncludeRel` for `psql` `\ir`, `IncludeRoot` for `psql` `\i`,
//!   SQLite `.read`, and MySQL `SOURCE`) for `resolve::sql`.

use std::{
    collections::{BTreeSet, HashSet},
    ops::ControlFlow,
};

use sqlparser::{
    ast::{
        AlterTable, ColumnOption, CreateDomain, CreateFunction, CreateIndex, CreatePolicy,
        CreateTable, CreateTrigger, CreateView, DataType, Expr, ObjectName, Query, SchemaName,
        Spanned, Statement, TableConstraint, UserDefinedTypeRepresentation, Visit, Visitor,
    },
    dialect::{
        AnsiDialect, BigQueryDialect, ClickHouseDialect, Dialect, DuckDbDialect, GenericDialect,
        MsSqlDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect, SnowflakeDialect,
    },
    keywords::Keyword,
    parser::Parser,
    tokenizer::{Span, Token, TokenWithSpan, Tokenizer},
};

use crate::{
    inventory::{Extracted, SqlItem, SqlItemKind, Symbol},
    repo::SqlDialect,
};

/// System schemas and pseudo-relations that never resolve to repository `.sql` files.
fn is_system_schema(schema: &str) -> bool {
    matches!(
        schema,
        "pg_catalog"
            | "information_schema"
            | "pg_toast"
            | "pg_temp"
            | "sqlite_master"
            | "sqlite_schema"
            | "sqlite_temp_master"
            | "sqlite_temp_schema"
            | "sys"
            | "mysql"
            | "performance_schema"
    )
}

fn is_pseudo_relation(name: &str) -> bool {
    matches!(
        name,
        "new" | "old" | "excluded" | "dual" | "sqlite_master" | "sqlite_schema"
    )
}

fn strip_quotes(raw: &str) -> &str {
    let t = raw.trim();
    for (open, close) in [('"', '"'), ('\'', '\''), ('`', '`'), ('[', ']')] {
        if let Some(inner) = t.strip_prefix(open).and_then(|s| s.strip_suffix(close)) {
            return inner;
        }
    }
    t
}

/// Normalize an SQL `ObjectName` into `(lowercase_schema, lowercase_name, display_name)`.
fn split_object_name(obj: &ObjectName) -> Option<(String, String, String)> {
    let parts: Vec<String> = obj
        .0
        .iter()
        .filter_map(|p| p.as_ident().map(|id| id.value.clone()))
        .collect();
    let last = parts.last()?;
    let schema = if parts.len() >= 2 {
        parts[parts.len() - 2].to_ascii_lowercase()
    } else {
        String::new()
    };
    let norm_name = last.to_ascii_lowercase();
    let display = if parts.len() >= 2 {
        parts.join(".")
    } else {
        last.clone()
    };
    Some((schema, norm_name, display))
}

fn line_from_span(span: Span, fallback: u32) -> u32 {
    if span.start.line > 0 {
        u32::try_from(span.start.line).unwrap_or(u32::MAX)
    } else {
        fallback
    }
}

fn end_line_from_span(span: Span, start: u32) -> u32 {
    if span.end.line > 0 {
        u32::try_from(span.end.line).unwrap_or(u32::MAX).max(start)
    } else {
        start
    }
}

/// True when `src` contains Jinja / dbt template markers (`{{`, `{%`, `{#`) outside SQL
/// comments (`-- ...`, `/* ... */`) and single-quoted string literals.
fn contains_jinja_template(src: &str) -> bool {
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut in_single = false;
    let mut in_line_comment = false;
    let mut block_comment_depth: usize = 0;
    while i < bytes.len() {
        let b = bytes[i];
        let next = bytes.get(i + 1).copied();
        if in_line_comment {
            if b == b'\n' {
                in_line_comment = false;
            }
            i += 1;
            continue;
        }
        if block_comment_depth > 0 {
            if b == b'/' && next == Some(b'*') {
                block_comment_depth += 1;
                i += 2;
            } else if b == b'*' && next == Some(b'/') {
                block_comment_depth -= 1;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if in_single {
            if b == b'\'' {
                if next == Some(b'\'') {
                    i += 2;
                    continue;
                }
                in_single = false;
            }
            i += 1;
            continue;
        }
        match (b, next) {
            (b'-', Some(b'-')) => {
                in_line_comment = true;
                i += 2;
            }
            (b'/', Some(b'*')) => {
                block_comment_depth = 1;
                i += 2;
            }
            (b'\'', _) => {
                in_single = true;
                i += 1;
            }
            (b'{', Some(b'{' | b'%' | b'#')) => return true,
            _ => i += 1,
        }
    }
    false
}

/// Check if a trimmed SQL line starts a PostgreSQL `COPY ... FROM stdin;` data block.
fn starts_copy_from_stdin(trimmed: &str) -> bool {
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("copy ") && lower.contains(" from stdin") && lower.ends_with(';')
}

/// Extract a path argument following a directive (`\ir path`, `\i 'path'`, `.read path`, `SOURCE path;`).
fn parse_directive_path(rest: &str) -> Option<String> {
    let trimmed = rest.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return None;
    }
    let first_tok = if let Some(after) = trimmed.strip_prefix('\'') {
        after.split_once('\'').map_or(after, |(p, _)| p)
    } else if let Some(after) = trimmed.strip_prefix('"') {
        after.split_once('"').map_or(after, |(p, _)| p)
    } else {
        trimmed.split_whitespace().next().unwrap_or("")
    };
    let clean = strip_quotes(first_tok);
    (!clean.is_empty()).then(|| clean.to_string())
}

struct Preprocessed {
    clean: String,
    includes: Vec<SqlItem>,
}

/// Strip client meta-commands (`psql`, SQLite `.read`, MySQL `SOURCE`/`DELIMITER`, and `pg_dump`
/// `COPY ... FROM stdin` data blocks) into blank lines so exact 1-based line numbers are preserved
/// for `sqlparser` spans, while recording explicit file includes.
fn preprocess(src: &str) -> Preprocessed {
    let mut clean_lines: Vec<String> = Vec::new();
    let mut includes: Vec<SqlItem> = Vec::new();
    let mut in_copy_stdin = false;
    let mut custom_delim: Option<String> = None;

    for (idx, raw_line) in src.split('\n').enumerate() {
        let line_no = u32::try_from(idx + 1).unwrap_or(u32::MAX);
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim();

        if in_copy_stdin {
            if trimmed == "\\." {
                in_copy_stdin = false;
            }
            clean_lines.push(String::new());
            continue;
        }

        // PostgreSQL `psql` meta-commands (`\ir`, `\i`, `\restrict`, `\set`, `\connect`, ...)
        if let Some(after_bs) = trimmed.strip_prefix('\\') {
            let mut parts = after_bs.splitn(2, char::is_whitespace);
            let cmd = parts.next().unwrap_or("");
            let rest = parts.next().unwrap_or("");
            match cmd {
                "ir" | "include_relative" => {
                    if let Some(path) = parse_directive_path(rest) {
                        includes.push(SqlItem {
                            kind: SqlItemKind::IncludeRel,
                            schema: String::new(),
                            name: path,
                            line: line_no,
                        });
                    }
                }
                "i" | "include" => {
                    if let Some(path) = parse_directive_path(rest) {
                        includes.push(SqlItem {
                            kind: SqlItemKind::IncludeRoot,
                            schema: String::new(),
                            name: path,
                            line: line_no,
                        });
                    }
                }
                _ => {}
            }
            clean_lines.push(String::new());
            continue;
        }

        // SQLite CLI `.read <path>`
        if let Some(rest) = trimmed
            .strip_prefix(".read")
            .filter(|r| r.starts_with(char::is_whitespace))
        {
            if let Some(path) = parse_directive_path(rest) {
                includes.push(SqlItem {
                    kind: SqlItemKind::IncludeRoot,
                    schema: String::new(),
                    name: path,
                    line: line_no,
                });
            }
            clean_lines.push(String::new());
            continue;
        }

        // MySQL `SOURCE <path>` and `DELIMITER <tok>`
        let lower = trimmed.to_ascii_lowercase();
        if let Some(rest) = lower
            .strip_prefix("source")
            .filter(|r| r.starts_with(char::is_whitespace))
        {
            let raw_rest = &trimmed[trimmed.len() - rest.len()..];
            if let Some(path) = parse_directive_path(raw_rest) {
                includes.push(SqlItem {
                    kind: SqlItemKind::IncludeRoot,
                    schema: String::new(),
                    name: path,
                    line: line_no,
                });
            }
            clean_lines.push(String::new());
            continue;
        }
        if let Some(rest) = lower
            .strip_prefix("delimiter")
            .filter(|r| r.starts_with(char::is_whitespace))
        {
            let delim = rest.trim();
            custom_delim = (!delim.is_empty() && delim != ";").then(|| delim.to_string());
            clean_lines.push(String::new());
            continue;
        }

        if starts_copy_from_stdin(trimmed) {
            in_copy_stdin = true;
            clean_lines.push(line.to_string());
            continue;
        }

        if let Some(delim) = &custom_delim {
            if trimmed == delim.as_str() {
                clean_lines.push(";".to_string());
                continue;
            }
            if let Some(before) = line.trim_end().strip_suffix(delim.as_str()) {
                clean_lines.push(format!("{before};"));
                continue;
            }
        }

        clean_lines.push(line.to_string());
    }

    Preprocessed {
        clean: clean_lines.join("\n"),
        includes,
    }
}

struct ParsedStmt {
    stmt: Statement,
    start_line: u32,
    end_line: u32,
}

struct RecoveredVirtualTable {
    name: ObjectName,
    module_name: String,
    args_text: String,
    start_line: u32,
    end_line: u32,
}

struct ParseAttempt {
    statements: Vec<ParsedStmt>,
    virtual_tables: Vec<RecoveredVirtualTable>,
    ok_count: usize,
    err_count: usize,
    empty_tokens: bool,
}

fn dialect_impl(d: SqlDialect) -> Box<dyn Dialect> {
    match d {
        SqlDialect::Postgres | SqlDialect::Auto => Box::new(PostgreSqlDialect {}),
        SqlDialect::Sqlite => Box::new(SQLiteDialect {}),
        SqlDialect::Mysql => Box::new(MySqlDialect {}),
        SqlDialect::Bigquery => Box::new(BigQueryDialect {}),
        SqlDialect::Snowflake => Box::new(SnowflakeDialect {}),
        SqlDialect::Duckdb => Box::new(DuckDbDialect {}),
        SqlDialect::Mssql => Box::new(MsSqlDialect {}),
        SqlDialect::Clickhouse => Box::new(ClickHouseDialect {}),
        SqlDialect::Ansi => Box::new(AnsiDialect {}),
    }
}

fn has_meaningful_tokens(tokens: &[TokenWithSpan]) -> bool {
    tokens.iter().any(|t| {
        !matches!(
            t.token,
            Token::Whitespace(_) | Token::SemiColon | Token::EOF
        )
    })
}

fn line_u32(line: u64, fallback: u32) -> u32 {
    if line > 0 {
        u32::try_from(line).unwrap_or(u32::MAX)
    } else {
        fallback
    }
}

/// Skip tokens until the next top-level `;` (respecting `CASE`..`END`, `(...)`, and `BEGIN`..`END`
/// inside `CREATE`/`DO` statements so standalone `BEGIN;` transactions never leak depth), always
/// advancing at least one token so recovery strictly terminates, and return the skipped non-EOF
/// tokens.
fn recover_to_next_statement(parser: &mut Parser<'_>) -> Vec<TokenWithSpan> {
    let mut paren_depth: usize = 0;
    let mut block_depth: usize = 0;
    let mut seen_first = false;
    let mut allow_begin_block = false;
    let mut skipped: Vec<TokenWithSpan> = Vec::new();
    loop {
        let tok = parser.next_token();
        if !seen_first && !matches!(tok.token, Token::Whitespace(_) | Token::EOF) {
            seen_first = true;
            allow_begin_block = matches!(&tok.token, Token::Word(w) if matches!(w.keyword, Keyword::CREATE | Keyword::DO));
        }
        match &tok.token {
            Token::EOF => break,
            Token::LParen => {
                paren_depth += 1;
                skipped.push(tok);
            }
            Token::RParen => {
                paren_depth = paren_depth.saturating_sub(1);
                skipped.push(tok);
            }
            Token::Word(w) => {
                match w.keyword {
                    Keyword::CASE => block_depth += 1,
                    Keyword::BEGIN if allow_begin_block => block_depth += 1,
                    Keyword::END => block_depth = block_depth.saturating_sub(1),
                    _ => {}
                }
                skipped.push(tok);
            }
            Token::SemiColon if paren_depth == 0 && block_depth == 0 => break,
            _ => skipped.push(tok),
        }
    }
    skipped
}

fn non_ws_tokens(tokens: &[TokenWithSpan]) -> Vec<&TokenWithSpan> {
    tokens
        .iter()
        .filter(|t| !matches!(t.token, Token::Whitespace(_) | Token::EOF))
        .collect()
}

fn is_kw(tok: &TokenWithSpan, kw: Keyword) -> bool {
    matches!(&tok.token, Token::Word(w) if w.keyword == kw)
}

/// `sqlparser 0.64` does not parse `IF NOT EXISTS` inside `CREATE TRIGGER IF NOT EXISTS`.
/// Remove those three keyword tokens on a failed `CREATE ... TRIGGER IF NOT EXISTS` statement
/// and re-parse it with `sqlparser` so we obtain the full typed `Statement::CreateTrigger` AST.
fn try_reparse_trigger_if_not_exists(
    dialect: &dyn Dialect,
    stmt_tokens: &[TokenWithSpan],
) -> Option<Statement> {
    let sig = non_ws_tokens(stmt_tokens);
    if !sig.first().is_some_and(|t| is_kw(t, Keyword::CREATE)) {
        return None;
    }
    let trig_pos = sig.iter().position(|t| is_kw(t, Keyword::TRIGGER))?;
    if trig_pos + 3 >= sig.len()
        || !is_kw(sig[trig_pos + 1], Keyword::IF)
        || !is_kw(sig[trig_pos + 2], Keyword::NOT)
        || !is_kw(sig[trig_pos + 3], Keyword::EXISTS)
    {
        return None;
    }
    // Rebuild token slice skipping the IF, NOT, EXISTS tokens after TRIGGER.
    let mut patched: Vec<TokenWithSpan> = Vec::with_capacity(stmt_tokens.len());
    let mut seen_trigger = false;
    let mut skip_kws: usize = 0;
    for tok in stmt_tokens {
        if !seen_trigger && is_kw(tok, Keyword::TRIGGER) {
            seen_trigger = true;
            skip_kws = 3;
            patched.push(tok.clone());
            continue;
        }
        if skip_kws > 0 && !matches!(tok.token, Token::Whitespace(_)) {
            skip_kws -= 1;
            continue;
        }
        patched.push(tok.clone());
    }
    let mut sub = Parser::new(dialect).with_tokens_with_locations(patched);
    sub.parse_statement().ok()
}

/// `sqlparser 0.64`'s `parse_create_virtual_table` only accepts bare identifiers in `USING mod(...)`
/// and rejects SQLite FTS5 key=value options such as `content = 'symbols', tokenize = 'trigram'`.
fn try_recover_virtual_table(
    stmt_tokens: &[TokenWithSpan],
    start_line: u32,
    end_line: u32,
) -> Option<RecoveredVirtualTable> {
    let sig = non_ws_tokens(stmt_tokens);
    let mut i = 0;
    if !sig.get(i).is_some_and(|t| is_kw(t, Keyword::CREATE)) {
        return None;
    }
    i += 1;
    if sig
        .get(i)
        .is_some_and(|t| is_kw(t, Keyword::TEMP) || is_kw(t, Keyword::TEMPORARY))
    {
        i += 1;
    }
    if !sig.get(i).is_some_and(|t| is_kw(t, Keyword::VIRTUAL)) {
        return None;
    }
    i += 1;
    if !sig.get(i).is_some_and(|t| is_kw(t, Keyword::TABLE)) {
        return None;
    }
    i += 1;
    if sig.get(i).is_some_and(|t| is_kw(t, Keyword::IF))
        && sig.get(i + 1).is_some_and(|t| is_kw(t, Keyword::NOT))
        && sig.get(i + 2).is_some_and(|t| is_kw(t, Keyword::EXISTS))
    {
        i += 3;
    }
    let mut name_parts = Vec::new();
    while let Some(tok) = sig.get(i) {
        if let Token::Word(w) = &tok.token {
            name_parts.push(sqlparser::ast::ObjectNamePart::Identifier(
                w.to_ident(tok.span),
            ));
            i += 1;
            if sig.get(i).is_some_and(|t| t.token == Token::Period) {
                i += 1;
                continue;
            }
        }
        break;
    }
    if name_parts.is_empty() {
        return None;
    }
    if !sig.get(i).is_some_and(|t| is_kw(t, Keyword::USING)) {
        return None;
    }
    i += 1;
    let module_name = match &sig.get(i)?.token {
        Token::Word(w) => w.value.clone(),
        _ => return None,
    };
    i += 1;
    let args_text = if sig.get(i).is_some_and(|t| t.token == Token::LParen) {
        let mut depth = 0usize;
        let mut parts = Vec::new();
        for tok in &sig[i + 1..] {
            match tok.token {
                Token::LParen => {
                    depth += 1;
                    parts.push(tok.token.to_string());
                }
                Token::RParen => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                    parts.push(tok.token.to_string());
                }
                _ => parts.push(tok.token.to_string()),
            }
        }
        parts.join(" ")
    } else {
        String::new()
    };
    Some(RecoveredVirtualTable {
        name: ObjectName(name_parts),
        module_name,
        args_text,
        start_line,
        end_line,
    })
}

fn try_parse_with_dialect(dialect: &dyn Dialect, clean: &str) -> Option<ParseAttempt> {
    let tokens = Tokenizer::new(dialect, clean)
        .tokenize_with_location()
        .ok()?;
    if !has_meaningful_tokens(&tokens) {
        return Some(ParseAttempt {
            statements: Vec::new(),
            virtual_tables: Vec::new(),
            ok_count: 0,
            err_count: 0,
            empty_tokens: true,
        });
    }
    let mut parser = Parser::new(dialect).with_tokens_with_locations(tokens);
    let mut statements = Vec::new();
    let mut virtual_tables = Vec::new();
    let mut ok_count = 0usize;
    let mut err_count = 0usize;

    loop {
        while parser.consume_token(&Token::SemiColon) {}
        let first = parser.next_token();
        if first.token == Token::EOF {
            break;
        }
        let first_idx = parser.index() - 1;
        let start_line = line_u32(first.span.start.line, 1);
        parser.prev_token();
        match parser.parse_statement() {
            Ok(stmt) => {
                let end_line =
                    line_u32(parser.get_current_token().span.end.line, start_line).max(start_line);
                statements.push(ParsedStmt {
                    stmt,
                    start_line,
                    end_line,
                });
                ok_count += 1;
                let _ = parser.consume_token(&Token::SemiColon);
            }
            Err(_) => {
                while parser.index() > first_idx {
                    parser.prev_token();
                }
                let skipped = recover_to_next_statement(&mut parser);
                let end_line = skipped
                    .iter()
                    .rev()
                    .find(|t| t.span.end.line > 0)
                    .map_or(start_line, |t| line_u32(t.span.end.line, start_line))
                    .max(start_line);
                if let Some(stmt) = try_reparse_trigger_if_not_exists(dialect, &skipped) {
                    statements.push(ParsedStmt {
                        stmt,
                        start_line,
                        end_line,
                    });
                    ok_count += 1;
                } else if let Some(vt) = try_recover_virtual_table(&skipped, start_line, end_line) {
                    virtual_tables.push(vt);
                    ok_count += 1;
                } else {
                    err_count += 1;
                }
            }
        }
    }

    Some(ParseAttempt {
        statements,
        virtual_tables,
        ok_count,
        err_count,
        empty_tokens: false,
    })
}

fn parse_sql(clean: &str, dialect_cfg: SqlDialect) -> Option<ParseAttempt> {
    if dialect_cfg != SqlDialect::Auto {
        let d = dialect_impl(dialect_cfg);
        return try_parse_with_dialect(d.as_ref(), clean);
    }
    let candidates: Vec<Box<dyn Dialect>> = vec![
        Box::new(PostgreSqlDialect {}),
        Box::new(SQLiteDialect {}),
        Box::new(MySqlDialect {}),
        Box::new(BigQueryDialect {}),
        Box::new(SnowflakeDialect {}),
        Box::new(DuckDbDialect {}),
        Box::new(MsSqlDialect {}),
        Box::new(ClickHouseDialect {}),
        Box::new(GenericDialect {}),
    ];
    let mut best: Option<ParseAttempt> = None;
    for d in &candidates {
        let Some(attempt) = try_parse_with_dialect(d.as_ref(), clean) else {
            continue;
        };
        if attempt.empty_tokens || attempt.err_count == 0 {
            return Some(attempt);
        }
        let better = match &best {
            None => true,
            Some(prev) => {
                attempt.ok_count > prev.ok_count
                    || (attempt.ok_count == prev.ok_count && attempt.err_count < prev.err_count)
            }
        };
        if better {
            best = Some(attempt);
        }
    }
    best
}

fn format_table_skeleton(ct: &CreateTable) -> String {
    let temp = if ct.temporary { "TEMP " } else { "" };
    if ct.columns.is_empty() && ct.constraints.is_empty() {
        return format!("CREATE {temp}TABLE {};", ct.name);
    }
    let mut entries: Vec<String> = Vec::new();
    for col in &ct.columns {
        let mut parts = vec![col.name.to_string()];
        if col.data_type != DataType::Unspecified {
            parts.push(col.data_type.to_string());
        }
        for opt in &col.options {
            match &opt.option {
                ColumnOption::NotNull => parts.push("NOT NULL".to_string()),
                ColumnOption::PrimaryKey(_) => parts.push("PRIMARY KEY".to_string()),
                ColumnOption::Unique(_) => parts.push("UNIQUE".to_string()),
                ColumnOption::ForeignKey(fk) => {
                    if fk.referred_columns.is_empty() {
                        parts.push(format!("REFERENCES {}", fk.foreign_table));
                    } else {
                        let cols: Vec<String> = fk
                            .referred_columns
                            .iter()
                            .map(ToString::to_string)
                            .collect();
                        parts.push(format!(
                            "REFERENCES {}({})",
                            fk.foreign_table,
                            cols.join(", ")
                        ));
                    }
                }
                _ => {}
            }
        }
        entries.push(format!("  {}", parts.join(" ")));
    }
    for constraint in &ct.constraints {
        match constraint {
            TableConstraint::PrimaryKey(pk) => {
                let cols: Vec<String> = pk.columns.iter().map(ToString::to_string).collect();
                entries.push(format!("  PRIMARY KEY ({})", cols.join(", ")));
            }
            TableConstraint::ForeignKey(fk) => {
                let cols: Vec<String> = fk.columns.iter().map(ToString::to_string).collect();
                let target = if fk.referred_columns.is_empty() {
                    fk.foreign_table.to_string()
                } else {
                    let rcols: Vec<String> = fk
                        .referred_columns
                        .iter()
                        .map(ToString::to_string)
                        .collect();
                    format!("{}({})", fk.foreign_table, rcols.join(", "))
                };
                entries.push(format!(
                    "  FOREIGN KEY ({}) REFERENCES {target}",
                    cols.join(", ")
                ));
            }
            TableConstraint::Unique(u) => {
                let cols: Vec<String> = u.columns.iter().map(ToString::to_string).collect();
                entries.push(format!("  UNIQUE ({})", cols.join(", ")));
            }
            _ => {}
        }
    }
    format!(
        "CREATE {temp}TABLE {} (\n{}\n);",
        ct.name,
        entries.join(",\n")
    )
}

fn format_view_header(cv: &CreateView) -> String {
    let mat = if cv.materialized { "MATERIALIZED " } else { "" };
    if cv.columns.is_empty() {
        format!("CREATE {mat}VIEW {};", cv.name)
    } else {
        let cols: Vec<String> = cv.columns.iter().map(|c| c.name.to_string()).collect();
        format!("CREATE {mat}VIEW {} ({});", cv.name, cols.join(", "))
    }
}

fn format_function_header(cf: &CreateFunction) -> String {
    let temp = if cf.temporary { "TEMP " } else { "" };
    let args = cf
        .args
        .as_ref()
        .map(|list| {
            list.iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    let ret = cf
        .return_type
        .as_ref()
        .map(|r| format!(" RETURNS {r}"))
        .unwrap_or_default();
    format!("CREATE {temp}FUNCTION {}({args}){ret};", cf.name)
}

fn format_index_header(ci: &CreateIndex) -> String {
    let uniq = if ci.unique { "UNIQUE " } else { "" };
    let cols: Vec<String> = ci.columns.iter().map(ToString::to_string).collect();
    if let Some(name) = &ci.name {
        format!(
            "CREATE {uniq}INDEX {name} ON {} ({});",
            ci.table_name,
            cols.join(", ")
        )
    } else {
        format!(
            "CREATE {uniq}INDEX ON {} ({});",
            ci.table_name,
            cols.join(", ")
        )
    }
}

fn format_trigger_header(ct: &CreateTrigger) -> String {
    let period = ct
        .period
        .as_ref()
        .map(|p| format!(" {p}"))
        .unwrap_or_default();
    let events = if ct.events.is_empty() {
        String::new()
    } else {
        let evs: Vec<String> = ct.events.iter().map(ToString::to_string).collect();
        format!(" {}", evs.join(" OR "))
    };
    format!(
        "CREATE TRIGGER {}{period}{events} ON {};",
        ct.name, ct.table_name
    )
}

fn format_type_header(name: &ObjectName, repr: Option<&UserDefinedTypeRepresentation>) -> String {
    match repr {
        Some(UserDefinedTypeRepresentation::Enum { labels }) => {
            let vals: Vec<String> = labels.iter().map(ToString::to_string).collect();
            format!("CREATE TYPE {name} AS ENUM ({});", vals.join(", "))
        }
        Some(UserDefinedTypeRepresentation::Composite { attributes }) => {
            let fields: Vec<String> = attributes
                .iter()
                .map(|a| format!("{} {}", a.name, a.data_type))
                .collect();
            format!("CREATE TYPE {name} AS ({});", fields.join(", "))
        }
        Some(UserDefinedTypeRepresentation::Range { .. }) => {
            format!("CREATE TYPE {name} AS RANGE (...);")
        }
        _ => format!("CREATE TYPE {name};"),
    }
}

fn format_domain_header(cd: &CreateDomain) -> String {
    format!("CREATE DOMAIN {} AS {};", cd.name, cd.data_type)
}

fn format_policy_header(cp: &CreatePolicy) -> String {
    let cmd = cp
        .command
        .as_ref()
        .map(|c| format!(" FOR {c}"))
        .unwrap_or_default();
    format!("CREATE POLICY {} ON {}{cmd};", cp.name, cp.table_name)
}

struct RefCollector<'a> {
    /// Statement-level defined target `(schema, name)` to exclude from self-references.
    skip_target: Option<(String, String)>,
    stmt_line: u32,
    cte_scopes: Vec<HashSet<String>>,
    seen: BTreeSet<(String, String, u32)>,
    out: &'a mut Vec<SqlItem>,
}

impl RefCollector<'_> {
    fn record(&mut self, obj: &ObjectName, fallback_line: u32) {
        let Some((schema, name, _)) = split_object_name(obj) else {
            return;
        };
        if is_system_schema(&schema) {
            return;
        }
        if schema.is_empty()
            && (is_pseudo_relation(&name)
                || self.cte_scopes.iter().any(|scope| scope.contains(&name)))
        {
            return;
        }
        if let Some((skip_schema, skip_name)) = &self.skip_target
            && *skip_schema == schema
            && *skip_name == name
        {
            return;
        }
        let line = line_from_span(obj.span(), fallback_line);
        if self.seen.insert((schema.clone(), name.clone(), line)) {
            self.out.push(SqlItem {
                kind: SqlItemKind::Ref,
                schema,
                name,
                line,
            });
        }
    }

    fn record_data_type(&mut self, dt: &DataType, line: u32) {
        match dt {
            DataType::Custom(obj, _) => self.record(obj, line),
            DataType::Array(
                sqlparser::ast::ArrayElemTypeDef::AngleBracket(inner)
                | sqlparser::ast::ArrayElemTypeDef::SquareBracket(inner, _)
                | sqlparser::ast::ArrayElemTypeDef::Parenthesis(inner),
            ) => self.record_data_type(inner, line),
            _ => {}
        }
    }
}

impl Visitor for RefCollector<'_> {
    type Break = ();

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<Self::Break> {
        let mut names = HashSet::new();
        if let Some(with) = &query.with {
            for cte in &with.cte_tables {
                names.insert(cte.alias.name.value.to_ascii_lowercase());
            }
        }
        self.cte_scopes.push(names);
        ControlFlow::Continue(())
    }

    fn post_visit_query(&mut self, _query: &Query) -> ControlFlow<Self::Break> {
        self.cte_scopes.pop();
        ControlFlow::Continue(())
    }

    fn pre_visit_relation(&mut self, relation: &ObjectName) -> ControlFlow<Self::Break> {
        self.record(relation, self.stmt_line);
        ControlFlow::Continue(())
    }

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<Self::Break> {
        if let Expr::Function(func) = expr {
            self.record(&func.name, self.stmt_line);
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_statement(&mut self, statement: &Statement) -> ControlFlow<Self::Break> {
        let line = line_from_span(statement.span(), self.stmt_line);
        match statement {
            Statement::CreateTable(ct) => {
                for col in &ct.columns {
                    let col_line = line_from_span(col.span(), line);
                    self.record_data_type(&col.data_type, col_line);
                    for opt in &col.options {
                        if let ColumnOption::ForeignKey(fk) = &opt.option {
                            self.record(&fk.foreign_table, col_line);
                        }
                    }
                }
                for c in &ct.constraints {
                    if let TableConstraint::ForeignKey(fk) = c {
                        self.record(&fk.foreign_table, line);
                    }
                }
            }
            Statement::AlterTable(AlterTable {
                name, operations, ..
            }) => {
                self.record(name, line);
                for op in operations {
                    match op {
                        sqlparser::ast::AlterTableOperation::AddConstraint {
                            constraint: TableConstraint::ForeignKey(fk),
                            ..
                        } => self.record(&fk.foreign_table, line),
                        sqlparser::ast::AlterTableOperation::AddColumn { column_def, .. } => {
                            self.record_data_type(&column_def.data_type, line);
                            for opt in &column_def.options {
                                if let ColumnOption::ForeignKey(fk) = &opt.option {
                                    self.record(&fk.foreign_table, line);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            Statement::CreateTrigger(ct) => {
                self.record(&ct.table_name, line);
                if let Some(ref_tbl) = &ct.referenced_table_name {
                    self.record(ref_tbl, line);
                }
                if let Some(exec) = &ct.exec_body {
                    self.record(&exec.func_desc.name, line);
                }
            }
            Statement::CreatePolicy(cp) => {
                self.record(&cp.table_name, line);
            }
            Statement::CreateIndex(ci) => {
                self.record(&ci.table_name, line);
            }
            Statement::CreateDomain(cd) => {
                self.record_data_type(&cd.data_type, line);
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }
}

pub fn extract(src: &str, dialect_cfg: SqlDialect) -> Extracted {
    if contains_jinja_template(src) {
        return Extracted::unparsed("templated sql");
    }

    let prep = preprocess(src);
    let Some(attempt) = parse_sql(&prep.clean, dialect_cfg) else {
        return Extracted::unparsed("syntax error");
    };
    if !attempt.empty_tokens && attempt.ok_count == 0 && attempt.err_count > 0 {
        return Extracted::unparsed("syntax error");
    }

    let mut symbols: Vec<Symbol> = Vec::new();
    let mut sql_items: Vec<SqlItem> = prep.includes;
    let mut skel_parts: Vec<String> = Vec::new();
    let mut fallback_skel: Vec<String> = Vec::new();

    for vt in &attempt.virtual_tables {
        if let Some((schema, norm, display)) = split_object_name(&vt.name) {
            let sig = if vt.args_text.is_empty() {
                format!("CREATE VIRTUAL TABLE {} USING {};", vt.name, vt.module_name)
            } else {
                format!(
                    "CREATE VIRTUAL TABLE {} USING {}({});",
                    vt.name, vt.module_name, vt.args_text
                )
            };
            symbols.push(Symbol {
                name: display,
                kind: "table".to_string(),
                line: vt.start_line,
                end_line: vt.end_line,
                exported: true,
                signature: sig.clone(),
            });
            sql_items.push(SqlItem {
                kind: SqlItemKind::Def,
                schema,
                name: norm,
                line: vt.start_line,
            });
            skel_parts.push(sig);
        }
    }

    for parsed in &attempt.statements {
        let stmt = &parsed.stmt;
        let span = stmt.span();
        let line = line_from_span(span, parsed.start_line);
        let end_line = end_line_from_span(span, parsed.end_line.max(line));
        let mut skip_target: Option<(String, String)> = None;

        match stmt {
            Statement::CreateTable(ct) => {
                if let Some((schema, norm, display)) = split_object_name(&ct.name) {
                    let exported = !ct.temporary;
                    let skel = format_table_skeleton(ct);
                    let sig = format!(
                        "CREATE {}TABLE {}",
                        if ct.temporary { "TEMP " } else { "" },
                        ct.name
                    );
                    symbols.push(Symbol {
                        name: display,
                        kind: "table".to_string(),
                        line,
                        end_line,
                        exported,
                        signature: sig,
                    });
                    if exported {
                        sql_items.push(SqlItem {
                            kind: SqlItemKind::Def,
                            schema: schema.clone(),
                            name: norm.clone(),
                            line,
                        });
                        skel_parts.push(skel);
                    } else {
                        fallback_skel.push(skel);
                    }
                    skip_target = Some((schema, norm));
                }
            }
            Statement::CreateVirtualTable {
                name,
                module_name,
                module_args,
                ..
            } => {
                if let Some((schema, norm, display)) = split_object_name(name) {
                    let args: Vec<String> = module_args.iter().map(ToString::to_string).collect();
                    let sig = if args.is_empty() {
                        format!("CREATE VIRTUAL TABLE {name} USING {module_name};")
                    } else {
                        format!(
                            "CREATE VIRTUAL TABLE {name} USING {module_name}({});",
                            args.join(", ")
                        )
                    };
                    symbols.push(Symbol {
                        name: display,
                        kind: "table".to_string(),
                        line,
                        end_line,
                        exported: true,
                        signature: sig.clone(),
                    });
                    sql_items.push(SqlItem {
                        kind: SqlItemKind::Def,
                        schema: schema.clone(),
                        name: norm.clone(),
                        line,
                    });
                    skel_parts.push(sig);
                    skip_target = Some((schema, norm));
                }
            }
            Statement::CreateView(cv) => {
                if let Some((schema, norm, display)) = split_object_name(&cv.name) {
                    let kind = if cv.materialized {
                        "materialized_view"
                    } else {
                        "view"
                    };
                    let sig = format_view_header(cv);
                    symbols.push(Symbol {
                        name: display,
                        kind: kind.to_string(),
                        line,
                        end_line,
                        exported: true,
                        signature: sig.clone(),
                    });
                    sql_items.push(SqlItem {
                        kind: SqlItemKind::Def,
                        schema: schema.clone(),
                        name: norm.clone(),
                        line,
                    });
                    skel_parts.push(sig);
                    skip_target = Some((schema, norm));
                }
            }
            Statement::CreateFunction(cf) => {
                if let Some((schema, norm, display)) = split_object_name(&cf.name) {
                    let exported = !cf.temporary;
                    let sig = format_function_header(cf);
                    symbols.push(Symbol {
                        name: display,
                        kind: "function".to_string(),
                        line,
                        end_line,
                        exported,
                        signature: sig.clone(),
                    });
                    if exported {
                        sql_items.push(SqlItem {
                            kind: SqlItemKind::Def,
                            schema: schema.clone(),
                            name: norm.clone(),
                            line,
                        });
                        skel_parts.push(sig);
                    } else {
                        fallback_skel.push(sig);
                    }
                    skip_target = Some((schema, norm));
                }
            }
            Statement::CreateProcedure { name, params, .. } => {
                if let Some((schema, norm, display)) = split_object_name(name) {
                    let args = params
                        .as_ref()
                        .map(|list| {
                            list.iter()
                                .map(ToString::to_string)
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                        .unwrap_or_default();
                    let sig = format!("CREATE PROCEDURE {name}({args});");
                    symbols.push(Symbol {
                        name: display,
                        kind: "procedure".to_string(),
                        line,
                        end_line,
                        exported: true,
                        signature: sig.clone(),
                    });
                    sql_items.push(SqlItem {
                        kind: SqlItemKind::Def,
                        schema: schema.clone(),
                        name: norm.clone(),
                        line,
                    });
                    skel_parts.push(sig);
                    skip_target = Some((schema, norm));
                }
            }
            Statement::CreateType {
                name,
                representation,
            } => {
                if let Some((schema, norm, display)) = split_object_name(name) {
                    let sig = format_type_header(name, representation.as_ref());
                    symbols.push(Symbol {
                        name: display,
                        kind: "type".to_string(),
                        line,
                        end_line,
                        exported: true,
                        signature: sig.clone(),
                    });
                    sql_items.push(SqlItem {
                        kind: SqlItemKind::Def,
                        schema: schema.clone(),
                        name: norm.clone(),
                        line,
                    });
                    skel_parts.push(sig);
                    skip_target = Some((schema, norm));
                }
            }
            Statement::CreateDomain(cd) => {
                if let Some((schema, norm, display)) = split_object_name(&cd.name) {
                    let sig = format_domain_header(cd);
                    symbols.push(Symbol {
                        name: display,
                        kind: "type".to_string(),
                        line,
                        end_line,
                        exported: true,
                        signature: sig.clone(),
                    });
                    sql_items.push(SqlItem {
                        kind: SqlItemKind::Def,
                        schema: schema.clone(),
                        name: norm.clone(),
                        line,
                    });
                    skel_parts.push(sig);
                    skip_target = Some((schema, norm));
                }
            }
            Statement::CreateIndex(ci) => {
                if let Some(idx_name) = &ci.name
                    && let Some((_, _, display)) = split_object_name(idx_name)
                {
                    let sig = format_index_header(ci);
                    symbols.push(Symbol {
                        name: display,
                        kind: "index".to_string(),
                        line,
                        end_line,
                        exported: true,
                        signature: sig.clone(),
                    });
                    skel_parts.push(sig);
                }
            }
            Statement::CreateTrigger(ct) => {
                if let Some((_, _, display)) = split_object_name(&ct.name) {
                    let exported = !ct.temporary;
                    let sig = format_trigger_header(ct);
                    symbols.push(Symbol {
                        name: display,
                        kind: "trigger".to_string(),
                        line,
                        end_line,
                        exported,
                        signature: sig.clone(),
                    });
                    if exported {
                        skel_parts.push(sig);
                    } else {
                        fallback_skel.push(sig);
                    }
                }
            }
            Statement::CreateSequence {
                name, temporary, ..
            } => {
                if let Some((schema, norm, display)) = split_object_name(name) {
                    let exported = !temporary;
                    let sig = format!("CREATE SEQUENCE {name};");
                    symbols.push(Symbol {
                        name: display,
                        kind: "sequence".to_string(),
                        line,
                        end_line,
                        exported,
                        signature: sig.clone(),
                    });
                    if exported {
                        sql_items.push(SqlItem {
                            kind: SqlItemKind::Def,
                            schema: schema.clone(),
                            name: norm.clone(),
                            line,
                        });
                        skel_parts.push(sig);
                    } else {
                        fallback_skel.push(sig);
                    }
                    skip_target = Some((schema, norm));
                }
            }
            Statement::CreateSchema { schema_name, .. } => {
                let name_opt = match schema_name {
                    SchemaName::Simple(n) | SchemaName::NamedAuthorization(n, _) => {
                        split_object_name(n).map(|(_, _, d)| d)
                    }
                    SchemaName::UnnamedAuthorization(id) => Some(id.value.clone()),
                };
                if let Some(display) = name_opt {
                    let sig = format!("CREATE SCHEMA {schema_name};");
                    symbols.push(Symbol {
                        name: display,
                        kind: "schema".to_string(),
                        line,
                        end_line,
                        exported: true,
                        signature: sig.clone(),
                    });
                    skel_parts.push(sig);
                }
            }
            Statement::CreatePolicy(cp) => {
                let sig = format_policy_header(cp);
                symbols.push(Symbol {
                    name: cp.name.value.clone(),
                    kind: "policy".to_string(),
                    line,
                    end_line,
                    exported: true,
                    signature: sig.clone(),
                });
                skel_parts.push(sig);
            }
            _ => {}
        }

        let mut collector = RefCollector {
            skip_target,
            stmt_line: line,
            cte_scopes: Vec::new(),
            seen: BTreeSet::new(),
            out: &mut sql_items,
        };
        let _ = stmt.visit(&mut collector);
    }

    symbols.sort_by(|a, b| a.line.cmp(&b.line).then_with(|| a.name.cmp(&b.name)));

    let skel = if skel_parts.is_empty() {
        fallback_skel
    } else {
        skel_parts
    };
    let skeleton = (!skel.is_empty()).then(|| skel.join("\n"));

    Extracted {
        parsed: true,
        unparsed_reason: None,
        has_tests: false,
        symbols,
        imports: Vec::new(),
        skeleton,
        rust_items: Vec::new(),
        python_items: Vec::new(),
        go_items: Vec::new(),
        sql_items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_codemap_own_sqlite_schema_cleanly() {
        let src = include_str!("../schema.sql");
        let x = extract(src, SqlDialect::Auto);
        assert!(x.parsed, "unparsed: {:?}", x.unparsed_reason);
        let names: Vec<(&str, &str)> = x
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str()))
            .collect();
        for expected in [
            ("meta", "table"),
            ("files", "table"),
            ("symbols", "table"),
            ("symbols_fts", "table"),
            ("symbols_ai", "trigger"),
            ("symbols_ad", "trigger"),
            ("imports", "table"),
            ("sql_items", "table"),
            ("file_revs", "table"),
            ("hook_seen", "table"),
        ] {
            assert!(
                names.contains(&expected),
                "missing {expected:?} in {names:?}"
            );
        }
        let skel = x.skeleton.as_deref().unwrap();
        assert!(skel.contains("CREATE TABLE files"), "{skel}");
        assert!(skel.contains("CREATE VIRTUAL TABLE symbols_fts"), "{skel}");
        assert!(skel.contains("CREATE TRIGGER symbols_ai"), "{skel}");
    }

    #[test]
    fn postgres_plpgsql_policies_types_psql_includes_and_copy_stdin() {
        let src = "\
\\restrict abcdef123456
\\ir ./base.sql
\\i db/common.sql
CREATE TYPE status AS ENUM ('open', 'closed');
CREATE MATERIALIZED VIEW active_users AS SELECT id FROM users WHERE state = 'open';
CREATE OR REPLACE FUNCTION touch_updated() RETURNS trigger AS $$
BEGIN
  NEW.updated_at := now();
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;
CREATE POLICY users_read ON users FOR SELECT USING (true);
COPY users (id) FROM stdin;
1
2
\\.
\\unrestrict abcdef123456
";
        let x = extract(src, SqlDialect::Auto);
        assert!(x.parsed, "unparsed: {:?}", x.unparsed_reason);
        let syms: Vec<(&str, &str)> = x
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str()))
            .collect();
        assert!(syms.contains(&("status", "type")), "{syms:?}");
        assert!(
            syms.contains(&("active_users", "materialized_view")),
            "{syms:?}"
        );
        assert!(syms.contains(&("touch_updated", "function")), "{syms:?}");
        assert!(syms.contains(&("users_read", "policy")), "{syms:?}");

        assert!(x.sql_items.iter().any(|i| {
            i.kind == SqlItemKind::IncludeRel && i.name == "./base.sql" && i.line == 2
        }));
        assert!(x.sql_items.iter().any(|i| {
            i.kind == SqlItemKind::IncludeRoot && i.name == "db/common.sql" && i.line == 3
        }));
        // Line numbers stay exact after blanking psql meta-commands.
        let status_sym = x.symbols.iter().find(|s| s.name == "status").unwrap();
        assert_eq!(status_sym.line, 4);
    }

    #[test]
    fn cte_aliases_do_not_shadow_catalog_table_refs() {
        let src = "\
WITH users AS (
    SELECT id FROM raw_accounts
)
SELECT * FROM users JOIN orgs ON orgs.id = users.id;
";
        let x = extract(src, SqlDialect::Auto);
        assert!(x.parsed);
        let refs: Vec<&str> = x
            .sql_items
            .iter()
            .filter(|i| i.kind == SqlItemKind::Ref)
            .map(|i| i.name.as_str())
            .collect();
        assert!(refs.contains(&"raw_accounts"), "{refs:?}");
        assert!(refs.contains(&"orgs"), "{refs:?}");
        assert!(
            !refs.contains(&"users"),
            "CTE `users` must not emit a catalog ref: {refs:?}"
        );
    }

    #[test]
    fn statement_recovery_templated_sql_and_comment_only_files() {
        // Comment-only file must be parsed = true.
        let comment_only = extract("-- v0\n/* note */\n", SqlDialect::Auto);
        assert!(comment_only.parsed);
        assert!(comment_only.symbols.is_empty());

        // Jinja / dbt templated SQL is explicitly classified.
        let jinja = extract("SELECT * FROM {{ ref('orders') }}\n", SqlDialect::Auto);
        assert!(!jinja.parsed);
        assert_eq!(jinja.unparsed_reason.as_deref(), Some("templated sql"));

        // Completely invalid SQL is unparsed.
        let broken = extract("CREATE TABLE ((( ;", SqlDialect::Auto);
        assert!(!broken.parsed);
        assert_eq!(broken.unparsed_reason.as_deref(), Some("syntax error"));

        // One unrecognized statement does not discard valid DDL statements in the same file,
        // and standalone `BEGIN; ... COMMIT;` transactions do not swallow subsequent DDL.
        let mixed = extract(
            "BEGIN;\nCREATE TABLE alpha (id INT PRIMARY KEY);\nNOT VALID SQL SYNTAX HERE;\nCREATE TABLE beta (id INT REFERENCES alpha(id));\nCOMMIT;\n",
            SqlDialect::Auto,
        );
        assert!(mixed.parsed);
        let names: Vec<&str> = mixed.symbols.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["alpha", "beta"]);
    }
}
