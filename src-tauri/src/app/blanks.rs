//! The `@name` blanks of a template, and what is wrong with a value for one.
//! `sql_text` finds them and writes the values in. A value becomes a literal in
//! the text rather than a bound parameter, so that the statement in the editor
//! and the log is the one that ran, and so that a blank can stand for a table's
//! name.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::db::connection::DriverConfig;
pub use crate::sql_text::Dialect;
use crate::sql_text::{self, is_number, Value};

impl From<&DriverConfig> for Dialect {
    fn from(config: &DriverConfig) -> Self {
        match config {
            DriverConfig::Postgres { .. } => Self::Postgres,
            DriverConfig::BigQuery { .. } => Self::BigQuery,
        }
    }
}

/// How a value is written into the statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export, export_to = "../../src/bindings/")]
pub enum ValueType {
    Text,
    Number,
    Boolean,
    Null,
    /// SQL, written as it is.
    Raw,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct BlankValue {
    #[serde(rename = "type")]
    pub kind: ValueType,
    pub text: String,
}

pub type Values = BTreeMap<String, BlankValue>;

#[derive(Debug, PartialEq, Eq, Serialize, TS)]
#[ts(export, export_to = "../../src/bindings/")]
pub struct Filled {
    pub sql: String,
    /// What is wrong with each blank whose value cannot be written in, by the
    /// blank's name. The statement is not to be run while there is any.
    pub invalid: BTreeMap<String, String>,
}

/// Each blank once, in the order the statement first uses it.
pub fn names(sql: &str, dialect: Dialect) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for blank in uses(sql, dialect) {
        let name = &blank[1..];
        if !names.iter().any(|known| known == name) {
            names.push(name.to_string());
        }
    }
    names
}

/// A blank with no value is left as it was, and said to be invalid.
pub fn fill(sql: &str, dialect: Dialect, values: &Values) -> Filled {
    let mut invalid = BTreeMap::new();
    let mut written = Vec::new();
    for blank in uses(sql, dialect) {
        let name = &blank[1..];
        let value = values.get(name);
        if let Some(complaint) = value.map_or(Some("No value given"), complaint) {
            invalid.insert(name.to_string(), complaint.to_string());
        }
        written.push(value.map_or(Value::Raw(blank.as_bytes()), as_written));
    }
    Filled {
        sql: sql_text::string(sql_text::fill(sql.as_bytes(), dialect, &written)),
        invalid,
    }
}

/// Every `@name` in turn.
fn uses(sql: &str, dialect: Dialect) -> impl Iterator<Item = &str> {
    sql_text::blanks(sql.as_bytes(), dialect)
        .into_iter()
        .map(|(from, to)| &sql[from..to])
}

fn complaint(value: &BlankValue) -> Option<&'static str> {
    match value.kind {
        ValueType::Number if !is_number(value.text.trim().as_bytes()) => Some("Not a number"),
        ValueType::Raw if value.text.trim().is_empty() => Some("Write the SQL to put here"),
        _ => None,
    }
}

fn as_written(value: &BlankValue) -> Value<'_> {
    match value.kind {
        ValueType::Text => Value::Text(value.text.as_bytes()),
        ValueType::Number => Value::Number(value.text.trim().as_bytes()),
        ValueType::Boolean if value.text == "false" => Value::False,
        ValueType::Boolean => Value::True,
        ValueType::Null => Value::Null,
        ValueType::Raw => Value::Raw(value.text.as_bytes()),
    }
}

#[cfg(test)]
mod tests {
    use pg_query::protobuf::{a_const, Token};
    use pg_query::NodeRef;
    use proptest::collection::vec;
    use proptest::prelude::*;
    use proptest::sample::select;

    use super::*;
    use Dialect::{BigQuery, Postgres};

    fn value(kind: ValueType, text: &str) -> BlankValue {
        BlankValue {
            kind,
            text: text.into(),
        }
    }

