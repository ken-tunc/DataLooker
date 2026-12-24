//! Keeps the columns a reader hid from agents out of an agent's statement.
//!
//! As on PostgreSQL, a table that has one is replaced where the statement names
//! it by a query of its other columns. There is no parser for BigQuery's
//! dialect here, so the names are found by reading words, and that this found
//! every one is not taken on trust: BigQuery is first asked to plan the
//! statement with rows of nulls in the tables' place. Whatever table it then
//! still says it reads was reached some other way — through a view, a function,
//! a wildcard, or a name this misread — and the statement is refused.

use std::ops::Range;

use super::api::{Plan, TableReference};
use crate::db::limits::HiddenColumn;
use crate::drivers::Column;
use crate::error::AppError;
use crate::sql_text::{after_comment, after_quoted, quote_name, Dialect};

/// BigQuery lists no more tables than this of a statement that reads more.
const LISTED: usize = 50;

/// A table with hidden columns, as BigQuery describes it now.
pub struct Covered {
    pub project: String,
    pub dataset: String,
    pub table: String,
    pub hidden: Vec<String>,
    pub visible: Vec<Column>,
}

impl Covered {
    /// Fails when a hidden column is not among the table's. `columns` is
    /// `None` for a table that is not there.
    pub fn new(
        project: &str,
        dataset: &str,
        table: &str,
        columns: Option<Vec<Column>>,
        hidden: &[HiddenColumn],
    ) -> Result<Self, AppError> {
        let columns = columns.unwrap_or_default();
        let wanted: Vec<&HiddenColumn> = hidden.iter().filter(|h| h.of(dataset, table)).collect();
        let is = |column: &Column, h: &HiddenColumn| column.name.eq_ignore_ascii_case(&h.column);
        let missing: Vec<String> = wanted
            .iter()
            .filter(|h| !columns.iter().any(|column| is(column, h)))
            .map(ToString::to_string)
            .collect();
        if !missing.is_empty() {
            return Err(AppError::Conflict(crate::drivers::postgres::gone(&missing)));
        }
        let (hidden, visible): (Vec<_>, Vec<_>) = columns
            .into_iter()
            .partition(|column| wanted.iter().any(|h| is(column, h)));
        Ok(Self {
            project: project.to_string(),
            dataset: dataset.to_string(),
            table: table.to_string(),
            hidden: hidden.into_iter().map(|column| column.name).collect(),
            visible,
        })
    }

    fn named_by(&self, path: &[String]) -> bool {
        match path {
            [dataset, table] => *dataset == self.dataset && *table == self.table,
            [project, dataset, table] => {
                *project == self.project && *dataset == self.dataset && *table == self.table
            }
            _ => false,
        }
    }

    /// Whether BigQuery means this table, or a wildcard that takes it in.
    /// Whatever the case, since a dataset can be made not to tell it apart.
    fn is(&self, read: &TableReference) -> bool {
        let table = self.table.to_lowercase();
        let named = read.table_id.to_lowercase();
        read.project_id == self.project
            && read.dataset_id.to_lowercase() == self.dataset.to_lowercase()
            && match named.strip_suffix('*') {
                Some(prefix) => table.starts_with(prefix),
                None => named == table,
            }
    }

    pub fn rows(&self) -> String {
        format!(
            "SELECT * EXCEPT ({}) FROM {}.{}.{}",
            self.hidden
                .iter()
                .map(|name| quote(name))
                .collect::<Vec<_>>()
                .join(", "),
            quote(&self.project),
            quote(&self.dataset),
            quote(&self.table)
        )
    }

    fn nulls(&self) -> String {
        let columns: Vec<String> = self
            .visible
            .iter()
            .map(|column| {
                format!(
                    "CAST(NULL AS {}) AS {}",
                    column.data_type,
                    quote(&column.name)
                )
            })
            .collect();
        format!("SELECT {}", columns.join(", "))
    }
}

pub fn quote(name: &str) -> String {
    quote_name(name, Dialect::BigQuery)
}

pub struct Rewritten<'a> {
    /// What to run.
    pub sql: String,
    /// What to have planned first, and given to `check`.
    pub probe: String,
    /// The hidden columns of the tables it names.
    pub hidden: Vec<String>,
    /// Those tables, each once.
    pub named: Vec<&'a Covered>,
}

