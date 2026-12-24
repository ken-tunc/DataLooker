//! Statements written out of a grid's rows, for PostgreSQL alone. They are put
//! together here rather than in the window so that a value is quoted by
//! `sql_text`, whose proof says it stays one value.

use serde::Deserialize;
use serde_json::Value;
use ts_rs::TS;

use crate::app::App;
use crate::drivers::postgres::quote;
use crate::drivers::QueryColumn;
use crate::sql_text::{is_number, quote_element, quote_literal, Dialect};

/// Cells of a table's rows, as the grid shows them.
#[derive(Debug, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct InsertInput {
    pub schema: String,
    pub table: String,
    pub columns: Vec<QueryColumn>,
    #[ts(type = "Array<Array<unknown>>")]
    pub rows: Vec<Vec<Value>>,
    /// Which cells hold text the reader typed and has not saved.
    pub typed: Vec<Vec<bool>>,
}

/// What a row on one end of a foreign key asks of a column on the other.
#[derive(Debug, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct KeyCondition {
    pub column: String,
    #[ts(type = "unknown")]
    pub value: Value,
    /// The value's own type, which the column's may not be.
    pub type_name: String,
    /// The column holds a period that shares some of the value's, rather than
    /// the value itself.
    pub overlaps: bool,
}

impl App {
    /// One `INSERT` for all the rows. A value is written as the text PostgreSQL
    /// reads for its type, left for the column to cast, which is how a grid save
    /// sends one too; a column not copied takes its default.
    pub fn insert_statement(&self, input: &InsertInput) -> String {
        insert(input)
    }

    /// A `WHERE` expression for the rows that meet every condition.
    pub fn key_filter(&self, conditions: &[KeyCondition]) -> String {
        let conditions: Vec<String> = conditions.iter().map(condition).collect();
        conditions.join(" AND ")
    }
}

fn insert(input: &InsertInput) -> String {
    let names: Vec<String> = input.columns.iter().map(|c| quote(&c.name)).collect();
    let rows: Vec<String> = input
        .rows
        .iter()
        .enumerate()
        .map(|(row, cells)| {
            let typed = |at: usize| input.typed.get(row).and_then(|row| row.get(at)) == Some(&true);
            let cells: Vec<String> = cells
                .iter()
                .zip(&input.columns)
                .enumerate()
                .map(|(at, (cell, column))| match cell {
                    // Already what the column reads, as a save sends it.
                    Value::String(text) if typed(at) => quoted(text),
                    cell => literal(cell, &column.type_name),
                })
                .collect();
            format!("  ({})", cells.join(", "))
        })
        .collect();
    format!(
        "INSERT INTO {}.{} ({}) VALUES\n{};",
        quote(&input.schema),
        quote(&input.table),
        names.join(", "),
        rows.join(",\n")
    )
}

fn condition(condition: &KeyCondition) -> String {
    format!(
        "{} {} {}",
        quote(&condition.column),
        if condition.overlaps { "&&" } else { "=" },
        comparable(&condition.value, &condition.type_name)
    )
}

/// The types whose values another type at the other end may misread or refuse,
/// by the names sqlx and `format_type` give them, which PostgreSQL reads as well.
const PAIRED: [&str; 9] = [
    "float4",
    "float8",
    "numeric",
    "date",
    "time",
    "timestamp",
    "timestamptz",
    "inet",
    "cidr",
];

/// A quoted value is read as whatever type the column it is compared with is,
/// and the two ends of a key may differ: a `date` would drop the time of the
/// `timestamp` it references, and an `integer` fail on a fraction. So it is cast
/// to the type it came from. A whole number needs neither, and is written bare
/// so that an index on the column still serves. The padding of a `char(n)` means
/// nothing to another, but a `varchar` at the other end would be compared with it.
fn comparable(value: &Value, type_name: &str) -> String {
    let lower = type_name.to_ascii_lowercase();
    match value {
        Value::String(digits)
            if matches!(lower.as_str(), "int8" | "numeric") && is_number(digits.as_bytes()) =>
        {
            digits.clone()
        }
        // sqlx's name for it; the one-byte `"char"` keeps its quotes.
        Value::String(text) if type_name == "CHAR" => quoted(text.trim_end_matches(' ')),
        value if PAIRED.contains(&lower.as_str()) && !is_whole(value) => {
            format!("{}::{lower}", quoted(&shown(value)))
        }
        value => literal(value, type_name),
    }
}

fn is_whole(value: &Value) -> bool {
    value.as_f64().is_some_and(|number| number.fract() == 0.0)
}