    fn filled(sql: &str, dialect: Dialect, values: &[(&str, ValueType, &str)]) -> Filled {
        let values = values
            .iter()
            .map(|(name, kind, text)| ((*name).to_string(), value(*kind, text)))
            .collect();
        fill(sql, dialect, &values)
    }

    #[test]
    fn finds_each_blank_once_in_the_order_it_is_first_used() {
        assert_eq!(names("SELECT @b, @a_1, @b", Postgres), ["b", "a_1"]);
    }

    #[test]
    fn skips_strings_and_quoted_names() {
        assert_eq!(names(r#"SELECT '@a', "@b", @c"#, Postgres), ["c"]);
        assert_eq!(names("SELECT `@a`, @b FROM t", BigQuery), ["b"]);
    }

    #[test]
    fn reads_a_quote_inside_a_string_as_each_driver_does() {
        assert_eq!(names("SELECT 'it''s @a', @b", Postgres), ["b"]);
        assert_eq!(names(r"SELECT 'it\'s @a', @b", BigQuery), ["b"]);
        // In PostgreSQL the backslash is a character, and the next quote closes.
        assert_eq!(names(r"SELECT 'a\', @b", Postgres), ["b"]);
    }

    #[test]
    fn reads_a_backslash_as_an_escape_in_postgresql_s_e_strings_only() {
        assert_eq!(names(r"SELECT E'it\'s @a', e'\' @b', @c", Postgres), ["c"]);
        assert_eq!(names(r"SELECT E'it''s \' @a', @b", Postgres), ["b"]);
        // A name ending in e is not the prefix.
        assert_eq!(names(r"SELECT name'a\', @b", Postgres), ["b"]);
    }

    #[test]
    fn skips_dollar_quotes_but_not_a_dollar_inside_a_name() {
        assert_eq!(
            names("SELECT $$ @a $$, $fn$ @b $$ @c $fn$, @d", Postgres),
            ["d"]
        );
        assert_eq!(names("SELECT a$b, @c, $1", Postgres), ["c"]);
        assert_eq!(names("SELECT é$a$, @b, $é$ @c $é$", Postgres), ["b"]);
    }

    #[test]
    fn skips_triple_quoted_strings() {
        assert_eq!(names("SELECT '''it's @a''', @b", BigQuery), ["b"]);
    }

    #[test]
    fn skips_comments() {
        assert_eq!(
            names("-- @a\nSELECT /* @b /* @c */ @d */ @e", Postgres),
            ["e"]
        );
        assert_eq!(names("# @a\nSELECT @b", BigQuery), ["b"]);
        assert_eq!(names("# @a\nSELECT @b", Postgres), ["a", "b"]);
        // GoogleSQL does not nest them.
        assert_eq!(names("/* /* */ @a", BigQuery), ["a"]);
        assert_eq!(names("-- @a\r@b", Postgres), ["b"]);
    }

    #[test]
    fn leaves_system_variables_and_operators_alone() {
        assert_eq!(names("SELECT @@time_zone, @tz", BigQuery), ["tz"]);
        assert!(names("SELECT @ -5, a @> b", Postgres).is_empty());
    }

    #[test]
    fn stops_at_what_is_never_closed() {
        for open in ["'open @b", "$$ @b", "/* @b", "-- @b", "'@b\\"] {
            assert_eq!(names(&format!("SELECT @a, {open}"), Postgres), ["a"]);
            assert_eq!(names(&format!("SELECT @a, E{open}"), Postgres)[0], "a");
        }
        assert_eq!(names("SELECT @a, '@b\\", BigQuery), ["a"]);
        assert!(names("@", Postgres).is_empty());
    }

    #[test]
    fn writes_around_text_that_is_not_ascii() {
        let filled = filled(
            r"SELECT '売上\月', @月, @m -- 月次",
            BigQuery,
            &[("m", ValueType::Text, "十二月")],
        );
        assert_eq!(filled.sql, r"SELECT '売上\月', @月, '十二月' -- 月次");
        assert!(filled.invalid.is_empty());
    }

    #[test]
    fn writes_every_use_of_a_blank_and_none_in_a_string_or_comment() {
        let filled = filled(
            "SELECT '@id' -- @id\n WHERE id = @id OR parent = @id AND name = @name",
            Postgres,
            &[
                ("id", ValueType::Number, " 42 "),
                ("name", ValueType::Text, "Ann"),
            ],
        );
        assert_eq!(
            filled.sql,
            "SELECT '@id' -- @id\n WHERE id = 42 OR parent = 42 AND name = 'Ann'"
        );
        assert!(filled.invalid.is_empty());
    }

    #[test]
    fn quotes_text_the_way_each_driver_reads_it_back() {
        let text = [("v", ValueType::Text, "it's C:\\\nnext")];
        assert_eq!(filled("@v", Postgres, &text).sql, "E'it''s C:\\\\\nnext'");
        assert_eq!(filled("@v", BigQuery, &text).sql, r"'it\'s C:\\\nnext'");
    }

    #[test]
    fn writes_what_is_not_quoted_as_it_is_and_says_when_it_is_missing() {
        let one = |kind, text| filled("SELECT @v", Postgres, &[("v", kind, text)]);

        for (kind, text, sql) in [
            (ValueType::Boolean, "true", "SELECT true"),
            (ValueType::Boolean, "false", "SELECT false"),
            (ValueType::Null, "", "SELECT NULL"),
            (ValueType::Raw, "now()", "SELECT now()"),
        ] {
            let written = one(kind, text);
            assert_eq!(written.sql.to_lowercase(), sql.to_lowercase());
            assert!(written.invalid.is_empty());
        }
        assert_eq!(one(ValueType::Raw, " ").invalid.len(), 1);
    }

    #[test]
    fn keeps_a_signed_number_from_running_into_the_sign_before_it() {
        // `base--5` would be `base` and a comment.
        let filled = filled("base-@d", Postgres, &[("d", ValueType::Number, "-5")]);
        assert_eq!(filled.sql, "base-(-5)");
    }

    #[test]
    fn a_value_does_not_run_into_what_it_is_written_against() {
        let text = |sql, dialect, value| filled(sql, dialect, &[("v", ValueType::Text, value)]).sql;
        // An `E` against the literal would change how it is read.
        assert_eq!(text("SELECT E@v", Postgres, "a"), "SELECT E 'a'");
        // Three quotes together would open a string nothing closes.
        assert_eq!(text("SELECT @v'b'", BigQuery, ""), "SELECT '' 'b'");
        assert_eq!(text("x IN (@v)", Postgres, "a"), "x IN ('a')");

        let number = [("n", ValueType::Number, "5")];
        assert_eq!(filled("LIMIT@n", Postgres, &number).sql, "LIMIT 5");
        assert_eq!(filled("a.@n", Postgres, &number).sql, "a. 5");
        // SQL may be half of a name.
        let raw = [("d", ValueType::Raw, "shop")];
        assert_eq!(
            filled("FROM @d.users", BigQuery, &raw).sql,
            "FROM shop.users"
        );
    }

    #[test]
    fn writes_the_other_types_as_they_are() {
        let filled = filled(
            "@b, @n, @r",
            Postgres,
            &[
                ("b", ValueType::Boolean, "false"),
                ("n", ValueType::Null, "ignored"),
                ("r", ValueType::Raw, "now()"),
            ],
        );
        assert_eq!(filled.sql, "FALSE, NULL, now()");
    }

    #[test]
    fn says_which_blank_has_no_value_it_can_write() {
        let filled = filled(
            "@n, @r, @t, @gone",
            Postgres,
            &[
                ("n", ValueType::Number, "forty"),
                ("r", ValueType::Raw, " "),
                ("t", ValueType::Text, ""),
            ],
        );
        let invalid: Vec<_> = filled.invalid.keys().map(String::as_str).collect();
        assert_eq!(invalid, ["gone", "n", "r"]);
        assert!(filled.sql.ends_with("'', @gone"), "{}", filled.sql);
    }

    #[test]
    fn takes_a_number_as_sql_writes_one() {
        for number in ["-1.5e3", ".5", "5.", "+7", "1E-9"] {
            assert!(is_number(number.as_bytes()), "{number}");
        }
        for other in ["", "12abc", ".", "-", "1e", "1e+", "1.2.3", "--1", "1 2"] {
            assert!(!is_number(other.as_bytes()), "{other}");
        }
    }

    /// Pieces that open, close or escape something, for statements no one
    /// would think to write down.
    fn statement() -> impl Strategy<Value = String> {
        let piece = select(vec![
            "'", "\"", "E'", "\\", "$$", "$a$", "$é$", "--", "/*", "*/", "\n", "\r", " ", "a", "é",
            "1 ", "@a ", "@b_1 ", "@ ", "-", ";",
        ]);
        vec(piece, 0..12).prop_map(|pieces| pieces.concat())
    }

    proptest! {
        #[test]
        fn a_blank_is_where_postgresql_reads_an_operator(sql in statement()) {
            let Ok(scanned) = pg_query::scan(&sql) else {
                return Ok(());
            };
            let expected: Vec<usize> = sql
                .match_indices('@')
                .map(|(at, _)| at)
                .filter(|at| sql[at + 1..].starts_with(['a', 'b']))
                .filter(|at| {
                    scanned.tokens.iter().any(|token| {
                        token.token == Token::Op as i32
                            && (token.start as usize..token.end as usize).contains(at)
                    })
                })
                .collect();
            let found: Vec<usize> = sql_text::blanks(sql.as_bytes(), Postgres)
                .into_iter()
                .map(|(start, _)| start)
                .collect();
            prop_assert_eq!(found, expected);
        }

        #[test]
        fn text_is_read_back_as_it_was_given(text in "[^\0]*") {
            let sql = filled("SELECT @v", Postgres, &[("v", ValueType::Text, &text)]).sql;
            let parsed = pg_query::parse(&sql, pg_query::ParserOptions::DEFAULT).unwrap();
            let read = parsed.protobuf.nodes().into_iter().find_map(|(node, ..)| match node {
                NodeRef::AConst(value) => value.val.clone(),
                _ => None,
            });
            prop_assert_eq!(
                read,
                Some(a_const::Val::Sval(pg_query::protobuf::String { sval: text }))
            );
        }

        #[test]
        fn text_never_reaches_past_its_own_quotes(text in any::<String>()) {
            for dialect in [Postgres, BigQuery] {
                let sql = filled("@v, @after", dialect, &[("v", ValueType::Text, &text)]).sql;
                prop_assert_eq!(names(&sql, dialect), ["after"]);
            }
        }

        #[test]
        fn a_number_is_one_postgresql_reads(
            text in "[-+]?([0-9]{1,3}[.]?[0-9]{0,2}|[.][0-9]{1,2})([eE][-+]?[0-9]{1,2})?"
        ) {
            prop_assert!(is_number(text.as_bytes()));
            let sql = filled("SELECT 1-@n", Postgres, &[("n", ValueType::Number, &text)]).sql;
            prop_assert!(pg_query::parse(&sql, pg_query::ParserOptions::DEFAULT).is_ok(), "{}", sql);
        }

        #[test]
        fn every_float_is_a_number(number in any::<f64>().prop_filter("finite", |n| n.is_finite())) {
            prop_assert!(is_number(number.to_string().as_bytes()), "{}", number);
            let exponent = format!("{number:e}");
            prop_assert!(is_number(exponent.as_bytes()), "{}", exponent);
        }
    }
}