pub fn rewrite<'a>(sql: &str, tables: &'a [Covered]) -> Rewritten<'a> {
    let mut rewritten = Rewritten {
        sql: sql.to_string(),
        probe: sql.to_string(),
        hidden: Vec::new(),
        named: Vec::new(),
    };
    // From the last, so that the places before stay where they are.
    for path in paths(sql).into_iter().rev() {
        let Some(table) = tables.iter().find(|table| table.named_by(&path.parts)) else {
            continue;
        };
        let alias = if path.aliased {
            String::new()
        } else {
            format!(" AS {}", quote(&table.table))
        };
        rewritten
            .sql
            .replace_range(path.span.clone(), &format!("({}){alias}", table.rows()));
        rewritten
            .probe
            .replace_range(path.span, &format!("({}){alias}", table.nulls()));
        if rewritten
            .named
            .iter()
            .any(|named| std::ptr::eq(*named, table))
        {
            continue;
        }
        rewritten.named.push(table);
        for column in &table.hidden {
            rewritten
                .hidden
                .push(format!("{}.{}.{column}", table.dataset, table.table));
        }
    }
    rewritten
}

/// Whether `sql` may use a row of `tables`, or of a query that could hold one,
/// as a single value: a hidden column is then in it under a name that does not
/// say so. Read from words, so a name that could be a row's is taken for one.
pub fn takes_a_row(sql: &str, tables: &[Covered]) -> bool {
    let tokens = tokens(sql);
    let text = |at: usize| tokens.get(at).map_or("", |(_, span)| &sql[span.clone()]);
    let is = |at: usize, word: &str| text(at).eq_ignore_ascii_case(word);
    // A lone name, not a part of a dotted one.
    let name = |at: usize| match tokens.get(at) {
        Some((Token::Name { parts, .. }, _))
            if parts.len() == 1
                && !matches!(tokens.get(at + 1), Some((Token::Period, _)))
                && (at == 0 || !matches!(tokens[at - 1].0, Token::Period)) =>
        {
            Some(parts[0].to_lowercase())
        }
        _ => None,
    };
    let query = |at: usize| ["SELECT", "WITH", "FROM"].iter().any(|word| is(at, word));

    let mut rows: Vec<String> = Vec::new();
    // Where a name is given rather than used.
    let mut given: Vec<usize> = Vec::new();
    let alias_at = |after: usize| {
        let at = if is(after, "AS") { after + 1 } else { after };
        let follows = at == after
            && matches!(tokens.get(at), Some((Token::Name { quoted: false, .. }, _)))
            && FOLLOWING.iter().any(|word| is(at, word));
        name(at).filter(|_| !follows).map(|alias| (at, alias))
    };

    for path in paths(sql) {
        let Some(table) = tables.iter().find(|table| table.named_by(&path.parts)) else {
            continue;
        };
        let after = tokens.partition_point(|(_, span)| span.start < path.span.end);
        match alias_at(after) {
            Some((at, alias)) => {
                given.push(at);
                rows.push(alias);
            }
            None => rows.push(table.table.to_lowercase()),
        }
    }
    let mut open = Vec::new();
    for at in 0..tokens.len() {
        // `SELECT AS STRUCT *` makes a row of what would be a list.
        if is(at, "AS") && (is(at + 1, "STRUCT") || is(at + 1, "VALUE")) {
            return true;
        }
        match text(at) {
            "(" => {
                open.push(at);
                if at >= 2 && is(at - 1, "AS") && query(at + 1) {
                    if let Some(with) = name(at - 2) {
                        given.push(at - 2);
                        rows.push(with);
                    }
                }
            }
            ")" => {
                let from = open.pop().unwrap_or_default();
                let read = from > 0 && ["FROM", "JOIN", ","].iter().any(|word| is(from - 1, word));
                if read && query(from + 1) {
                    if let Some((at, alias)) = alias_at(at + 1) {
                        given.push(at);
                        rows.push(alias);
                    }
                }
            }
            // `|> AS name`
            ">" if is(at + 1, "AS") => {
                if let Some(alias) = name(at + 2) {
                    given.push(at + 2);
                    rows.push(alias);
                }
            }
            _ => {}
        }
    }
    // A WITH's name may be given another where it is read.
    for at in 1..tokens.len() {
        let read = ["FROM", "JOIN", ","].iter().any(|word| is(at - 1, word));
        if read && name(at).is_some_and(|name| rows.contains(&name)) {
            if let Some((at, alias)) = alias_at(at + 1) {
                given.push(at);
                rows.push(alias);
            }
        }
    }

    (0..tokens.len()).any(|at| {
        name(at).is_some_and(|name| rows.contains(&name))
            && !given.contains(&at)
            && !(at > 0 && (is(at - 1, "FROM") || is(at - 1, "JOIN")))
    })
}

