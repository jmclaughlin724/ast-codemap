//! SQL AST extraction via upstream `sqlparser` (`Parser::parse_statement`, `ast::Visit`, `Statement::to_string`).
//!
//! Extracts DDL symbols (`table`, `view`, `materialized_view`, `function`, `procedure`, `type`,
//! `trigger`, `index`, `sequence`, `schema`, `policy`), upstream `Statement::to_string()` skeletons,
//! catalog definitions (`Def`), and CTE-scope-aware catalog object references (`Ref`) for
//! `resolve::sql`.

use std::{
    collections::{BTreeSet, HashSet},
    ops::ControlFlow,
};

use sqlparser::{
    ast::{
        AlterTable, ColumnOption, DataType, Expr, ObjectName, Query, SchemaName, Spanned,
        Statement, TableConstraint, Visit, Visitor,
    },
    dialect::{
        AnsiDialect, BigQueryDialect, ClickHouseDialect, Dialect, DuckDbDialect, GenericDialect,
        MsSqlDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect, SnowflakeDialect,
    },
    parser::Parser,
    tokenizer::{Span, Token},
};

use crate::{
    inventory::{Extracted, ParseError, SqlItem, SqlItemKind, Symbol},
    repo::SqlDialect,
};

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

/// The statements one dialect parsed, and the ones it rejected.
struct Parsed {
    statements: Vec<Statement>,
    errors: Vec<ParseError>,
}

/// Parse `src` one statement at a time, as `Parser::parse_statements` does, but go on after a
/// statement the parser rejects: record its line and the parser's message, and continue after the
/// statement's first `;`. `None` when the dialect's tokenizer rejects the file.
fn parse_each(dialect: &dyn Dialect, src: &str) -> Option<Parsed> {
    let mut parser = Parser::new(dialect).try_with_sql(src).ok()?;
    let mut parsed = Parsed {
        statements: Vec::new(),
        errors: Vec::new(),
    };
    loop {
        while parser.consume_token(&Token::SemiColon) {}
        // The index of the statement's first token, not of the whitespace before it, so the
        // rewind after a rejection stops at this statement and not at the previous `;`.
        let first = parser.next_token();
        if first.token == Token::EOF {
            return Some(parsed);
        }
        let start = parser.index() - 1;
        parser.prev_token();
        // A statement ends at `;` or at the end of the input, as in `parse_statements`.
        let statement =
            parser
                .parse_statement()
                .and_then(|statement| match parser.peek_token().token {
                    Token::SemiColon | Token::EOF => Ok(statement),
                    _ => parser.expected("end of statement", parser.peek_token()),
                });
        match statement {
            Ok(statement) => parsed.statements.push(statement),
            Err(e) => {
                parsed.errors.push(ParseError {
                    line: line_from_span(first.span, 1),
                    reason: e.to_string(),
                });
                while parser.index() > start {
                    parser.prev_token();
                }
                while !matches!(parser.next_token().token, Token::SemiColon | Token::EOF) {}
            }
        }
    }
}

/// Parse with the configured dialect, or for `auto` with the first dialect that accepts every
/// statement, else the one that rejects the fewest.
fn parse_statements(src: &str, dialect_cfg: SqlDialect) -> Option<Parsed> {
    if dialect_cfg != SqlDialect::Auto {
        return parse_each(dialect_impl(dialect_cfg).as_ref(), src);
    }
    let dialects: [Box<dyn Dialect>; 4] = [
        Box::new(PostgreSqlDialect {}),
        Box::new(SQLiteDialect {}),
        Box::new(MySqlDialect {}),
        Box::new(GenericDialect {}),
    ];
    let mut best: Option<Parsed> = None;
    for dialect in &dialects {
        let Some(parsed) = parse_each(dialect.as_ref(), src) else {
            continue;
        };
        if parsed.errors.is_empty() {
            return Some(parsed);
        }
        if best
            .as_ref()
            .is_none_or(|b| parsed.errors.len() < b.errors.len())
        {
            best = Some(parsed);
        }
    }
    best
}

