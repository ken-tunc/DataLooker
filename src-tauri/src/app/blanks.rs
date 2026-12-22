//! The `@name` blanks of a template: where they are, and how a value is written
//! into one. A value becomes a literal in the text rather than a bound
//! parameter, so that the statement in the editor and the log is the one that
//! ran, and so that a blank can stand for a table's name.

use std::collections::BTreeMap;
use std::ops::Range;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::db::connection::DriverConfig;

/// The drivers quote differently, so they disagree on what is a blank.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Postgres,
    BigQuery,
}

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

/// `at` starts at the `@`.
struct Blank<'a> {
    name: &'a str,
    at: Range<usize>,
}

/// Each blank once, in the order the statement first uses it.
pub fn names(sql: &str, dialect: Dialect) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for blank in blanks(sql, dialect) {
        if !names.iter().any(|name| name == blank.name) {
            names.push(blank.name.to_string());
        }
    }
    names
}

/// A blank with no value is left as it was, and said to be invalid.
pub fn fill(sql: &str, dialect: Dialect, values: &Values) -> Filled {
    let mut out = String::with_capacity(sql.len());
    let mut invalid = BTreeMap::new();
    let mut from = 0;
    for blank in blanks(sql, dialect) {
        let Some(value) = values.get(blank.name) else {
            invalid.insert(blank.name.to_string(), "No value given".to_string());
            continue;
        };
        if let Some(complaint) = complaint(value) {
            invalid.insert(blank.name.to_string(), complaint.to_string());
        }
        out.push_str(&sql[from..blank.at.start]);
        out.push_str(&written(value, dialect));
        from = blank.at.end;
    }
    out.push_str(&sql[from..]);
    Filled { sql: out, invalid }
}

fn complaint(value: &BlankValue) -> Option<&'static str> {
    match value.kind {
        ValueType::Number if !is_number(value.text.trim()) => Some("Not a number"),
        ValueType::Raw if value.text.trim().is_empty() => Some("Write the SQL to put here"),
        _ => None,
    }
}

/// As SQL writes one: `-1.5e3`, `.5`, `5.`.
fn is_number(text: &str) -> bool {
    fn digits(text: &str) -> bool {
        text.bytes().all(|b| b.is_ascii_digit())
    }
    let unsigned = text.strip_prefix(['+', '-']).unwrap_or(text);
    let (mantissa, exponent) = match unsigned.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (unsigned, None),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let exponent = exponent.map(|e| e.strip_prefix(['+', '-']).unwrap_or(e));

    digits(whole)
        && digits(fraction)
        && !(whole.is_empty() && fraction.is_empty())
        && exponent.is_none_or(|e| !e.is_empty() && digits(e))
}

fn written(value: &BlankValue, dialect: Dialect) -> String {
    match value.kind {
        ValueType::Text => literal(&value.text, dialect),
        ValueType::Number => {
            let number = value.text.trim();
            // Written after a minus, `-5` would start a `--` comment.
            if number.starts_with(['+', '-']) {
                format!("({number})")
            } else {
                number.to_string()
            }
        }
        ValueType::Boolean if value.text == "false" => "FALSE".to_string(),
        ValueType::Boolean => "TRUE".to_string(),
        ValueType::Null => "NULL".to_string(),
        ValueType::Raw => value.text.clone(),
    }
}

/// PostgreSQL's literal assumes `standard_conforming_strings`, on by default
/// since 9.1, under which a backslash is itself. A GoogleSQL literal cannot
/// hold a line break as written.
fn literal(text: &str, dialect: Dialect) -> String {
    let escaped = match dialect {
        Dialect::Postgres => text.replace('\'', "''"),
        Dialect::BigQuery => text
            .replace('\\', "\\\\")
            .replace('\'', "\\'")
            .replace('\n', "\\n")
            .replace('\r', "\\r"),
    };
    format!("'{escaped}'")
}