/// `cell` as PostgreSQL reads it where a value of its type is expected.
fn literal(cell: &Value, type_name: &str) -> String {
    let lower = type_name.to_ascii_lowercase();
    // sqlx names an array `INT4[]`; a column read as text is named `int4[]`.
    let (element, is_array) = match lower.strip_suffix("[]") {
        Some(element) => (element, true),
        None => (lower.as_str(), false),
    };
    let json = matches!(element, "json" | "jsonb");
    match cell {
        Value::Null => "NULL".into(),
        Value::Array(items) if is_array => {
            let mut out = String::new();
            array(items, json, &mut out);
            quoted(&out)
        }
        // A document may be a bare string, which only its JSON form tells from
        // text. An array that came as a string is already PostgreSQL's literal.
        document if json && !is_array => quoted(&document.to_string()),
        Value::Number(number) => number.to_string(),
        Value::Bool(true) => "TRUE".into(),
        Value::Bool(false) => "FALSE".into(),
        other => quoted(&shown(other)),
    }
}

fn array(items: &[Value], json: bool, out: &mut String) {
    out.push('{');
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        match item {
            Value::Null => out.push_str(&quote_element(None)),
            Value::Array(inner) if !json => array(inner, json, out),
            document if json => out.push_str(&quote_element(Some(&document.to_string()))),
            item => out.push_str(&quote_element(Some(&shown(item)))),
        }
    }
    out.push('}');
}