struct RefCollector<'a> {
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
        if schema.is_empty() && self.cte_scopes.iter().any(|scope| scope.contains(&name)) {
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
    let Some(Parsed { statements, errors }) = parse_statements(src, dialect_cfg) else {
        return Extracted::unparsed("syntax error");
    };
    if statements.is_empty() && !errors.is_empty() {
        return Extracted::unparsed("syntax error");
    }

    let mut symbols: Vec<Symbol> = Vec::new();
    let mut sql_items: Vec<SqlItem> = Vec::new();
    let mut skel_parts: Vec<String> = Vec::new();
    let mut fallback_skel: Vec<String> = Vec::new();

    for stmt in &statements {
        let span = stmt.span();
        let line = line_from_span(span, 1);
        let end_line = end_line_from_span(span, line);
        let rendered = stmt.to_string();
        let mut skip_target: Option<(String, String)> = None;

        match stmt {
            Statement::CreateTable(ct) => {
                if let Some((schema, norm, display)) = split_object_name(&ct.name) {
                    let exported = !ct.temporary;
                    symbols.push(Symbol {
                        name: display,
                        kind: "table".to_string(),
                        line,
                        end_line,
                        exported,
                        signature: rendered.clone(),
                    });
                    if exported {
                        sql_items.push(SqlItem {
                            kind: SqlItemKind::Def,
                            schema: schema.clone(),
                            name: norm.clone(),
                            line,
                        });
                        skel_parts.push(rendered);
                    } else {
                        fallback_skel.push(rendered);
                    }
                    skip_target = Some((schema, norm));
                }
            }
            Statement::CreateVirtualTable { name, .. } => {
                if let Some((schema, norm, display)) = split_object_name(name) {
                    symbols.push(Symbol {
                        name: display,
                        kind: "table".to_string(),
                        line,
                        end_line,
                        exported: true,
                        signature: rendered.clone(),
                    });
                    sql_items.push(SqlItem {
                        kind: SqlItemKind::Def,
                        schema: schema.clone(),
                        name: norm.clone(),
                        line,
                    });
                    skel_parts.push(rendered);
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
                    symbols.push(Symbol {
                        name: display,
                        kind: kind.to_string(),
                        line,
                        end_line,
                        exported: true,
                        signature: rendered.clone(),
                    });
                    sql_items.push(SqlItem {
                        kind: SqlItemKind::Def,
                        schema: schema.clone(),
                        name: norm.clone(),
                        line,
                    });
                    skel_parts.push(rendered);
                    skip_target = Some((schema, norm));
                }
            }
            Statement::CreateFunction(cf) => {
                if let Some((schema, norm, display)) = split_object_name(&cf.name) {
                    let exported = !cf.temporary;
                    symbols.push(Symbol {
                        name: display,
                        kind: "function".to_string(),
                        line,
                        end_line,
                        exported,
                        signature: rendered.clone(),
                    });
                    if exported {
                        sql_items.push(SqlItem {
                            kind: SqlItemKind::Def,
                            schema: schema.clone(),
                            name: norm.clone(),
                            line,
                        });
                        skel_parts.push(rendered);
                    } else {
                        fallback_skel.push(rendered);
                    }
                    skip_target = Some((schema, norm));
                }
            }
            Statement::CreateProcedure { name, .. } => {
                if let Some((schema, norm, display)) = split_object_name(name) {
                    symbols.push(Symbol {
                        name: display,
                        kind: "procedure".to_string(),
                        line,
                        end_line,
                        exported: true,
                        signature: rendered.clone(),
                    });
                    sql_items.push(SqlItem {
                        kind: SqlItemKind::Def,
                        schema: schema.clone(),
                        name: norm.clone(),
                        line,
                    });
                    skel_parts.push(rendered);
                    skip_target = Some((schema, norm));
                }
            }
            Statement::CreateType { name, .. } => {
                if let Some((schema, norm, display)) = split_object_name(name) {
                    symbols.push(Symbol {
                        name: display,
                        kind: "type".to_string(),
                        line,
                        end_line,
                        exported: true,
                        signature: rendered.clone(),
                    });
                    sql_items.push(SqlItem {
                        kind: SqlItemKind::Def,
                        schema: schema.clone(),
                        name: norm.clone(),
                        line,
                    });
                    skel_parts.push(rendered);
                    skip_target = Some((schema, norm));
                }
            }
            Statement::CreateDomain(cd) => {
                if let Some((schema, norm, display)) = split_object_name(&cd.name) {
                    symbols.push(Symbol {
                        name: display,
                        kind: "type".to_string(),
                        line,
                        end_line,
                        exported: true,
                        signature: rendered.clone(),
                    });
                    sql_items.push(SqlItem {
                        kind: SqlItemKind::Def,
                        schema: schema.clone(),
                        name: norm.clone(),
                        line,
                    });
                    skel_parts.push(rendered);
                    skip_target = Some((schema, norm));
                }
            }
            Statement::CreateIndex(ci) => {
                if let Some(idx_name) = &ci.name
                    && let Some((_, _, display)) = split_object_name(idx_name)
                {
                    symbols.push(Symbol {
                        name: display,
                        kind: "index".to_string(),
                        line,
                        end_line,
                        exported: true,
                        signature: rendered.clone(),
                    });
                    skel_parts.push(rendered);
                }
            }
            Statement::CreateTrigger(ct) => {
                if let Some((_, _, display)) = split_object_name(&ct.name) {
                    let exported = !ct.temporary;
                    // sqlparser gives `CREATE TRIGGER` an empty span (`ast/spans.rs`), so the line
                    // comes from the trigger name's tokens.
                    let line = line_from_span(ct.name.span(), line);
                    symbols.push(Symbol {
                        name: display,
                        kind: "trigger".to_string(),
                        line,
                        end_line: end_line.max(line),
                        exported,
                        signature: rendered.clone(),
                    });
                    if exported {
                        skel_parts.push(rendered);
                    } else {
                        fallback_skel.push(rendered);
                    }
                }
            }
            Statement::CreateSequence {
                name, temporary, ..
            } => {
                if let Some((schema, norm, display)) = split_object_name(name) {
                    let exported = !temporary;
                    symbols.push(Symbol {
                        name: display,
                        kind: "sequence".to_string(),
                        line,
                        end_line,
                        exported,
                        signature: rendered.clone(),
                    });
                    if exported {
                        sql_items.push(SqlItem {
                            kind: SqlItemKind::Def,
                            schema: schema.clone(),
                            name: norm.clone(),
                            line,
                        });
                        skel_parts.push(rendered);
                    } else {
                        fallback_skel.push(rendered);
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
                    symbols.push(Symbol {
                        name: display,
                        kind: "schema".to_string(),
                        line,
                        end_line,
                        exported: true,
                        signature: rendered.clone(),
                    });
                    skel_parts.push(rendered);
                }
            }
            Statement::CreatePolicy(cp) => {
                symbols.push(Symbol {
                    name: cp.name.value.clone(),
                    kind: "policy".to_string(),
                    line,
                    end_line,
                    exported: true,
                    signature: rendered.clone(),
                });
                skel_parts.push(rendered);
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
        parse_errors: errors,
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
    use anyhow::{Result, bail};

    use super::*;

    #[test]
    fn parses_postgres_ddl_types_views_functions_and_policies() -> Result<()> {
        let src = "\
CREATE TYPE status AS ENUM ('open', 'closed');
CREATE MATERIALIZED VIEW active_users AS SELECT id FROM users WHERE state = 'open';
CREATE OR REPLACE FUNCTION touch_updated() RETURNS trigger AS $$
BEGIN
  NEW.updated_at := now();
  RETURN NEW;
END;
$$ LANGUAGE plpgsql;
CREATE POLICY users_read ON users FOR SELECT USING (true);
";
        let x = extract(src, SqlDialect::Auto);
        if !x.parsed {
            bail!("expected parsed SQL, got: {:?}", x.unparsed_reason);
        }
        let syms: Vec<(&str, &str)> = x
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str()))
            .collect();
        for expected in [
            ("status", "type"),
            ("active_users", "materialized_view"),
            ("touch_updated", "function"),
            ("users_read", "policy"),
        ] {
            if !syms.contains(&expected) {
                bail!("missing {expected:?} in {syms:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn cte_aliases_do_not_shadow_catalog_table_refs() -> Result<()> {
        let src = "\
WITH users AS (
    SELECT id FROM raw_accounts
)
SELECT * FROM users JOIN orgs ON orgs.id = users.id;
";
        let x = extract(src, SqlDialect::Auto);
        if !x.parsed {
            bail!("expected parsed CTE query");
        }
        let refs: Vec<&str> = x
            .sql_items
            .iter()
            .filter(|i| i.kind == SqlItemKind::Ref)
            .map(|i| i.name.as_str())
            .collect();
        if !refs.contains(&"raw_accounts") || !refs.contains(&"orgs") {
            bail!("missing expected refs: {refs:?}");
        }
        if refs.contains(&"users") {
            bail!("CTE `users` must not emit a catalog ref: {refs:?}");
        }
        Ok(())
    }

    #[test]
    fn keeps_the_statements_around_one_the_parser_rejects() -> Result<()> {
        let src = "\
CREATE TABLE a (id INTEGER);
CREATE VIRTUAL TABLE f USING fts5(name, content = 'a');
CREATE TABLE b (id INTEGER REFERENCES a(id));
";
        let x = extract(src, SqlDialect::Auto);
        if !x.parsed {
            bail!("expected the file to parse, got: {:?}", x.unparsed_reason);
        }
        let lines: Vec<(&str, u32)> = x
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.line))
            .collect();
        if lines != [("a", 1), ("b", 3)] {
            bail!("unexpected symbols: {lines:?}");
        }
        if x.parse_errors.len() != 1
            || x.parse_errors[0].line != 2
            || x.parse_errors[0].reason.is_empty()
        {
            bail!(
                "expected one rejected statement on line 2: {:?}",
                x.parse_errors
            );
        }
        if !x
            .sql_items
            .iter()
            .any(|i| i.kind == SqlItemKind::Ref && i.name == "a")
        {
            bail!(
                "the statement after the rejected one lost its reference: {:?}",
                x.sql_items
            );
        }
        Ok(())
    }

    #[test]
    fn parses_codemap_own_index_schema() -> Result<()> {
        let src = include_str!("../schema.sql");
        let x = extract(src, SqlDialect::Auto);
        if !x.parsed {
            bail!("src/schema.sql did not parse: {:?}", x.unparsed_reason);
        }
        let names: Vec<(&str, &str)> = x
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.kind.as_str()))
            .collect();
        for expected in [
            ("files", "table"),
            ("parse_errors", "table"),
            ("symbols_ai", "trigger"),
            ("symbols_ad", "trigger"),
            ("hook_seen", "table"),
        ] {
            if !names.contains(&expected) {
                bail!("missing {expected:?} in {names:?}");
            }
        }
        // sqlparser 0.64 reads FTS5 module arguments as a column list (`parse_create_virtual_table`),
        // so the one statement it may reject is the virtual table.
        let source_lines: Vec<&str> = src.lines().collect();
        for e in &x.parse_errors {
            let text = usize::try_from(e.line)
                .ok()
                .and_then(|l| source_lines.get(l.saturating_sub(1)))
                .ok_or_else(|| anyhow::anyhow!("no line {}", e.line))?;
            if !text.starts_with("CREATE VIRTUAL TABLE") {
                bail!("unexpected rejected statement at line {}: {text}", e.line);
            }
        }
        Ok(())
    }

    #[test]
    fn triggers_start_on_their_own_line() -> Result<()> {
        let src = "\
CREATE TABLE a (id INTEGER);
CREATE TABLE b (id INTEGER);
CREATE TRIGGER t1 AFTER INSERT ON a BEGIN
    INSERT INTO b(id) VALUES (new.id);
END;
CREATE TRIGGER t2 AFTER DELETE ON a BEGIN
    DELETE FROM b WHERE id = old.id;
END;
";
        let x = extract(src, SqlDialect::Auto);
        let lines: Vec<(&str, u32)> = x
            .symbols
            .iter()
            .map(|s| (s.name.as_str(), s.line))
            .collect();
        if lines != [("a", 1), ("b", 2), ("t1", 3), ("t2", 6)] {
            bail!("unexpected symbol lines: {lines:?}");
        }
        Ok(())
    }

    #[test]
    fn reports_invalid_sql_and_comment_only_files() -> Result<()> {
        let comment_only = extract("-- v0\n/* note */\n", SqlDialect::Auto);
        if !comment_only.parsed || !comment_only.symbols.is_empty() {
            bail!("expected empty parsed result for comment-only SQL");
        }
        let broken = extract("CREATE TABLE ((( ;", SqlDialect::Auto);
        if broken.parsed || broken.unparsed_reason.as_deref() != Some("syntax error") {
            bail!(
                "expected syntax error for invalid SQL: {:?}",
                broken.unparsed_reason
            );
        }
        Ok(())
    }
}