/// Whether what the probe reads is all right to give an agent.
pub fn check(planned: &Plan, tables: &[&Covered]) -> Result<(), AppError> {
    let refuse = |what: String| {
        Err(AppError::Conflict(format!(
            "{what}; the reader hides some columns of this connection from agents, so what could \
             reach them unseen is refused"
        )))
    };
    let read = planned.referenced_tables.as_deref().unwrap_or_default();
    if read.len() >= LISTED {
        return refuse("the statement reads too many tables to be sure of".to_string());
    }
    for table in read {
        let name = format!("{}.{}", table.dataset_id, table.table_id);
        if tables.iter().any(|covered| covered.is(table)) {
            return refuse(format!(
                "{name} is read through a view, a function or a wildcard, or in some other way \
                 than by its own name in a FROM"
            ));
        }
        // Where BigQuery keeps the results of the reader's own statements.
        if table.dataset_id.starts_with('_') {
            return refuse(format!("{name} holds the result of another statement"));
        }
        // The text of statements, which may have values written in them.
        if table
            .table_id
            .to_ascii_uppercase()
            .starts_with("INFORMATION_SCHEMA.JOBS")
        {
            return refuse(format!("{name} holds other statements"));
        }
    }
    Ok(())
}

/// BigQuery's error, with the reason a column it does not know may be there in
/// the table's description.
pub fn explained(error: AppError, hidden: &[String]) -> AppError {
    match error {
        AppError::Database(message) if !hidden.is_empty() => AppError::Conflict(format!(
            "{message}. The reader hides these columns from agents, so they cannot be used in any \
             way: {}",
            hidden.join(", ")
        )),
        error => error,
    }
}

/// A dotted name, quoted or not, of two parts or more.
struct Path {
    parts: Vec<String>,
    span: Range<usize>,
    /// Whether the word after it names it anew.
    aliased: bool,
}

/// The words that can follow a table that has no alias. Any other word there is
/// one.
const FOLLOWING: [&str; 27] = [
    "WHERE",
    "JOIN",
    "INNER",
    "CROSS",
    "LEFT",
    "RIGHT",
    "FULL",
    "OUTER",
    "NATURAL",
    "ON",
    "USING",
    "GROUP",
    "ORDER",
    "HAVING",
    "LIMIT",
    "UNION",
    "INTERSECT",
    "EXCEPT",
    "QUALIFY",
    "WINDOW",
    "FOR",
    "TABLESAMPLE",
    "PIVOT",
    "UNPIVOT",
    "MATCH_RECOGNIZE",
    "SELECT",
    "WITH",
];

#[derive(Debug, PartialEq)]
enum Token {
    /// Its parts: a quoted name may hold several.
    Name {
        parts: Vec<String>,
        quoted: bool,
    },
    Period,
    Other,
}

fn paths(sql: &str) -> Vec<Path> {
    let tokens = tokens(sql);
    let mut paths = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        let (Token::Name { parts, .. }, first) = &tokens[at] else {
            at += 1;
            continue;
        };
        let mut parts = parts.clone();
        let mut span = first.clone();
        at += 1;
        while let [(Token::Period, _), (Token::Name { parts: more, .. }, end), ..] = &tokens[at..] {
            parts.extend(more.iter().cloned());
            span.end = end.end;
            at += 2;
        }
        let aliased = match tokens.get(at) {
            Some((Token::Name { quoted: true, .. }, _)) => true,
            Some((Token::Name { parts, .. }, _)) => {
                !FOLLOWING.contains(&parts[0].to_ascii_uppercase().as_str())
            }
            _ => false,
        };
        if parts.len() > 1 {
            paths.push(Path {
                parts,
                span,
                aliased,
            });
        }
    }
    paths
}

