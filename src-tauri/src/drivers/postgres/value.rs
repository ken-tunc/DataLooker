//! Reads a cell from PostgreSQL's binary wire format itself, rather than
//! through sqlx's types, because each of those holds only part of what the
//! server sends: an array of one dimension counted from 1, a date within
//! `time`'s years, a finite `numeric`. A value none of them holds would
//! otherwise be shown as an error, and a key shown as one names no row to save.
//!
//! What has no form of its own here — an infinity, a year past 9999 or before
//! 1, an array counted from elsewhere — is written as PostgreSQL writes it,
//! which a grid save can cast back.

use std::fmt::Write;

use serde_json::{Number, Value};
use sqlx::postgres::{PgRow, PgTypeInfo, PgTypeKind, PgValueFormat};
use sqlx::{Column, Row, TypeInfo, ValueRef};

/// Beyond this, JavaScript rounds a number, so it is sent as a string.
const SAFE_INTEGER: i64 = 9_007_199_254_740_991;

#[derive(Clone, Copy)]
enum Builtin {
    Bool,
    Int2,
    Int4,
    Int8,
    Float4,
    Float8,
    Numeric,
    Text,
    /// `"char"`, one byte, which is not `char(n)`.
    Char,
    Uuid,
    Json,
    Jsonb,
    Date,
    Time,
    Timestamp,
    Timestamptz,
    Bytea,
}

/// The built-in types `cell_to_json` reads, by OID, which PostgreSQL fixes
/// for its own types. Names would not do: sqlx calls `"char"` `"CHAR"` and
/// `bpchar` `CHAR`, so no one spelling matches both it and `pg_type`.
const DECODED: &[(u32, Builtin)] = &[
    (16, Builtin::Bool),
    (17, Builtin::Bytea),
    (18, Builtin::Char),
    (19, Builtin::Text),
    (20, Builtin::Int8),
    (21, Builtin::Int2),
    (23, Builtin::Int4),
    (25, Builtin::Text),
    (114, Builtin::Json),
    (700, Builtin::Float4),
    (701, Builtin::Float8),
    (1042, Builtin::Text),
    (1043, Builtin::Text),
    (1082, Builtin::Date),
    (1083, Builtin::Time),
    (1114, Builtin::Timestamp),
    (1184, Builtin::Timestamptz),
    (1700, Builtin::Numeric),
    (2950, Builtin::Uuid),
    (3802, Builtin::Jsonb),
];

fn builtin(oid: u32) -> Option<Builtin> {
    DECODED
        .iter()
        .find(|(decoded, _)| *decoded == oid)
        .map(|(_, builtin)| *builtin)
}

/// Whether a value of the type with this OID, or an array of one, reaches the
/// frontend as itself rather than as `<type>`.
pub fn decodes_builtin(oid: u32) -> bool {
    builtin(oid).is_some()
}

/// Whether a column's values, or its array's elements, are `timestamptz`.
pub fn holds_instants(type_info: &PgTypeInfo) -> bool {
    let element = match type_info.kind() {
        PgTypeKind::Array(element) => element,
        _ => type_info,
    };
    element.name() == "TIMESTAMPTZ"
}

pub fn row_to_json(row: &PgRow) -> Vec<Value> {
    row.columns()
        .iter()
        .enumerate()
        .map(|(index, column)| cell_to_json(row, index, column.type_info()))
        .collect()
}

fn cell_to_json(row: &PgRow, index: usize, type_info: &PgTypeInfo) -> Value {
    let raw = match row.try_get_raw(index) {
        Ok(raw) if raw.is_null() => return Value::Null,
        Err(e) => return unsupported(format!("error: {e}")),
        Ok(raw) => raw,
    };
    let bytes = match raw.as_bytes() {
        Ok(bytes) => bytes,
        Err(e) => return unsupported(format!("error: {e}")),
    };
    // A prepared statement is answered in binary; text is what PostgreSQL
    // wrote, whatever the type.
    if raw.format() == PgValueFormat::Text {
        return text(bytes).unwrap_or_else(decode_error);
    }

    // An array column reports its own type, never the element's, so unwrap it
    // here and let one decoder read both forms.
    let (is_array, element) = match type_info.kind() {
        PgTypeKind::Array(element) => (true, element),
        _ => (false, type_info),
    };

    // A user-defined enum's OID is the enum's own, so it cannot be found in
    // `DECODED`. PostgreSQL sends the label as UTF-8 in both wire formats.
    if matches!(element.kind(), PgTypeKind::Enum(_)) && !is_array {
        return text(bytes).unwrap_or_else(|_| unsupported(element.name()));
    }

    let Some(builtin) = element.oid().and_then(|oid| builtin(oid.0)) else {
        return unsupported(element.name());
    };
    let decoded = if is_array {
        array(bytes, builtin)
    } else {
        scalar(bytes, builtin)
    };
    decoded.unwrap_or_else(decode_error)
}

