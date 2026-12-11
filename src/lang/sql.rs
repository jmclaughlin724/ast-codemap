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
    keywords::Keyword,
    parser::Parser,
    tokenizer::{Location, Span, Token, TokenWithSpan, Tokenizer},
};

use crate::{
    inventory::{Extracted, ParseError, SqlItem, SqlItemKind, Symbol, SymbolKind},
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

/// The client that runs a dialect's scripts. It, not the parser, decides where a statement ends,
/// so a statement the parser rejects loses only itself.
#[derive(Clone, Copy)]
enum Client {
    /// `psql`: a statement ends at `;` outside parentheses and outside the `BEGIN … END` of
    /// `CREATE [OR REPLACE] FUNCTION|PROCEDURE` (`src/fe_utils/psqlscan.l`, the `";"` rule and
    /// `psqlscan_is_create_routine`). A backslash command runs to the end of its line (psql
    /// manual, "Meta-Commands": "the arguments of a meta-command cannot continue beyond the end of
    /// the line"). Dialects with no client of their own use these rules.
    Psql,
    /// `sqlite3`: a statement ends at `;`, and `CREATE [TEMP] TRIGGER` at `; END ;`
    /// (`sqlite3_complete`, `src/complete.c`). A dot-command starts at the left margin and is
    /// "entirely contained on a single input line" (`cli.html`).
    Sqlite3,
    /// `mysql`: a statement ends at the delimiter, `;` until a `DELIMITER` command changes it,
    /// "anywhere it occurs, except within quoted strings". A client command is first on its line
    /// and takes an optional `;` (`mysql-commands.html`).
    Mysql,
}

/// The `mysql` client's commands, from its `help` listing (`mysql-commands.html`); `?` is left
/// out because it is not a word.
const MYSQL_COMMANDS: [&str; 26] = [
    "clear",
    "connect",
    "delimiter",
    "edit",
    "ego",
    "exit",
    "go",
    "help",
    "nopager",
    "notee",
    "pager",
    "print",
    "prompt",
    "quit",
    "rehash",
    "source",
    "status",
    "system",
    "tee",
    "use",
    "charset",
    "warnings",
    "nowarning",
    "resetconnection",
    "query_attributes",
    "ssl_session_data_print",
];

/// The psql meta-commands that end the current query buffer, so the text before them on their
/// line is a statement: each command whose handler in `src/bin/psql/command.c` (postgres `master`
/// at `abb53b6`) returns `PSQL_CMD_SEND`, and `\watch`, which runs the buffer and then resets it.
const PSQL_BUFFER_COMMANDS: [&str; 16] = [
    "close_prepared",
    "crosstabview",
    "endpipeline",
    "flush",
    "flushrequest",
    "g",
    "gdesc",
    "getresults",
    "gexec",
    "gset",
    "gx",
    "parse",
    "sendpipeline",
    "startpipeline",
    "syncpipeline",
    "watch",
];

fn dialect_impl(d: SqlDialect) -> (Box<dyn Dialect>, Client) {
    match d {
        SqlDialect::Postgres | SqlDialect::Auto => (Box::new(PostgreSqlDialect {}), Client::Psql),
        SqlDialect::Sqlite => (Box::new(SQLiteDialect {}), Client::Sqlite3),
        SqlDialect::Mysql => (Box::new(MySqlDialect {}), Client::Mysql),
        SqlDialect::Bigquery => (Box::new(BigQueryDialect {}), Client::Psql),
        SqlDialect::Snowflake => (Box::new(SnowflakeDialect {}), Client::Psql),
        SqlDialect::Duckdb => (Box::new(DuckDbDialect {}), Client::Psql),
        SqlDialect::Mssql => (Box::new(MsSqlDialect {}), Client::Psql),
        SqlDialect::Clickhouse => (Box::new(ClickHouseDialect {}), Client::Psql),
        SqlDialect::Ansi => (Box::new(AnsiDialect {}), Client::Psql),
    }
}

/// The statements one dialect parsed, the ones it rejected, and how many client commands its
/// client recognized.
struct Parsed {
    statements: Vec<Statement>,
    errors: Vec<ParseError>,
    commands: usize,
}

fn is_whitespace(t: &TokenWithSpan) -> bool {
    matches!(t.token, Token::Whitespace(_))
}

/// The index of the first token at or after `i` that is not whitespace.
fn skip_whitespace(tokens: &[TokenWithSpan], i: usize) -> usize {
    tokens
        .iter()
        .skip(i)
        .position(|t| !is_whitespace(t))
        .map_or(tokens.len(), |p| i + p)
}

/// The index after `delimiter` when the tokens from `at` spell it. Tokens are contiguous and
/// whitespace is a token, so consecutive tokens are adjacent in the source.
fn delimiter_end(tokens: &[TokenWithSpan], at: usize, delimiter: &str) -> Option<usize> {
    let mut text = String::new();
    let mut i = at;
    while text.len() < delimiter.len() {
        let t = tokens.get(i).filter(|t| !is_whitespace(t))?;
        text.push_str(&t.token.to_string());
        i += 1;
    }
    (text == delimiter).then_some(i)
}

/// The index after a psql meta-command at `at` that ends the current query buffer. Its arguments
/// stop "at the end of the line, or when another unquoted backslash is found" (psql manual,
/// "Meta-Commands").
fn psql_buffer_command_end(tokens: &[TokenWithSpan], at: usize) -> Option<usize> {
    let backslash = tokens.get(at).filter(|t| t.token == Token::Backslash)?;
    match &tokens.get(at + 1)?.token {
        Token::Word(w)
            if w.quote_style.is_none() && PSQL_BUFFER_COMMANDS.contains(&w.value.as_str()) => {}
        _ => return None,
    }
    let line = backslash.span.start.line;
    let mut end = at + 2;
    for (i, t) in tokens.iter().enumerate().skip(at + 2) {
        if t.span.start.line != line || t.token == Token::Backslash {
            break;
        }
        if !is_whitespace(t) {
            end = i + 1;
        }
    }
    Some(end)
}

/// The index after the statement terminator at `at`, if one is there.
fn terminator_end(
    client: Client,
    tokens: &[TokenWithSpan],
    at: usize,
    delimiter: Option<&str>,
) -> Option<usize> {
    match (client, delimiter) {
        (_, Some(d)) => delimiter_end(tokens, at, d),
        (Client::Psql, None) => match tokens.get(at)?.token {
            Token::SemiColon => Some(at + 1),
            Token::Backslash => psql_buffer_command_end(tokens, at),
            _ => None,
        },
        (_, None) => (tokens.get(at)?.token == Token::SemiColon).then_some(at + 1),
    }
}

/// Splits each unquoted word after `from` that holds `delimiter`, up to the next `DELIMITER`
/// command, so that the delimiter is a token of its own. The mysql client "interprets instances of
/// the delimiter string as a statement delimiter anywhere it occurs, except within quoted strings"
/// (`mysql-commands.html`), while `MySqlDialect` reads `$` as part of a word, so `END$$` is one
/// token.
fn split_delimiter_words(tokens: &mut Vec<TokenWithSpan>, from: usize, delimiter: &str, src: &str) {
    let mut i = from;
    while i < tokens.len() {
        if client_command(Client::Mysql, tokens, i, src).is_some_and(|c| c.delimiter.is_some()) {
            return;
        }
        let pieces: Vec<String> = match &tokens[i].token {
            Token::Word(w)
                if w.quote_style.is_none()
                    && w.value != delimiter
                    && w.value.contains(delimiter) =>
            {
                let mut pieces = Vec::new();
                let mut rest = w.value.as_str();
                while let Some(at) = rest.find(delimiter) {
                    if at > 0 {
                        pieces.push(rest[..at].to_string());
                    }
                    pieces.push(delimiter.to_string());
                    rest = &rest[at + delimiter.len()..];
                }
                if !rest.is_empty() {
                    pieces.push(rest.to_string());
                }
                pieces
            }
            _ => {
                i += 1;
                continue;
            }
        };
        let start = tokens[i].span.start;
        let mut column = start.column;
        let replacement: Vec<TokenWithSpan> = pieces
            .iter()
            .map(|piece| {
                let width = u64::try_from(piece.chars().count()).unwrap_or(u64::MAX);
                let span = Span::new(
                    Location::new(start.line, column),
                    Location::new(start.line, column.saturating_add(width)),
                );
                column = column.saturating_add(width);
                TokenWithSpan {
                    token: Token::make_word(piece, None),
                    span,
                }
            })
            .collect();
        let added = replacement.len();
        tokens.splice(i..=i, replacement);
        i += added;
    }
}

/// `true` for an unquoted word that is `keyword`.
fn is_keyword(t: &TokenWithSpan, keyword: Keyword) -> bool {
    matches!(&t.token, Token::Word(w) if w.quote_style.is_none() && w.keyword == keyword)
}

/// The index after the end of the statement that starts at `start`, as the client finds it.
fn statement_end(
    client: Client,
    tokens: &[TokenWithSpan],
    start: usize,
    delimiter: Option<&str>,
) -> usize {
    let significant = (start..tokens.len()).filter(|&i| !is_whitespace(&tokens[i]));
    match (client, delimiter) {
        (_, Some(d)) => {
            for i in significant {
                if let Some(end) = delimiter_end(tokens, i, d) {
                    return end;
                }
            }
        }
        (Client::Mysql, None) => {
            for i in significant {
                if tokens[i].token == Token::SemiColon {
                    return i + 1;
                }
            }
        }
        (Client::Sqlite3, None) => {
            // `sqlite3_incomplete`'s transition table (`src/complete.c`), from the START state.
            // Token classes: SEMI, OTHER, EXPLAIN, CREATE, TEMP, TRIGGER, END (whitespace is
            // skipped).
            const TRANS: [[usize; 7]; 8] = [
                [1, 2, 3, 4, 2, 2, 2],
                [1, 2, 3, 4, 2, 2, 2],
                [1, 2, 2, 2, 2, 2, 2],
                [1, 3, 2, 4, 2, 2, 2],
                [1, 2, 2, 2, 4, 5, 2],
                [6, 5, 5, 5, 5, 5, 5],
                [6, 5, 5, 5, 5, 5, 7],
                [1, 5, 5, 5, 5, 5, 5],
            ];
            let mut state = 1;
            for i in significant {
                let t = &tokens[i];
                let class = if t.token == Token::SemiColon {
                    0
                } else if is_keyword(t, Keyword::EXPLAIN) {
                    2
                } else if is_keyword(t, Keyword::CREATE) {
                    3
                } else if is_keyword(t, Keyword::TEMP) || is_keyword(t, Keyword::TEMPORARY) {
                    4
                } else if is_keyword(t, Keyword::TRIGGER) {
                    5
                } else if is_keyword(t, Keyword::END) {
                    6
                } else {
                    1
                };
                state = TRANS[state][class];
                if class == 0 && state == 1 {
                    return i + 1;
                }
            }
        }
        (Client::Psql, None) => {
            let mut paren_depth = 0usize;
            let mut begin_depth = 0usize;
            // `psqlscan_record_initial_keyword`: the first words outside parentheses.
            let mut initial: Vec<String> = Vec::new();
            for i in significant {
                let t = &tokens[i];
                match &t.token {
                    Token::LParen => paren_depth += 1,
                    Token::RParen => paren_depth = paren_depth.saturating_sub(1),
                    Token::SemiColon if paren_depth == 0 && begin_depth == 0 => return i + 1,
                    Token::Backslash
                        if paren_depth == 0
                            && begin_depth == 0
                            && psql_buffer_command_end(tokens, i).is_some() =>
                    {
                        return i;
                    }
                    Token::Word(w) if w.quote_style.is_none() && paren_depth == 0 => {
                        if initial.len() < 4 {
                            initial.push(w.value.to_ascii_lowercase());
                        }
                        let routine = |w: Option<&String>| {
                            w.is_some_and(|w| w == "function" || w == "procedure")
                        };
                        // `psqlscan_is_create_routine`: CREATE [OR REPLACE] FUNCTION|PROCEDURE.
                        let in_routine = initial.first().is_some_and(|w| w == "create")
                            && (routine(initial.get(1))
                                || (initial.get(1).is_some_and(|w| w == "or")
                                    && initial.get(2).is_some_and(|w| w == "replace")
                                    && routine(initial.get(3))));
                        if in_routine {
                            match w.keyword {
                                Keyword::BEGIN => begin_depth += 1,
                                Keyword::CASE if begin_depth >= 1 => begin_depth += 1,
                                Keyword::END => begin_depth = begin_depth.saturating_sub(1),
                                _ => {}
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    tokens.len()
}

/// A client command at the start of a statement: the index after its line, and for `DELIMITER`
/// the delimiter it sets (`None` for `;`).
struct Command {
    end: usize,
    delimiter: Option<Option<String>>,
}

/// The `DELIMITER` argument in `line` after `command`: "For an unquoted argument, the delimiter is
/// read up to the first space or end of line. For a quoted argument, the delimiter is read up to
/// the matching quote on the line" (`mysql-commands.html`).
fn delimiter_argument(line: &str, command: &str) -> Option<Option<String>> {
    let text = line.trim_start();
    let rest = text.get(command.len()..)?.trim_start();
    let argument = match rest.chars().next() {
        Some(q @ ('\'' | '"' | '`')) => rest[1..].split(q).next().unwrap_or_default(),
        _ => rest.split(char::is_whitespace).next().unwrap_or_default(),
    };
    match argument {
        "" => None,
        ";" => Some(None),
        d => Some(Some(d.to_string())),
    }
}

/// The client command that starts at `start`, if the client has one there.
fn client_command(
    client: Client,
    tokens: &[TokenWithSpan],
    start: usize,
    src: &str,
) -> Option<Command> {
    let first = &tokens[start];
    let line = first.span.start.line;
    let end = (start..tokens.len())
        .filter(|&i| !is_whitespace(&tokens[i]))
        .take_while(|&i| tokens[i].span.start.line == line)
        .last()
        .map_or(start + 1, |i| i + 1);
    let first_on_line = tokens[..start]
        .iter()
        .rev()
        .find(|t| !is_whitespace(t))
        .is_none_or(|t| t.span.end.line < line);
    let source_line = || {
        let index = usize::try_from(line.checked_sub(1)?).ok()?;
        src.split('\n').nth(index)
    };
    let next_word = tokens.get(start + 1).and_then(|t| match &t.token {
        Token::Word(w) => Some(w.value.as_str()),
        _ => None,
    });
    let delimiter = match (client, &first.token) {
        (Client::Psql, Token::Backslash) => None,
        (Client::Sqlite3, Token::Period) if first.span.start.column == 1 => None,
        (Client::Mysql, Token::Backslash) if first_on_line => {
            if next_word == Some("d") {
                delimiter_argument(source_line()?, "\\d")
            } else {
                None
            }
        }
        (Client::Mysql, Token::Word(w))
            if first_on_line
                && w.quote_style.is_none()
                && MYSQL_COMMANDS.contains(&w.value.to_ascii_lowercase().as_str()) =>
        {
            if w.value.eq_ignore_ascii_case("delimiter") {
                delimiter_argument(source_line()?, "delimiter")
            } else {
                None
            }
        }
        _ => return None,
    };
    Some(Command { end, delimiter })
}

/// Move `parser` to `index`, the index after a token.
fn advance_to(parser: &mut Parser<'_>, index: usize) {
    while parser.index() < index {
        parser.next_token();
    }
}

/// Parse `src` one statement at a time, as `Parser::parse_statements` does, with each statement
/// ending where `client` ends it. A client command is skipped, and a statement the parser rejects
/// is recorded with its line and the parser's message. `Err` names why the file could not be read:
/// the dialect's tokenizer rejected it, or the statement loop stopped advancing.
fn parse_each(dialect: &dyn Dialect, client: Client, src: &str) -> Result<Parsed, String> {
    let mut tokens = Tokenizer::new(dialect, src)
        .tokenize_with_location()
        .map_err(|e| format!("sql tokenizer error: {e}"))?;
    let mut parser = Parser::new(dialect).with_tokens_with_locations(tokens.clone());
    let mut parsed = Parsed {
        statements: Vec::new(),
        errors: Vec::new(),
        commands: 0,
    };
    let mut delimiter: Option<String> = None;
    let mut previous_start = None;
    loop {
        while let Some(end) = terminator_end(
            client,
            &tokens,
            skip_whitespace(&tokens, parser.index()),
            delimiter.as_deref(),
        ) {
            advance_to(&mut parser, end);
        }
        // The index of the statement's first token, not of the whitespace before it.
        let first = parser.next_token();
        if first.token == Token::EOF {
            return Ok(parsed);
        }
        let start = parser.index() - 1;
        // A loop that returns to the same statement parses it forever and fills memory with its
        // errors, so the file is reported instead.
        if previous_start >= Some(start) {
            return Err(format!(
                "the statement loop did not advance past line {}",
                first.span.start.line
            ));
        }
        previous_start = Some(start);
        parser.prev_token();
        if let Some(command) = client_command(client, &tokens, start, src) {
            parsed.commands += 1;
            if let Some(d) = command.delimiter {
                if let Some(word_delimiter) = &d {
                    split_delimiter_words(&mut tokens, command.end, word_delimiter, src);
                    parser = Parser::new(dialect).with_tokens_with_locations(tokens.clone());
                }
                delimiter = d;
            }
            advance_to(&mut parser, command.end);
            continue;
        }
        let statement = parser.parse_statement().and_then(|statement| {
            let at = skip_whitespace(&tokens, parser.index());
            if at == tokens.len()
                || terminator_end(client, &tokens, at, delimiter.as_deref()).is_some()
            {
                Ok(statement)
            } else {
                parser.expected("end of statement", parser.peek_token())
            }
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
                advance_to(
                    &mut parser,
                    statement_end(client, &tokens, start, delimiter.as_deref()),
                );
            }
        }
    }
}

/// Parse with the configured dialect, or for `auto` with the first dialect that accepts every
/// statement, else the one that rejects the fewest. On a tie the dialect whose client recognized
/// more client commands wins, because a client command shows which client runs the script. `Err`
/// is the first dialect's reason when no dialect could read the file.
fn parse_statements(src: &str, dialect_cfg: SqlDialect) -> Result<Parsed, String> {
    if dialect_cfg != SqlDialect::Auto {
        let (dialect, client) = dialect_impl(dialect_cfg);
        return parse_each(dialect.as_ref(), client, src);
    }
    let dialects: [(Box<dyn Dialect>, Client); 4] = [
        (Box::new(PostgreSqlDialect {}), Client::Psql),
        (Box::new(SQLiteDialect {}), Client::Sqlite3),
        (Box::new(MySqlDialect {}), Client::Mysql),
        (Box::new(GenericDialect {}), Client::Psql),
    ];
    let mut best: Option<Parsed> = None;
    let mut first_failure: Option<String> = None;
    for (dialect, client) in &dialects {
        let parsed = match parse_each(dialect.as_ref(), *client, src) {
            Ok(parsed) => parsed,
            Err(reason) => {
                first_failure.get_or_insert(reason);
                continue;
            }
        };
        if parsed.errors.is_empty() {
            return Ok(parsed);
        }
        if best.as_ref().is_none_or(|b| {
            (parsed.errors.len(), std::cmp::Reverse(parsed.commands))
                < (b.errors.len(), std::cmp::Reverse(b.commands))
        }) {
            best = Some(parsed);
        }
    }
    best.ok_or_else(|| first_failure.unwrap_or_else(|| "no SQL dialect read the file".to_string()))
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
    let Parsed {
        statements, errors, ..
    } = match parse_statements(src, dialect_cfg) {
        Ok(parsed) => parsed,
        Err(reason) => return Extracted::unparsed(&reason),
    };
    // A file the parser rejected entirely is unparsed; the parser's message gives the line.
    if statements.is_empty()
        && let Some(first) = errors.first()
    {
        return Extracted::unparsed(&first.reason);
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
                        kind: SymbolKind::Table,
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
                        kind: SymbolKind::Table,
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
                        SymbolKind::MaterializedView
                    } else {
                        SymbolKind::View
                    };
                    symbols.push(Symbol {
                        name: display,
                        kind,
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
                        kind: SymbolKind::Function,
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
                        kind: SymbolKind::Procedure,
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
                        kind: SymbolKind::Type,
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
                        kind: SymbolKind::Type,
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
                        kind: SymbolKind::Index,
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
                        kind: SymbolKind::Trigger,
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
                        kind: SymbolKind::Sequence,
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
                        kind: SymbolKind::Schema,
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
                    kind: SymbolKind::Policy,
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
            .map(|s| (s.name.as_str(), <&'static str>::from(s.kind)))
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

    /// `(name, line)` of each symbol, and the lines of the rejected statements.
    fn outline(x: &Extracted) -> (Vec<(&str, u32)>, Vec<u32>) {
        (
            x.symbols
                .iter()
                .map(|s| (s.name.as_str(), s.line))
                .collect(),
            x.parse_errors.iter().map(|e| e.line).collect(),
        )
    }

    fn refs(x: &Extracted) -> Vec<&str> {
        x.sql_items
            .iter()
            .filter(|i| i.kind == SqlItemKind::Ref)
            .map(|i| i.name.as_str())
            .collect()
    }

    #[test]
    fn a_psql_backslash_command_ends_at_its_line() -> Result<()> {
        let src = "\
CREATE TABLE a (id INTEGER);
\\ir b.sql
CREATE TABLE c (id INTEGER);
";
        for dialect in [SqlDialect::Postgres, SqlDialect::Auto] {
            let x = extract(src, dialect);
            if outline(&x) != (vec![("a", 1), ("c", 3)], vec![]) {
                bail!("{dialect}: unexpected outline {:?}", outline(&x));
            }
        }
        Ok(())
    }

    #[test]
    fn a_rejected_psql_routine_ends_after_its_body() -> Result<()> {
        let src = "\
CREATE FUNCTION f() RETURNS int LANGUAGE sql NOT_AN_OPTION BEGIN ATOMIC
  SELECT id FROM t1;
  SELECT id FROM t2;
END;
CREATE TABLE after_fn (id INTEGER);
";
        let x = extract(src, SqlDialect::Postgres);
        if outline(&x) != (vec![("after_fn", 5)], vec![1]) {
            bail!("unexpected outline {:?}", outline(&x));
        }
        if refs(&x).contains(&"t2") {
            bail!(
                "the routine body was indexed as its own statement: {:?}",
                refs(&x)
            );
        }
        Ok(())
    }

    #[test]
    fn sqlite_dot_commands_and_a_rejected_trigger_end_where_sqlite3_ends_them() -> Result<()> {
        let src = "\
CREATE TABLE a (id INTEGER);
.read other.sql
CREATE TRIGGER IF NOT EXISTS t AFTER INSERT ON a BEGIN
  INSERT INTO log(id) VALUES (new.id);
  DELETE FROM queue WHERE id = new.id;
END;
CREATE TABLE after_trigger (id INTEGER);
";
        for dialect in [SqlDialect::Sqlite, SqlDialect::Auto] {
            let x = extract(src, dialect);
            if outline(&x) != (vec![("a", 1), ("after_trigger", 7)], vec![3]) {
                bail!("{dialect}: unexpected outline {:?}", outline(&x));
            }
            if refs(&x).contains(&"queue") {
                bail!("{dialect}: the trigger body was indexed as its own statement");
            }
        }
        Ok(())
    }

    #[test]
    fn mysql_client_commands_and_delimiter_end_statements_where_mysql_does() -> Result<()> {
        let src = "\
source other.sql
CREATE TABLE s (id INTEGER);
DELIMITER //
CREATE PROCEDURE p() BEGIN SELECT id FROM t1; SELECT id FROM t2; END //
DELIMITER ;
CREATE TABLE after_delimiter (id INTEGER);
";
        for dialect in [SqlDialect::Mysql, SqlDialect::Auto] {
            let x = extract(src, dialect);
            let (symbols, errors) = outline(&x);
            if !symbols.contains(&("s", 2)) || !symbols.contains(&("after_delimiter", 6)) {
                bail!("{dialect}: unexpected symbols {symbols:?}");
            }
            // The procedure is one statement: parsed, or rejected as a whole at line 4.
            if !(symbols.contains(&("p", 4)) && errors.is_empty()) && errors != [4] {
                bail!("{dialect}: the procedure was split: {symbols:?}, errors {errors:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn a_mysql_delimiter_ends_a_statement_inside_a_word() -> Result<()> {
        let src = "\
DELIMITER $$
CREATE PROCEDURE p() BEGIN SELECT id FROM t1; END$$
DELIMITER ;
CREATE TABLE after_dollar (id INTEGER);
";
        for dialect in [SqlDialect::Mysql, SqlDialect::Auto] {
            let x = extract(src, dialect);
            let (symbols, errors) = outline(&x);
            if !symbols.contains(&("after_dollar", 4)) {
                bail!(
                    "{dialect}: the table after `END$$` was lost: {symbols:?}, errors {errors:?}, unparsed {:?}",
                    x.unparsed_reason
                );
            }
            // The procedure is one statement: parsed, or rejected as a whole at line 2.
            if !(symbols.contains(&("p", 2)) && errors.is_empty()) && errors != [2] {
                bail!("{dialect}: the procedure was split: {symbols:?}, errors {errors:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn a_psql_buffer_command_ends_the_statement_before_it() -> Result<()> {
        let src = "\
SELECT count(*) AS n FROM t1 \\gset
CREATE TABLE after_gset (id INTEGER);
SELECT id FROM t2
\\g
CREATE TABLE after_g (id INTEGER);
";
        for dialect in [SqlDialect::Postgres, SqlDialect::Auto] {
            let x = extract(src, dialect);
            if outline(&x) != (vec![("after_gset", 2), ("after_g", 5)], vec![]) {
                bail!(
                    "{dialect}: unexpected outline {:?}, unparsed {:?}",
                    outline(&x),
                    x.unparsed_reason
                );
            }
            if !refs(&x).contains(&"t1") || !refs(&x).contains(&"t2") {
                bail!(
                    "{dialect}: a statement before a buffer command lost its refs: {:?}",
                    refs(&x)
                );
            }
        }
        Ok(())
    }

    #[test]
    fn a_file_the_tokenizer_rejects_names_the_tokenizer_error() -> Result<()> {
        let x = extract("SELECT 'unterminated\n", SqlDialect::Postgres);
        let reason = x.unparsed_reason.unwrap_or_default();
        if x.parsed || !reason.starts_with("sql tokenizer error:") || !reason.contains("Line: 1") {
            bail!("expected a tokenizer error with its line, got {reason:?}");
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
            .map(|s| (s.name.as_str(), <&'static str>::from(s.kind)))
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
        let reason = broken.unparsed_reason.as_deref().unwrap_or_default();
        if broken.parsed || !reason.starts_with("sql parser error:") || !reason.contains("Line: 1")
        {
            bail!("expected the parser's error with its line for invalid SQL: {reason:?}");
        }
        Ok(())
    }
}