/// Text as it is, and anything else as JSON.
fn shown(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn quoted(text: &str) -> String {
    quote_literal(text, Dialect::Postgres)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use serde_json::json;

    use super::*;

    pub(super) fn input(columns: &[(&str, &str)], rows: Vec<Vec<Value>>) -> InsertInput {
        InsertInput {
            schema: "public".into(),
            table: "odd\"name".into(),
            columns: columns
                .iter()
                .map(|(name, type_name)| QueryColumn {
                    name: (*name).into(),
                    type_name: (*type_name).into(),
                    instant: false,
                })
                .collect(),
            rows,
            typed: Vec::new(),
        }
    }

    fn values(types: &[&str], row: Vec<Value>) -> String {
        let columns: Vec<_> = types.iter().map(|name| ("c", *name)).collect();
        let sql = insert(&input(&columns, vec![row]));
        let (_, values) = sql.split_once("VALUES\n").unwrap();
        values.to_string()
    }

    #[test]
    fn writes_one_statement_with_a_row_per_line() {
        let rows = vec![
            vec![json!(1), json!("O'Brien"), json!(true)],
            vec![json!(2), Value::Null, json!(false)],
        ];
        assert_eq!(
            insert(&input(
                &[("id", "INT4"), ("name", "TEXT"), ("ok", "BOOL")],
                rows
            )),
            "INSERT INTO \"public\".\"odd\"\"name\" (\"id\", \"name\", \"ok\") VALUES\n  \
             (1, 'O''Brien', TRUE),\n  (2, NULL, FALSE);"
        );
    }

    #[test]
    fn writes_a_document_as_json_even_one_that_is_a_bare_string() {
        assert_eq!(
            values(
                &["JSONB", "json", "JSONB", "my_json"],
                vec![json!({"a": "it's"}), json!("text"), json!(3), json!("text")]
            ),
            r#"  ('{"a":"it''s"}', '"text"', '3', 'text');"#
        );
    }

    #[test]
    fn writes_an_array_as_postgresql_s_array_literal() {
        assert_eq!(
            values(
                &["TEXT[]", "JSONB[]", "INT4[]"],
                vec![
                    json!(["a \"b\"", null, "c\\d", "NULL", ""]),
                    json!([{"k": 1}, [2]]),
                    json!([[1, 2], [3, 4]]),
                ]
            ),
            r#"  (E'{"a \\"b\\"",NULL,"c\\\\d","NULL",""}', E'{"{\\"k\\":1}",[2]}', '{{1,2},{3,4}}');"#
        );
    }

    #[test]
    fn writes_what_the_server_wrote_out_as_it_came() {
        assert_eq!(
            values(
                &["text[]", "INT8", "address"],
                vec![
                    json!("[0:1]={a,b}"),
                    json!("9007199254740993"),
                    json!("(Tokyo,100)")
                ]
            ),
            "  ('[0:1]={a,b}', '9007199254740993', '(Tokyo,100)');"
        );
    }

    #[test]
    fn writes_what_the_reader_typed_as_they_typed_it() {
        let mut typed = input(
            &[("doc", "JSONB"), ("n", "INT4"), ("read", "JSONB")],
            vec![vec![json!("{\"a\":1}"), json!("7"), json!("7")]],
        );
        typed.typed = vec![vec![true, true, false]];
        assert!(insert(&typed).ends_with("  ('{\"a\":1}', '7', '\"7\"');"));
    }

    fn compared(value: Value, type_name: &str) -> String {
        comparable(&value, type_name)
    }

    #[test]
    fn a_number_is_bare_where_it_is_whole_or_came_with_every_digit() {
        assert_eq!(compared(json!(42), "INT4"), "42");
        assert_eq!(compared(json!(2), "FLOAT8"), "2");
        assert_eq!(compared(json!("3000000000"), "NUMERIC"), "3000000000");
        assert_eq!(compared(json!("1.5"), "NUMERIC"), "1.5");
        assert_eq!(compared(json!("NaN"), "NUMERIC"), "'NaN'::numeric");
        assert_eq!(compared(json!(0.1), "FLOAT4"), "'0.1'::float4");
        // Digits in text are text.
        assert_eq!(compared(json!("42"), "TEXT"), "'42'");
    }

    proptest! {
        #[test]
        fn a_float_the_window_sends_is_written_as_the_same_float(number in prop::num::f64::NORMAL) {
            let sent: Value = serde_json::from_str(&format!("{number:e}")).unwrap();
            prop_assert_eq!(literal(&sent, "FLOAT8").parse::<f64>().unwrap(), number);
        }
    }

    #[test]
    fn a_value_is_read_as_the_type_it_came_from() {
        assert_eq!(
            compared(json!("2025-01-01 10:00:00.0"), "TIMESTAMP"),
            "'2025-01-01 10:00:00.0'::timestamp"
        );
        assert_eq!(compared(json!("10.0.0.1/8"), "inet"), "'10.0.0.1/8'::inet");
        assert_eq!(compared(json!("a0"), "UUID"), "'a0'");
        assert_eq!(compared(json!(" ab  "), "CHAR"), "' ab'");
        assert_eq!(compared(json!("b  "), "\"CHAR\""), "'b  '");
    }

    #[test]
    fn a_condition_names_its_column_and_how_it_is_met() {
        let mut asked = KeyCondition {
            column: "Order's \"id\"".into(),
            value: json!("[1,5)"),
            type_name: "int4range".into(),
            overlaps: true,
        };
        assert_eq!(condition(&asked), r#""Order's ""id""" && '[1,5)'"#);
        asked.overlaps = false;
        assert_eq!(condition(&asked), r#""Order's ""id""" = '[1,5)'"#);
    }
}

/// What only a PostgreSQL can say; see `testing` for which one, and when it is skipped.
#[cfg(test)]
mod live {
    use serde_json::json;

    use super::tests::input;
    use super::*;
    use crate::drivers::postgres::testing::*;

    /// Text that would end a string, or an array's element, written carelessly.
    const HOSTILE: [&str; 7] = [
        r"\' OR 1=1 --",
        r"\",
        "'",
        "''; DROP TABLE copied; --",
        "a\nb\"{},",
        "NULL",
        "",
    ];

    /// `standard_conforming_strings` is the reader's to turn off.
    #[tokio::test(flavor = "multi_thread")]
    async fn values_are_read_back_and_matched_as_they_were_whatever_the_session_s_strings() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        let columns = [("name", "TEXT"), ("tags", "TEXT[]"), ("doc", "JSONB")];
        let rows: Vec<Vec<Value>> = HOSTILE
            .iter()
            .map(|text| vec![json!(text), json!([text, null]), json!({ "k": text })])
            .collect();
        for conforming in ["on", "off"] {
            for sql in [
                format!("SET standard_conforming_strings = {conforming}"),
                "DROP TABLE IF EXISTS copied".into(),
                "CREATE TEMP TABLE copied (at serial, name text, tags text[], doc jsonb)".into(),
            ] {
                run(&session, &sql).await.unwrap();
            }
            let mut copied = input(&columns, rows.clone());
            copied.schema = "pg_temp".into();
            copied.table = "copied".into();
            run(&session, &insert(&copied)).await.unwrap();

            let read = run(&session, "SELECT name, tags, doc FROM copied ORDER BY at").await;
            assert_eq!(read.unwrap().rows, rows, "{conforming}");
            for text in HOSTILE {
                let asked = condition(&KeyCondition {
                    column: "name".into(),
                    value: json!(text),
                    type_name: "TEXT".into(),
                    overlaps: false,
                });
                let found = run(&session, &format!("SELECT name FROM copied WHERE {asked}")).await;
                assert_eq!(
                    found.unwrap().rows,
                    [[json!(text)]],
                    "{conforming}: {asked}"
                );
            }
        }
    }
}