fn decode_error(e: String) -> Value {
    unsupported(format!("decode error: {e}"))
}

/// Better than failing the whole query over one unknown type.
fn unsupported(what: impl std::fmt::Display) -> Value {
    Value::String(format!("<{what}>"))
}

fn scalar(bytes: &[u8], builtin: Builtin) -> Result<Value, String> {
    Ok(match builtin {
        Builtin::Bool => Value::Bool(u8::from_be_bytes(exact(bytes)?) != 0),
        Builtin::Int2 => Value::Number(i16::from_be_bytes(exact(bytes)?).into()),
        Builtin::Int4 => Value::Number(i32::from_be_bytes(exact(bytes)?).into()),
        Builtin::Int8 => i64_to_json(i64::from_be_bytes(exact(bytes)?)),
        Builtin::Float4 => f64_to_json(f32::from_be_bytes(exact(bytes)?).into()),
        Builtin::Float8 => f64_to_json(f64::from_be_bytes(exact(bytes)?)),
        Builtin::Numeric => Value::String(numeric(bytes)?),
        Builtin::Text => text(bytes)?,
        Builtin::Char => Value::String(one_byte(bytes)?),
        Builtin::Uuid => Value::String(
            uuid::Uuid::from_slice(bytes)
                .map_err(|e| e.to_string())?
                .to_string(),
        ),
        Builtin::Json => serde_json::from_slice(bytes).map_err(|e| e.to_string())?,
        Builtin::Jsonb => match bytes.split_first() {
            Some((1, document)) => serde_json::from_slice(document).map_err(|e| e.to_string())?,
            _ => return Err("jsonb in an unknown version".into()),
        },
        Builtin::Date => Value::String(date(i32::from_be_bytes(exact(bytes)?))),
        Builtin::Time => Value::String(time_of_day(i64::from_be_bytes(exact(bytes)?))?),
        Builtin::Timestamp => Value::String(timestamp(i64::from_be_bytes(exact(bytes)?), false)?),
        Builtin::Timestamptz => Value::String(timestamp(i64::from_be_bytes(exact(bytes)?), true)?),
        Builtin::Bytea => Value::String(hex(bytes)),
    })
}

fn exact<const N: usize>(bytes: &[u8]) -> Result<[u8; N], String> {
    bytes
        .try_into()
        .map_err(|_| format!("{} bytes where {N} were expected", bytes.len()))
}

/// The next `N` bytes, which a longer value goes on past.
fn take<const N: usize>(bytes: &mut &[u8]) -> Result<[u8; N], String> {
    if bytes.len() < N {
        return Err("the value ends early".into());
    }
    let (head, rest) = bytes.split_at(N);
    *bytes = rest;
    exact(head)
}

fn text(bytes: &[u8]) -> Result<Value, String> {
    std::str::from_utf8(bytes)
        .map(|text| Value::String(text.to_string()))
        .map_err(|e| e.to_string())
}

/// A `"char"` holds a byte, not a character, so one past ASCII is written in
/// octal, as PostgreSQL 15 and later write it and read it back. An older
/// server reads only the backslash, so there such a key names no row.
fn one_byte(bytes: &[u8]) -> Result<String, String> {
    Ok(match exact::<1>(bytes)? {
        [0] => String::new(),
        [byte] if byte.is_ascii() => char::from(byte).to_string(),
        [byte] => format!("\\{byte:03o}"),
    })
}