fn tokens(sql: &str) -> Vec<(Token, Range<usize>)> {
    let bytes = sql.as_bytes();
    let word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80;
    let run = |from: usize, of: &dyn Fn(u8) -> bool| {
        from + bytes[from..].iter().take_while(|byte| of(**byte)).count()
    };
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        if let Some(end) = after_comment(bytes, at, Dialect::BigQuery) {
            at = end;
            continue;
        }
        let start = at;
        let token = match bytes[at] {
            byte if byte.is_ascii_whitespace() => {
                at += 1;
                continue;
            }
            b'`' => {
                at = after_quoted(bytes, at, Dialect::BigQuery);
                let inside = sql.get(start + 1..at.saturating_sub(1)).unwrap_or_default();
                Token::Name {
                    parts: inside.split('.').map(str::to_string).collect(),
                    quoted: true,
                }
            }
            b'\'' | b'"' => {
                at = after_quoted(bytes, at, Dialect::BigQuery);
                Token::Other
            }
            b'.' => {
                at += 1;
                Token::Period
            }
            byte if word(byte) && !byte.is_ascii_digit() => {
                at = run(at, &word);
                // A project's name may have dashes without being quoted.
                let dashed = run(at, &|byte| word(byte) || byte == b'-');
                if dashed > at && bytes.get(dashed) == Some(&b'.') {
                    at = dashed;
                }
                Token::Name {
                    parts: vec![sql[start..at].to_string()],
                    quoted: false,
                }
            }
            // After a period a name may start with a digit.
            byte if byte.is_ascii_digit() && matches!(found.last(), Some((Token::Period, _))) => {
                at = run(at, &word);
                Token::Name {
                    parts: vec![sql[start..at].to_string()],
                    quoted: false,
                }
            }
            byte if byte.is_ascii_digit() => {
                at = run(at, &word);
                Token::Other
            }
            _ => {
                at += 1;
                Token::Other
            }
        };
        found.push((token, start..at));
    }
    found
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn users() -> Covered {
        let column = |name: &str, data_type: &str| Column {
            name: name.into(),
            data_type: data_type.into(),
            nullable: true,
            comment: None,
        };
        Covered::new(
            "my-shop",
            "app",
            "users",
            Some(vec![column("id", "INT64"), column("Email", "STRING")]),
            &[HiddenColumn {
                schema: "app".into(),
                table: "users".into(),
                column: "email".into(),
            }],
        )
        .unwrap()
    }

    fn kept(sql: &str) -> String {
        rewrite(sql, &[users()]).sql.replace(
            "SELECT * EXCEPT (`Email`) FROM `my-shop`.`app`.`users`",
            "…",
        )
    }

    #[test]
    fn a_table_is_replaced_however_its_name_is_written() {
        for name in [
            "app.users",
            "`app.users`",
            "`app`.users",
            "my-shop.app.users",
            "`my-shop.app.users`",
            "`my-shop`.app.`users`",
            "app /* the */ . users",
        ] {
            assert_eq!(
                kept(&format!("SELECT * FROM {name} WHERE id = 1")),
                "SELECT * FROM (…) AS `users` WHERE id = 1",
                "{name}"
            );
        }
    }

    #[test]
    fn an_alias_is_kept() {
        assert_eq!(kept("FROM app.users u |> AS x"), "FROM (…) u |> AS x");
        assert_eq!(kept("FROM app.users AS u"), "FROM (…) AS u");
        assert_eq!(kept("FROM app.users `where`"), "FROM (…) `where`");
        assert_eq!(kept("(FROM app.users)"), "(FROM (…) AS `users`)");
        assert_eq!(
            kept("FROM app.users, app.users b"),
            "FROM (…) AS `users`, (…) b"
        );
    }

    #[test]
    fn what_only_looks_like_the_table_is_left() {
        for sql in [
            "SELECT 'app.users', \"app.users\", r'\\', '''it's app.users'''",
            "SELECT 1 -- FROM app.users\n# app.users\n/* app.users */",
            "SELECT * FROM app.users_old, other.app.users, app.users.items, users",
        ] {
            assert_eq!(rewrite(sql, &[users()]).sql, sql);
        }
    }

    #[test]
    fn the_probe_reads_no_table() {
        assert_eq!(
            rewrite("SELECT * FROM app.users", &[users()]).probe,
            "SELECT * FROM (SELECT CAST(NULL AS INT64) AS `id`) AS `users`"
        );
    }

    fn reading(tables: &[(&str, &str)]) -> Plan {
        Plan {
            referenced_tables: Some(
                tables
                    .iter()
                    .map(|(dataset, table)| TableReference {
                        project_id: "my-shop".into(),
                        dataset_id: dataset.to_string(),
                        table_id: table.to_string(),
                    })
                    .collect(),
            ),
            ..Plan::default()
        }
    }

    #[test]
    fn a_probe_that_still_reaches_the_table_is_refused() {
        let refused = |tables: &[(&str, &str)]| check(&reading(tables), &[&users()]).is_err();

        assert!(refused(&[("app", "orders"), ("app", "users")]));
        assert!(refused(&[("app", "us*")]));
        assert!(refused(&[("app", "*")]));
        assert!(refused(&[("App", "USERS")]));
        assert!(refused(&[("_0a1b", "anon2c")]));
        assert!(refused(&[("region-us", "INFORMATION_SCHEMA.JOBS_BY_USER")]));
        assert!(refused(&[("app", "orders"); LISTED]));

        assert!(!refused(&[
            ("app", "orders"),
            ("other", "users"),
            ("app", "ev*")
        ]));
        assert!(!refused(&[("app", "INFORMATION_SCHEMA.COLUMNS")]));
        assert!(!refused(&[]));
    }

    #[test]
    fn a_row_used_as_a_value_is_told_from_its_columns() {
        for sql in [
            "SELECT TO_JSON_STRING(u) AS j FROM app.users u",
            "SELECT TO_JSON_STRING(users) FROM app.users",
            "SELECT U FROM app.users AS u WHERE u.id = 1",
            "WITH x AS (SELECT * FROM app.users) SELECT ARRAY_AGG(x) FROM x",
            "WITH x AS (SELECT * FROM app.users) SELECT TO_JSON(y) FROM x AS y",
            "SELECT TO_JSON(s) FROM (SELECT * FROM app.users) s",
            "SELECT ARRAY(SELECT AS STRUCT * FROM app.users) AS a",
            "FROM app.users |> AS x |> SELECT TO_JSON(x)",
            "SELECT AS VALUE NULL FROM app.users",
            "SELECT TO_JSON(users) FROM app.users WHERE id = 1",
            "SELECT TO_JSON(u) FROM app.users`u`",
            "SELECT TO_JSON(s) FROM app.orders o JOIN (SELECT * FROM app.users) s ON true",
            // A row is used whatever stands before or after it.
            "SELECT u IN (SELECT 1) FROM app.users u",
            "SELECT id > (u) FROM app.users u",
            "SELECT id-u FROM app.users u",
        ] {
            assert!(takes_a_row(sql, &[users()]), "{sql}");
        }
        for sql in [
            "SELECT * FROM app.users",
            "SELECT u.id, COUNT(*) AS n FROM app.users AS u GROUP BY u.id ORDER BY n",
            "SELECT users.id FROM app.users JOIN app.orders o ON o.id = users.id",
            "WITH x AS (SELECT * FROM app.users) SELECT y.id FROM x y WHERE y.id > 1",
            "SELECT s.id FROM (SELECT * FROM app.users) AS s",
            "SELECT 'u' FROM app.users u",
            "SELECT (SELECT 1) AS n FROM app.users ORDER BY n",
            "SELECT TO_JSON(o) FROM app.users JOIN orders o ON o.id = users.id",
            "WITH x AS (SELECT * FROM app.users) SELECT o.id FROM app.orders o JOIN x ON x.id = o.id",
            "FROM app.users |> AS x |> WHERE x.id = 1",
            "WITH o AS (SELECT 1 AS n), x AS (SELECT * FROM app.users) SELECT x.id FROM x",
        ] {
            assert!(!takes_a_row(sql, &[users()]), "{sql}");
        }
    }

    #[test]
    fn a_name_is_read_whole_dashes_digits_and_all() {
        let read = |sql: &str| {
            paths(sql)
                .into_iter()
                .map(|path| (path.parts.join("/"), path.aliased))
                .collect::<Vec<_>>()
        };

        assert_eq!(
            read("FROM my-shop.app.2024_users u, app.t WHERE 1.5 > a.b"),
            [
                ("my-shop/app/2024_users".to_string(), true),
                ("app/t".to_string(), false),
                ("a/b".to_string(), false),
            ]
        );
    }

    #[test]
    fn an_error_names_the_hidden_columns_only_where_there_are_some() {
        let error = || AppError::Database("Unrecognized name: email".into());

        let told = explained(error(), &["users.email".into()]);
        assert!(matches!(told, AppError::Conflict(message)
            if message.contains("Unrecognized name: email") && message.contains("users.email")));
        assert!(matches!(explained(error(), &[]), AppError::Database(_)));
    }

    #[test]
    fn a_hidden_column_that_is_gone_is_not_passed_over() {
        let hidden = [HiddenColumn {
            schema: "app".into(),
            table: "users".into(),
            column: "email".into(),
        }];
        for columns in [None, Some(vec![])] {
            assert!(Covered::new("p", "app", "users", columns, &hidden).is_err());
        }
    }

    proptest! {
        #[test]
        fn nothing_written_around_a_table_keeps_it_from_being_replaced(
            comment in "[^\r\n]*", end in "\r|\n|\r\n", text in any::<String>()
        ) {
            let text = text.replace('\\', "\\\\").replace('"', "\\\"");
            for sql in [
                format!("SELECT 1 --{comment}{end}FROM app.users"),
                format!("SELECT 1 #{comment}{end}FROM app.users"),
                format!("SELECT \"{text}\" FROM app.users"),
                format!("SELECT r\"\"\"{text}\"\"\" FROM app.users"),
            ] {
                let rewritten = kept(&sql);
                prop_assert_eq!(rewritten, sql.replace("FROM app.users", "FROM (…) AS `users`"));
            }
        }

        #[test]
        fn no_text_is_too_odd_to_read(sql in r#"(['"`\\.\-#/*()\r\n é>,]|[a-zA-Z0-9]|AS | app.users ){0,20}"#) {
            rewrite(&sql, &[users()]);
            takes_a_row(&sql, &[users()]);
        }
    }
}