/// Skips an `@` inside a string, a quoted name or a comment. PostgreSQL doubles
/// a quote and has dollar quotes; GoogleSQL escapes with a backslash and has `#`
/// comments and triple-quoted strings, and there `@@name` is a system variable.
///
/// Works on bytes: all it looks for is ASCII, which is never part of a longer
/// character, so every offset it slices at is a character's edge.
fn blanks(sql: &str, dialect: Dialect) -> Vec<Blank<'_>> {
    let big_query = dialect == Dialect::BigQuery;
    let bytes = sql.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;

    while at < bytes.len() {
        let rest = &bytes[at..];
        let byte = bytes[at];
        if big_query && (rest.starts_with(b"'''") || rest.starts_with(b"\"\"\"")) {
            at = after_quote(bytes, at, &rest[..3], true);
        } else if matches!(byte, b'\'' | b'"' | b'`') {
            // A backquote is BigQuery's quoted name, and not PostgreSQL at all.
            let backslashes = big_query || byte == b'`' || is_escape_string(bytes, at);
            at = after_quote(bytes, at, &rest[..1], backslashes);
        } else if let Some(tag) = dollar_tag(rest).filter(|_| !big_query) {
            let body = at + tag.len();
            at = find(bytes, body, tag).map_or(bytes.len(), |close| close + tag.len());
        } else if rest.starts_with(b"--") || (big_query && byte == b'#') {
            at = find(bytes, at, b"\n").map_or(bytes.len(), |newline| newline + 1);
        } else if rest.starts_with(b"/*") {
            at = after_comment(bytes, at);
        } else if byte == b'@' {
            let system = rest.get(1) == Some(&b'@');
            let start = at + if system { 2 } else { 1 };
            let end = start + name_length(&bytes[start..]);
            if !system && end > start {
                found.push(Blank {
                    name: &sql[start..end],
                    at: at..end,
                });
            }
            at = end;
        } else if is_word(byte) {
            // A word as a whole, so the `$` of `a$b` does not open a dollar quote.
            at += rest.iter().take_while(|b| is_word(**b)).count();
        } else {
            at += 1;
        }
    }
    found
}

/// Past the quote that closes the one at `at`, or the end of an unclosed one.
fn after_quote(bytes: &[u8], at: usize, quote: &[u8], backslashes: bool) -> usize {
    let mut next = at + quote.len();
    while next < bytes.len() {
        if backslashes && bytes[next] == b'\\' {
            next += 2;
        } else if bytes[next..].starts_with(quote) {
            // Doubled, it is a quote inside rather than the end.
            if backslashes || !bytes[next + 1..].starts_with(quote) {
                return next + quote.len();
            }
            next += 2;
        } else {
            next += 1;
        }
    }
    bytes.len()
}

/// PostgreSQL nests them; GoogleSQL has no reason to write one inside another.
fn after_comment(bytes: &[u8], mut at: usize) -> usize {
    let mut depth = 0;
    while at < bytes.len() {
        if bytes[at..].starts_with(b"/*") {
            depth += 1;
            at += 2;
        } else if bytes[at..].starts_with(b"*/") {
            depth -= 1;
            at += 2;
            if depth == 0 {
                return at;
            }
        } else {
            at += 1;
        }
    }
    bytes.len()
}

/// PostgreSQL's `E'…'`, whose backslashes escape; `name'…'` is no such thing.
fn is_escape_string(bytes: &[u8], quote: usize) -> bool {
    bytes[quote] == b'\''
        && quote >= 1
        && matches!(bytes[quote - 1], b'E' | b'e')
        && !(quote >= 2 && is_word(bytes[quote - 2]))
}

/// A dollar quote's opening tag, `$$` or `$tag$`, if `rest` starts with one.
fn dollar_tag(rest: &[u8]) -> Option<&[u8]> {
    let after = rest.strip_prefix(b"$")?;
    let length = name_length(after);
    (after.get(length) == Some(&b'$')).then(|| &rest[..length + 2])
}

fn name_length(bytes: &[u8]) -> usize {
    if bytes.first().is_none_or(u8::is_ascii_digit) {
        return 0;
    }
    bytes
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
        .count()
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$')
}

fn find(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes[from..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|found| from + found)
}

#[cfg(test)]
mod tests {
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
        assert_eq!(filled("@v", Postgres, &text).sql, "'it''s C:\\\nnext'");
        assert_eq!(filled("@v", BigQuery, &text).sql, r"'it\'s C:\\\nnext'");
    }

    #[test]
    fn keeps_a_signed_number_from_running_into_the_sign_before_it() {
        // `base--5` would be `base` and a comment.
        let filled = filled("base-@d", Postgres, &[("d", ValueType::Number, "-5")]);
        assert_eq!(filled.sql, "base-(-5)");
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
            assert!(is_number(number), "{number}");
        }
        for other in ["", "12abc", ".", "-", "1e", "1e+", "1.2.3", "--1", "1 2"] {
            assert!(!is_number(other), "{other}");
        }
    }
}