/// Nested arrays for each dimension. One that does not count from 1 is
/// written out as PostgreSQL writes it, since JSON has nowhere to keep where
/// its subscripts start; so is a document array of more than one dimension,
/// since its documents may be JSON arrays themselves.
fn array(mut bytes: &[u8], builtin: Builtin) -> Result<Value, String> {
    let dimensions = i32::from_be_bytes(take(&mut bytes)?);
    // Whether any element is null, then the element type's OID.
    take::<8>(&mut bytes)?;
    let mut lengths = Vec::new();
    let mut bounds = String::new();
    let mut shifted = false;
    for _ in 0..dimensions {
        let length = i32::from_be_bytes(take(&mut bytes)?);
        let lower = i32::from_be_bytes(take(&mut bytes)?);
        shifted |= lower != 1;
        let _ = write!(
            bounds,
            "[{lower}:{}]",
            i64::from(lower) + i64::from(length) - 1
        );
        lengths.push(length);
    }
    if lengths.is_empty() {
        return Ok(Value::Array(Vec::new()));
    }
    let documents = matches!(builtin, Builtin::Json | Builtin::Jsonb);
    if !shifted && !(documents && lengths.len() > 1) {
        return elements(&mut bytes, &lengths, builtin);
    }
    let mut literal = if shifted { bounds + "=" } else { String::new() };
    array_literal(&mut bytes, &lengths, builtin, &mut literal)?;
    Ok(Value::String(literal))
}

/// The next element's bytes, or `None` for a null one.
fn element<'a>(bytes: &mut &'a [u8]) -> Result<Option<&'a [u8]>, String> {
    let size = i32::from_be_bytes(take(bytes)?);
    if size == -1 {
        return Ok(None);
    }
    let size = usize::try_from(size).map_err(|e| e.to_string())?;
    if bytes.len() < size {
        return Err("the array ends early".into());
    }
    let (element, rest) = bytes.split_at(size);
    *bytes = rest;
    Ok(Some(element))
}

fn elements(bytes: &mut &[u8], lengths: &[i32], builtin: Builtin) -> Result<Value, String> {
    let Some((&length, inner)) = lengths.split_first() else {
        return match element(bytes)? {
            Some(element) => scalar(element, builtin),
            None => Ok(Value::Null),
        };
    };
    (0..length)
        .map(|_| elements(bytes, inner, builtin))
        .collect::<Result<_, _>>()
        .map(Value::Array)
}

/// PostgreSQL's array notation, quoting an element only where it would
/// otherwise be misread, as PostgreSQL does. It is written from the wire
/// rather than from decoded JSON, where a null element and a document that is
/// JSON's `null` are one value.
fn array_literal(
    bytes: &mut &[u8],
    lengths: &[i32],
    builtin: Builtin,
    out: &mut String,
) -> Result<(), String> {
    let Some((&length, inner)) = lengths.split_first() else {
        let Some(element) = element(bytes)? else {
            out.push_str("NULL");
            return Ok(());
        };
        let element = match scalar(element, builtin)? {
            Value::String(text) if !matches!(builtin, Builtin::Json | Builtin::Jsonb) => text,
            Value::Bool(true) if matches!(builtin, Builtin::Bool) => "t".into(),
            Value::Bool(false) if matches!(builtin, Builtin::Bool) => "f".into(),
            other => other.to_string(),
        };
        quote_element(&element, out);
        return Ok(());
    };
    out.push('{');
    for index in 0..length {
        if index > 0 {
            out.push(',');
        }
        array_literal(bytes, inner, builtin, out)?;
    }
    out.push('}');
    Ok(())
}