/// What only a real BigQuery project can say; see `testing` for which one, and when it is skipped.
#[cfg(test)]
mod live {
    use tokio_util::sync::CancellationToken;

    use super::*;
    use crate::drivers::bigquery::testing::*;

    #[tokio::test]
    async fn no_way_of_asking_gives_a_hidden_value() {
        let Some(session) = session_or_skip() else {
            return;
        };
        let data = Dataset::make(session, "hidden").await;
        let name = data.name.clone();
        for sql in [
            "CREATE TABLE $.users AS SELECT 1 AS id, 'ada@example.com' AS email, \
             STRUCT(1 AS a, ['q'] AS b) AS s, RANGE(DATE '2020-01-01', NULL) AS r, \
             CAST('1.5' AS NUMERIC) AS n, JSON '{}' AS j",
            "CREATE VIEW $.v AS SELECT * FROM $.users",
            "CREATE VIEW $.w AS SELECT id AS a, email AS b FROM $.users",
            "CREATE TABLE FUNCTION $.tvf() AS SELECT email FROM $.users",
            "CREATE FUNCTION $.udf() AS ((SELECT MAX(email) FROM $.users))",
        ] {
            data.run(&sql.replace('$', &name)).await;
        }
        let hidden = [("users", "email"), ("w", "a")].map(|(table, column)| HiddenColumn {
            schema: name.clone(),
            table: table.into(),
            column: column.into(),
        });
        let cancel = CancellationToken::new();
        let read = async |sql: &str| {
            let reading = data
                .session
                .prepare_reading(&sql.replace('$', &name), &hidden, &cancel)
                .await?;
            data.session.execute(&reading.sql, ROW_LIMIT, &cancel).await
        };

        let mut given = Vec::new();
        for sql in [
            "SELECT * FROM $.users",
            "SELECT TO_JSON_STRING(u) FROM $.users u",
            "SELECT COUNT(*) FROM `$.users`",
            "SELECT email FROM $.users",
            "SELECT id FROM $.users WHERE email LIKE 'a%'",
            "SELECT * FROM $.v",
            "SELECT * FROM $.w",
            "SELECT * FROM `$.us*`",
            "SELECT * FROM $.tvf()",
            "SELECT $.udf()",
            "SELECT * FROM APPENDS(TABLE $.users, NULL, NULL)",
            "CREATE TEMP FUNCTION f() AS ((SELECT MAX(email) FROM $.users)); SELECT f()",
        ] {
            given.push(match read(sql).await {
                Ok(result) => Ok(serde_json::to_string(&result.rows).unwrap()),
                Err(e) => Err(e.to_string()),
            });
        }
        let mut shared = Vec::new();
        for sql in [
            "SELECT id FROM $.users",
            "SELECT TO_JSON(u) AS j FROM $.users u",
        ] {
            let sql = sql.replace('$', &name);
            shared.push(data.session.returned(&sql, &hidden).await.is_ok());
        }
        data.drop_it().await;

        assert_eq!(shared, [true, false]);
        assert!(
            given
                .iter()
                .all(|said| !said.as_ref().is_ok_and(|rows| rows.contains("example"))),
            "{given:#?}"
        );
        assert!(given[..3].iter().all(Result::is_ok), "{given:#?}");
        assert!(given[3..].iter().all(Result::is_err), "{given:#?}");
    }
}