/// As PostgreSQL writes one, quoted only where it would be misread.
pub fn quote_element(element: &str, out: &mut String) {
    let quoted = element.is_empty()
        || element.eq_ignore_ascii_case("NULL")
        || element.chars().any(|c| {
            matches!(c, '{' | '}' | ',' | '"' | '\\') || c.is_ascii_whitespace() || c == '\x0b'
        });
    if !quoted {
        out.push_str(element);
        return;
    }
    out.push('"');
    for c in element.chars() {
        if matches!(c, '"' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
}

/// Base-10000 digits, most significant first; the first is worth
/// 10000^`weight`, and those not sent are zero. Every digit sent is written,
/// with no zeros past the last that is not one.
fn numeric(mut bytes: &[u8]) -> Result<String, String> {
    let count = i16::from_be_bytes(take(&mut bytes)?);
    let weight = i32::from(i16::from_be_bytes(take(&mut bytes)?));
    let sign = u16::from_be_bytes(take(&mut bytes)?);
    // The display scale, which is the server's to apply, not the value's.
    take::<2>(&mut bytes)?;
    match sign {
        0xC000 => return Ok("NaN".into()),
        0xD000 => return Ok("Infinity".into()),
        0xF000 => return Ok("-Infinity".into()),
        0x0000 | 0x4000 => {}
        _ => return Err(format!("a numeric signed {sign:#06x}")),
    }
    let digits = (0..count)
        .map(|_| take(&mut bytes).map(i16::from_be_bytes))
        .collect::<Result<Vec<_>, _>>()?;
    let at = |position: i32| {
        usize::try_from(weight - position)
            .ok()
            .and_then(|index| digits.get(index))
            .copied()
            .unwrap_or(0)
    };

    let mut out = String::new();
    if sign == 0x4000 {
        out.push('-');
    }
    if weight < 0 {
        out.push('0');
    } else {
        let _ = write!(out, "{}", at(weight));
        for position in (0..weight).rev() {
            let _ = write!(out, "{:04}", at(position));
        }
    }
    let lowest = weight - i32::from(count) + 1;
    if lowest < 0 {
        out.push('.');
        for position in (lowest..0).rev() {
            let _ = write!(out, "{:04}", at(position));
        }
    }
    Ok(without_padding(out))
}

/// Groups of four digits leave zeros past the last one that counts.
fn without_padding(numeric: String) -> String {
    if !numeric.contains('.') {
        return numeric;
    }
    let trimmed = numeric.trim_end_matches('0');
    trimmed.strip_suffix('.').unwrap_or(trimmed).to_string()
}

const MICROS_PER_DAY: i64 = 86_400_000_000;

/// Days from 2000-01-01, PostgreSQL's epoch, to the proleptic Gregorian date,
/// with year 0 for 1 BC as astronomers count.
fn civil(days: i64) -> (i64, u8, u8) {
    // Howard Hinnant's `civil_from_days`, counted from 0000-03-01.
    let z = days + 730_425;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    // Both are in range by construction.
    (year, month as u8, day as u8)
}

/// Within years 1 to 9999 a point in time is written in `time`'s notation,
/// which is the one the grid reads to move it into a zone. Past them, `time`
/// holds no date, and it is written as PostgreSQL writes it, BC last.
fn in_time(year: i64) -> bool {
    (1..=9999).contains(&year)
}

fn calendar_date(year: i64, month: u8, day: u8) -> String {
    if year <= 0 {
        format!("{:04}-{month:02}-{day:02}", 1 - year)
    } else {
        format!("{year:04}-{month:02}-{day:02}")
    }
}

fn era(year: i64) -> &'static str {
    if year <= 0 {
        " BC"
    } else {
        ""
    }
}

fn date(days: i32) -> String {
    match days {
        i32::MAX => "infinity".into(),
        i32::MIN => "-infinity".into(),
        days => {
            let (year, month, day) = civil(days.into());
            format!("{}{}", calendar_date(year, month, day), era(year))
        }
    }
}

/// `24:00:00` is a time of day to PostgreSQL, though not to `time`.
fn time_of_day(micros: i64) -> Result<String, String> {
    if micros == MICROS_PER_DAY {
        return Ok("24:00:00".into());
    }
    let (hour, minute, second, micro) = clock(micros);
    time::Time::from_hms_micro(hour, minute, second, micro)
        .map(|time| time.to_string())
        .map_err(|e| e.to_string())
}

fn clock(micros: i64) -> (u8, u8, u8, u32) {
    let seconds = micros / 1_000_000;
    // Each is in range for any `micros` below a day.
    (
        (seconds / 3600) as u8,
        (seconds / 60 % 60) as u8,
        (seconds % 60) as u8,
        (micros % 1_000_000) as u32,
    )
}

/// Microseconds from 2000-01-01 00:00, in UTC for a `timestamptz`.
fn timestamp(micros: i64, instant: bool) -> Result<String, String> {
    match micros {
        i64::MAX => return Ok("infinity".into()),
        i64::MIN => return Ok("-infinity".into()),
        _ => {}
    }
    let (year, month, day) = civil(micros.div_euclid(MICROS_PER_DAY));
    let (hour, minute, second, micro) = clock(micros.rem_euclid(MICROS_PER_DAY));
    if in_time(year) {
        // `i32` and `Month` hold any year `in_time` lets through.
        let date = time::Date::from_calendar_date(
            year as i32,
            time::Month::try_from(month).map_err(|e| e.to_string())?,
            day,
        )
        .map_err(|e| e.to_string())?;
        let time =
            time::Time::from_hms_micro(hour, minute, second, micro).map_err(|e| e.to_string())?;
        let local = time::PrimitiveDateTime::new(date, time);
        return Ok(if instant {
            local.assume_utc().to_string()
        } else {
            local.to_string()
        });
    }

    let mut out = format!(
        "{} {hour:02}:{minute:02}:{second:02}",
        calendar_date(year, month, day)
    );
    if micro > 0 {
        let fraction = format!("{micro:06}");
        out.push('.');
        out.push_str(fraction.trim_end_matches('0'));
    }
    if instant {
        out.push_str("+00");
    }
    out.push_str(era(year));
    Ok(out)
}

fn i64_to_json(value: i64) -> Value {
    // `i64::MIN.abs()` has no positive i64 to be, so compare the magnitudes.
    if value.unsigned_abs() <= SAFE_INTEGER.unsigned_abs() {
        Value::Number(value.into())
    } else {
        Value::String(value.to_string())
    }
}

fn f64_to_json(value: f64) -> Value {
    // NaN and the infinities have no JSON number form.
    Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or_else(|| Value::String(value.to_string()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::from("\\x"), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use serde_json::json;

    use super::*;

    #[test]
    fn bytea_renders_in_postgres_hex_notation() {
        assert_eq!(hex(&[0x00, 0xff, 0x10]), "\\x00ff10");
        assert_eq!(hex(&[]), "\\x");
    }

    #[test]
    fn numerics_keep_their_digits_and_lose_the_padding() {
        for (padded, expected) in [
            ("12.3400", "12.34"),
            ("100", "100"),
            ("0.00000100", "0.000001"),
            ("0.0000", "0"),
            ("-1.2000", "-1.2"),
        ] {
            assert_eq!(without_padding(padded.to_string()), expected);
        }
    }

    #[test]
    fn days_count_from_2000_in_the_proleptic_gregorian_calendar() {
        let epoch = time::Date::from_calendar_date(2000, time::Month::January, 1).unwrap();
        for days in (-800_000..800_000).step_by(997).chain([-1, 0, 59, 60]) {
            let expected = epoch + time::Duration::days(days);
            assert_eq!(
                civil(days),
                (
                    i64::from(expected.year()),
                    u8::from(expected.month()),
                    expected.day()
                ),
                "{days}"
            );
        }
        // 4713 BC, the first day PostgreSQL holds, is year -4712 to astronomers.
        assert_eq!(date(-2_451_545), "4714-11-24 BC");
    }

    /// `numeric`'s wire form: count, weight, sign, scale, then the digits.
    fn numeric_bytes(weight: i16, sign: u16, digits: &[i16]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend((digits.len() as i16).to_be_bytes());
        bytes.extend(weight.to_be_bytes());
        bytes.extend(sign.to_be_bytes());
        bytes.extend(0u16.to_be_bytes());
        for digit in digits {
            bytes.extend(digit.to_be_bytes());
        }
        bytes
    }

    #[test]
    fn numerics_are_written_from_their_base_10000_digits() {
        for (weight, sign, digits, expected) in [
            (0, 0x0000, &[12, 3400][..], "12.34"),
            (1, 0x0000, &[1][..], "10000"),
            (-2, 0x0000, &[100][..], "0.000001"),
            (0, 0x0000, &[][..], "0"),
            (0, 0x4000, &[1, 2000][..], "-1.2"),
            (2, 0x0000, &[1, 0, 1][..], "100000001"),
            (0, 0xC000, &[][..], "NaN"),
            (0, 0xD000, &[][..], "Infinity"),
            (0, 0xF000, &[][..], "-Infinity"),
        ] {
            assert_eq!(
                numeric(&numeric_bytes(weight, sign, digits)).unwrap(),
                expected
            );
        }
        assert!(numeric(&numeric_bytes(0, 0x1234, &[])).is_err());
        assert!(numeric(&numeric_bytes(0, 0, &[1])[..9]).is_err());
    }

    /// An array's wire form: each dimension's length and lower bound, then
    /// each element's size and bytes, `None` for a null one.
    fn array_bytes(dimensions: &[(i32, i32)], elements: &[Option<&[u8]>]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend((dimensions.len() as i32).to_be_bytes());
        bytes.extend([0; 8]);
        for (length, lower) in dimensions {
            bytes.extend(length.to_be_bytes());
            bytes.extend(lower.to_be_bytes());
        }
        for element in elements {
            match element {
                Some(element) => {
                    bytes.extend((element.len() as i32).to_be_bytes());
                    bytes.extend(*element);
                }
                None => bytes.extend((-1i32).to_be_bytes()),
            }
        }
        bytes
    }

    #[test]
    fn an_array_element_is_quoted_only_where_it_would_be_misread() {
        let words: [Option<&[u8]>; 8] = [
            Some(b"a"),
            Some(b""),
            Some(b"null"),
            Some(br#"x"y\z"#),
            Some(b"{"),
            Some(b" "),
            None,
            Some("é".as_bytes()),
        ];
        assert_eq!(
            array(&array_bytes(&[(2, 0), (4, 1)], &words), Builtin::Text).unwrap(),
            json!(r#"[0:1][1:4]={{a,"","null","x\"y\\z"},{"{"," ",NULL,é}}"#)
        );
        assert_eq!(
            array(
                &array_bytes(&[(2, 0)], &[Some(&[1]), Some(&[0])]),
                Builtin::Bool
            )
            .unwrap(),
            json!("[0:1]={t,f}")
        );
    }

    #[test]
    fn a_document_array_of_more_than_one_dimension_is_written_out() {
        let documents: [Option<&[u8]>; 4] = [
            Some(b"\x01{\"a\": 1}"),
            Some(b"\x01\"s\""),
            Some(b"\x01[1, 2]"),
            Some(b"\x01null"),
        ];
        // Read as JSON, a document that is an array would pass for a dimension.
        assert_eq!(
            array(&array_bytes(&[(2, 1), (2, 1)], &documents), Builtin::Jsonb).unwrap(),
            json!(r#"{{"{\"a\":1}","\"s\""},{"[1,2]","null"}}"#)
        );
        // A null element is not JSON's `null`.
        assert_eq!(
            array(
                &array_bytes(&[(2, 0)], &[None, Some(b"\x01null")]),
                Builtin::Jsonb
            )
            .unwrap(),
            json!(r#"[0:1]={NULL,"null"}"#)
        );
        assert_eq!(
            array(&array_bytes(&[(2, 1)], &documents[2..]), Builtin::Jsonb).unwrap(),
            json!([[1, 2], null])
        );
    }

    #[test]
    fn a_char_past_ascii_is_written_in_octal() {
        assert_eq!(one_byte(b"x").unwrap(), "x");
        assert_eq!(one_byte(&[0x80]).unwrap(), "\\200");
        assert_eq!(one_byte(&[0]).unwrap(), "");
        assert!(one_byte(b"xy").is_err());
    }

    #[test]
    fn a_truncated_array_is_an_error_rather_than_a_guess() {
        let mut bytes = Vec::new();
        for word in [1i32, 0, 23, 2, 1, 4, 7] {
            bytes.extend(word.to_be_bytes());
        }
        // The second of two elements is missing.
        assert!(array(&bytes, Builtin::Int4).is_err());
    }

    #[test]
    fn integers_past_the_safe_range_become_strings() {
        assert_eq!(
            i64_to_json(SAFE_INTEGER),
            Value::Number(SAFE_INTEGER.into())
        );
        assert_eq!(
            i64_to_json(SAFE_INTEGER + 1),
            Value::String("9007199254740992".into())
        );
        assert_eq!(
            i64_to_json(-SAFE_INTEGER - 1),
            Value::String("-9007199254740992".into())
        );
        assert_eq!(
            i64_to_json(i64::MIN),
            Value::String("-9223372036854775808".into())
        );
    }

    #[test]
    fn floats_without_a_json_form_become_strings() {
        assert_eq!(
            f64_to_json(1.5),
            Value::Number(Number::from_f64(1.5).unwrap())
        );
        assert_eq!(f64_to_json(f64::NAN), Value::String("NaN".into()));
        assert_eq!(f64_to_json(f64::INFINITY), Value::String("inf".into()));
    }

    /// As the server splits a number: into groups of four digits either way
    /// from the point, without the groups of zeros at either end.
    fn sent(whole: &str, fraction: &str, negative: bool) -> Vec<u8> {
        let whole = format!("{}{whole}", "0".repeat((4 - whole.len() % 4) % 4));
        let fraction = format!("{fraction}{}", "0".repeat((4 - fraction.len() % 4) % 4));
        let mut weight = (whole.len() / 4) as i16 - 1;
        let mut digits: Vec<i16> = (whole + &fraction)
            .as_bytes()
            .chunks(4)
            .map(|group| std::str::from_utf8(group).unwrap().parse().unwrap())
            .collect();
        while digits.first() == Some(&0) {
            digits.remove(0);
            weight -= 1;
        }
        while digits.last() == Some(&0) {
            digits.pop();
        }
        numeric_bytes(weight, if negative { 0x4000 } else { 0 }, &digits)
    }

    proptest! {
        #[test]
        fn a_numeric_keeps_every_digit(
            whole in "0|[1-9][0-9]{0,30}", fraction in "([0-9]{0,30}[1-9])?", negative in any::<bool>()
        ) {
            // PostgreSQL has no negative zero.
            let negative = negative && (whole != "0" || !fraction.is_empty());
            let sign = if negative { "-" } else { "" };
            let point = if fraction.is_empty() { "" } else { "." };
            prop_assert_eq!(
                numeric(&sent(&whole, &fraction, negative)).unwrap(),
                format!("{sign}{whole}{point}{fraction}")
            );
        }

        #[test]
        fn a_day_is_the_one_after_the_day_before(days in any::<i32>()) {
            let (year, month, day) = civil(days.into());
            let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
            let length = match month {
                2 => 28 + u8::from(leap),
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            let next = match (month, day) {
                (12, 31) => (year + 1, 1, 1),
                _ if day == length => (year, month + 1, 1),
                _ => (year, month, day + 1),
            };
            prop_assert_eq!(civil(i64::from(days) + 1), next);
        }

        #[test]
        fn bytes_that_are_no_value_are_an_error_rather_than_a_panic(bytes in any::<Vec<u8>>()) {
            for (_, builtin) in DECODED {
                let _ = scalar(&bytes, *builtin);
            }
        }
    }
}

/// What only a PostgreSQL can say; see `testing` for which one, and when it is skipped.
#[cfg(test)]
mod live {
    use proptest::collection::vec;
    use proptest::option;
    use proptest::prelude::*;
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;
    use serde_json::json;

    use crate::drivers::postgres::testing::*;
    use crate::sql_text::{quote_literal, Dialect};

    #[tokio::test(flavor = "multi_thread")]
    async fn values_reach_the_frontend_as_json() {
        let Some(session) = session_or_skip().await else {
            return;
        };

        let result = run(
            &session,
            "SELECT 9007199254740993::int8 AS big,
                    1.25::float8 AS float,
                    12.34::numeric AS exact,
                    '{\"a\": 1}'::jsonb AS document,
                    ARRAY[1, NULL, 3]::int4[] AS numbers,
                    '\\x0a0b'::bytea AS bytes,
                    '2026-09-20'::date AS day,
                    '00000000-0000-0000-0000-000000000001'::uuid AS identifier,
                    '2026-09-20 01:02:03.25'::timestamp AS moment,
                    '2026-09-20 01:02:03+09'::timestamptz AS instant,
                    '01:02:03'::time AS clock,
                    -1.5::float4 AS small,
                    -2::int2 AS tiny,
                    'ab'::char(3) AS padded,
                    'pg_class'::name AS identifier_name,
                    0.00000100::numeric AS tiny_exact,
                    -100000000000000000000::numeric AS huge_exact,
                    ARRAY['a b', NULL]::text[] AS words,
                    ARRAY['{\"a\": 1}', '2']::jsonb[] AS documents,
                    ARRAY[true, false] AS flags",
        )
        .await
        .unwrap();

        assert_eq!(
            result.rows[0],
            vec![
                // Past 2^53 a JSON number would reach JavaScript rounded.
                json!("9007199254740993"),
                json!(1.25),
                json!("12.34"),
                json!({"a": 1}),
                json!([1, null, 3]),
                json!("\\x0a0b"),
                json!("2026-09-20"),
                json!("00000000-0000-0000-0000-000000000001"),
                json!("2026-09-20 1:02:03.25"),
                // In UTC and in `time`'s notation, which the grid moves into a zone.
                json!("2026-09-19 16:02:03.0 +00:00:00"),
                json!("1:02:03.0"),
                json!(-1.5),
                json!(-2),
                json!("ab "),
                json!("pg_class"),
                json!("0.000001"),
                // Written out, as PostgreSQL writes it, not in an exponent.
                json!("-100000000000000000000"),
                json!(["a b", null]),
                json!([{"a": 1}, 2]),
                json!([true, false]),
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_value_past_what_rust_types_hold_reads_as_postgres_writes_it() {
        let Some(session) = session_or_skip().await else {
            return;
        };

        let result = run(
            &session,
            "SELECT '{{1,2},{3,NULL}}'::int4[] AS grid,
                    '[0:1]={a,\"b c\"}'::text[] AS shifted,
                    '{}'::int4[] AS empty,
                    'infinity'::date AS forever,
                    '-infinity'::timestamp AS never,
                    '10000-01-02'::date AS far,
                    '0044-03-15 BC'::date AS ides,
                    '0044-03-15 12:30:00.25 BC'::timestamp AS ides_noon,
                    '10000-01-01 01:02:03.5+00'::timestamptz AS far_instant,
                    '24:00:00'::time AS midnight,
                    'NaN'::numeric AS nan,
                    '-Infinity'::numeric AS negative_infinity,
                    ARRAY['NaN', 'Infinity', '1.50']::numeric[] AS exacts,
                    'x'::\"char\" AS letter,
                    '\\200'::\"char\" AS high_byte,
                    'infinity'::timestamptz AS always,
                    '10000-01-01'::timestamp AS far_midnight,
                    '[0:1]={t,f}'::bool[] AS shifted_flags,
                    '[0:1]={true,false}'::jsonb[] AS shifted_documents,
                    '(1,2)'::point AS not_decoded",
        )
        .await
        .unwrap();

        assert_eq!(
            result.rows[0],
            vec![
                json!([[1, 2], [3, null]]),
                // The subscripts are part of the value, and JSON has no place for them.
                json!("[0:1]={a,\"b c\"}"),
                json!([]),
                json!("infinity"),
                json!("-infinity"),
                json!("10000-01-02"),
                json!("0044-03-15 BC"),
                json!("0044-03-15 12:30:00.25 BC"),
                json!("10000-01-01 01:02:03.5+00"),
                json!("24:00:00"),
                json!("NaN"),
                json!("-Infinity"),
                json!(["NaN", "Infinity", "1.5"]),
                json!("x"),
                json!("\\200"),
                json!("infinity"),
                json!("10000-01-01 00:00:00"),
                json!("[0:1]={t,f}"),
                json!("[0:1]={true,false}"),
                json!("<POINT>"),
            ]
        );
    }

    /// Values drawn at random, all read in one query: the server is asked how
    /// it writes each, so what is expected is not this module's own idea.
    #[tokio::test(flavor = "multi_thread")]
    async fn any_value_written_out_is_written_as_postgres_writes_it() {
        let Some(session) = session_or_skip().await else {
            return;
        };
        let word = option::of(r#"[aA{}",\\ \t\né\u{a0}]{0,3}|null|NULL"#);
        let words = vec(word, 1..4).prop_map(|words| {
            let last = words.len() - 1;
            let words: Vec<String> = words
                .iter()
                .map(|word| {
                    word.as_ref()
                        .map_or("NULL".into(), |word| quote_literal(word, Dialect::Postgres))
                })
                .collect();
            format!(
                "('[0:{last}]=' || ARRAY[{}]::text[]::text)::text[]",
                words.join(",")
            )
        });
        let number = r"-?[0-9]{1,30}(\.[0-9]{1,30})?".prop_map(|n| format!("'{n}'::numeric"));
        // Every day PostgreSQL holds.
        let day = (-2_451_545..=2_145_031_948).prop_map(|n| format!("'2000-01-01'::date + ({n})"));
        // Past the years `time` holds, up to the last microsecond.
        let moment =
            (252_455_616_000i64..=9_223_371_331_199, 0..1_000_000).prop_map(|(seconds, micros)| {
                format!("'2000-01-01'::timestamp + '{seconds} s {micros} us'::interval")
            });
        for (value, written) in [
            (words.boxed(), "v::text"),
            (number.boxed(), "trim_scale(v)::text"),
            (day.boxed(), "v::text"),
            (moment.boxed(), "v::text"),
        ] {
            let mut runner = TestRunner::default();
            let values = vec(value, ROW_LIMIT)
                .new_tree(&mut runner)
                .unwrap()
                .current();
            let rows: Vec<String> = values.iter().map(|value| format!("({value})")).collect();
            let sql = format!(
                "SELECT v, {written} FROM (VALUES {}) AS t (v)",
                rows.join(",")
            );
            let result = run(&session, &sql).await.unwrap();
            assert_eq!(result.rows.len(), ROW_LIMIT);
            for (row, value) in result.rows.iter().zip(&values) {
                assert_eq!(row[0], row[1], "{value}");
            }
        }
    }
}
