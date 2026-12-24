//! How a statement's text splits into names, strings and comments, and how a
//! value is written into it so that the split around it stays as it was.
//!
//! `verus/lib.rs` has Verus prove this module: each function against how the
//! databases read SQL, which `proof.rs` writes down, and `fill` against what
//! that makes of its result. The attributes only Verus sees are the contracts.
//! Everything works on bytes: all that is looked for is ASCII, which is never
//! part of a longer character, so every offset found is a character's edge.

#[cfg(verus_only)]
mod proof;
#[cfg(verus_only)]
use proof::*;
#[cfg(verus_only)]
use vstd::prelude::*;

// Verus is not asked about `String`.
#[cfg(not(verus_only))]
mod strings;
#[cfg(not(verus_only))]
pub use strings::{quote_element, quote_literal, quote_name, string};

/// The drivers quote differently, so they disagree on what is a blank.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(verus_only, verus_verify)]
pub enum Dialect {
    Postgres,
    BigQuery,
}

/// How a quote is written inside a quoted text.
#[derive(Clone, Copy)]
#[cfg_attr(verus_only, verus_verify)]
pub struct Style {
    pub doubles: bool,
    pub backslashes: bool,
}

/// What may follow what in a run of bytes read as one.
#[derive(Clone, Copy)]
#[cfg_attr(verus_only, verus_verify)]
pub enum Run {
    /// A blank's name.
    Name,
    /// The tag of a dollar quote.
    Tag,
    /// A name, keyword or number of the statement's own.
    Word,
}

/// A value for a blank.
#[derive(Clone, Copy)]
#[cfg_attr(verus_only, verus_verify)]
pub enum Value<'a> {
    Text(&'a [u8]),
    /// Written as it is unless it is a number.
    Number(&'a [u8]),
    True,
    False,
    Null,
    /// SQL, written as it is, so nothing holds of what comes of it.
    Raw(&'a [u8]),
}

#[cfg_attr(verus_only, verus_spec(yes => ensures yes == in_run(byte, run)))]
fn is_in(byte: u8, run: Run) -> bool {
    let name = matches!(byte, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_');
    match run {
        Run::Name => name,
        Run::Tag => name || byte >= 0x80,
        Run::Word => name || byte >= 0x80 || byte == b'$',
    }
}

#[cfg_attr(verus_only, verus_spec(yes => ensures yes == quote_byte(byte)))]
fn is_quote(byte: u8) -> bool {
    matches!(byte, b'\'' | b'"' | b'`')
}

/// Whether a value written against this byte could be read together with it.
#[cfg_attr(verus_only, verus_spec(yes => ensures yes == joining(byte)))]
fn joins(byte: u8) -> bool {
    is_in(byte, Run::Word) || is_quote(byte) || byte == b'.' || byte == b'@'
}

/// A backquote is BigQuery's quoted name, and not PostgreSQL at all.
#[cfg_attr(verus_only, verus_spec(style => ensures style == style_of(quote, dialect)))]
fn style(quote: u8, dialect: Dialect) -> Style {
    let doubles = matches!(dialect, Dialect::Postgres) && quote != b'`';
    Style {
        doubles,
        backslashes: !doubles,
    }
}

/// PostgreSQL's `E'…'`.
#[cfg_attr(verus_only, verus_spec(style => ensures style == escape_style()))]
fn escape_string() -> Style {
    Style {
        doubles: true,
        backslashes: true,
    }
}

#[cfg_attr(verus_only, verus_spec(end =>
    requires at <= sql@.len(),
    ensures end == run_end(sql@, at as int, run), at <= end <= sql@.len(),
))]
fn after_run(sql: &[u8], at: usize, run: Run) -> usize {
    let mut next = at;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            at <= next <= sql@.len(),
            run_end(sql@, at as int, run) == run_end(sql@, next as int, run),
        decreases sql@.len() - next,
    ))]
    while next < sql.len() && is_in(sql[next], run) {
        next += 1;
    }
    next
}

/// Past the quote that closes a text whose first byte is at `at`, or the end of
/// an unclosed one.
#[cfg_attr(verus_only, verus_spec(end =>
    requires at <= sql@.len(),
    ensures end == text_end(sql@, at as int, quote, style), at <= end <= sql@.len(),
))]
fn after_text(sql: &[u8], at: usize, quote: u8, style: Style) -> usize {
    let mut next = at;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            at <= next <= sql@.len(),
            text_end(sql@, at as int, quote, style) == text_end(sql@, next as int, quote, style),
        decreases sql@.len() - next,
    ))]
    while next < sql.len() {
        let pair = sql.len() - next >= 2;
        if style.backslashes && sql[next] == b'\\' {
            if !pair {
                return sql.len();
            }
            next += 2;
        } else if sql[next] == quote {
            if !(style.doubles && pair && sql[next + 1] == quote) {
                return next + 1;
            }
            next += 2;
        } else {
            next += 1;
        }
    }
    sql.len()
}

/// As `after_text`, for what three quotes open and close.
#[cfg_attr(verus_only, verus_spec(end =>
    requires at <= sql@.len(),
    ensures end == triple_end(sql@, at as int, quote), at <= end <= sql@.len(),
))]
fn after_triple(sql: &[u8], at: usize, quote: u8) -> usize {
    let mut next = at;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            at <= next <= sql@.len(),
            triple_end(sql@, at as int, quote) == triple_end(sql@, next as int, quote),
        decreases sql@.len() - next,
    ))]
    while next < sql.len() {
        if sql[next] == b'\\' {
            if sql.len() - next < 2 {
                return sql.len();
            }
            next += 2;
        } else if opens_triple(sql, next, quote) {
            return next + 3;
        } else {
            next += 1;
        }
    }
    sql.len()
}

#[cfg_attr(verus_only, verus_spec(yes =>
    requires at <= sql@.len(),
    ensures yes == triple_at(sql@, at as int, quote),
))]
fn opens_triple(sql: &[u8], at: usize, quote: u8) -> bool {
    sql.len() - at >= 3 && sql[at] == quote && sql[at + 1] == quote && sql[at + 2] == quote
}

/// Past the quoted text or name that opens at `at`.
#[cfg_attr(verus_only, verus_spec(end =>
    requires at < sql@.len(),
    ensures end == quoted_end(sql@, at as int, dialect), at < end <= sql@.len(),
))]
pub fn after_quoted(sql: &[u8], at: usize, dialect: Dialect) -> usize {
    let quote = sql[at];
    if matches!(dialect, Dialect::BigQuery) && quote != b'`' && opens_triple(sql, at, quote) {
        after_triple(sql, at + 3, quote)
    } else {
        after_text(sql, at + 1, quote, style(quote, dialect))
    }
}

/// Past the comment that opens at `at`, if one does.
#[cfg_attr(verus_only, verus_spec(end =>
    requires at < sql@.len(),
    ensures
        end.is_some() == comment_at(sql@, at as int, dialect),
        end matches Some(end) ==>
            end == comment_end(sql@, at as int, dialect) && at < end <= sql@.len(),
))]
pub fn after_comment(sql: &[u8], at: usize, dialect: Dialect) -> Option<usize> {
    let pair = sql.len() - at >= 2;
    if pair && sql[at] == b'/' && sql[at + 1] == b'*' {
        // PostgreSQL nests them; to GoogleSQL the first end is the end.
        return Some(after_block(
            sql,
            at + 2,
            matches!(dialect, Dialect::Postgres),
        ));
    }
    let hash = matches!(dialect, Dialect::BigQuery) && sql[at] == b'#';
    if !(hash || pair && sql[at] == b'-' && sql[at + 1] == b'-') {
        return None;
    }
    let mut next = at;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            at <= next <= sql@.len(),
            line_end(sql@, at as int) == line_end(sql@, next as int),
        ensures
            next == sql@.len() || line_break(sql@[next as int]),
        decreases sql@.len() - next,
    ))]
    while next < sql.len() && sql[next] != b'\n' && sql[next] != b'\r' {
        next += 1;
    }
    Some(if next < sql.len() { next + 1 } else { next })
}

#[cfg_attr(verus_only, verus_spec(end =>
    requires at <= sql@.len(),
    ensures end == block_end(sql@, at as int, 1, nests), at <= end <= sql@.len(),
))]
fn after_block(sql: &[u8], at: usize, nests: bool) -> usize {
    let mut depth: usize = 1;
    let mut next = at;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            at <= next <= sql@.len(),
            1 <= depth <= next - at + 1,
            block_end(sql@, at as int, 1, nests)
                == block_end(sql@, next as int, depth as nat, nests),
        decreases sql@.len() - next,
    ))]
    while next < sql.len() {
        let pair = sql.len() - next >= 2;
        if nests && pair && sql[next] == b'/' && sql[next + 1] == b'*' {
            depth += 1;
            next += 2;
        } else if pair && sql[next] == b'*' && sql[next + 1] == b'/' {
            if depth == 1 {
                return next + 2;
            }
            depth -= 1;
            next += 2;
        } else {
            next += 1;
        }
    }
    sql.len()
}

/// Past the opening tag of a dollar quote, `$$` or `$tag$`, if one is at `at`.
#[cfg_attr(verus_only, verus_spec(end =>
    requires at < sql@.len(),
    ensures
        end.is_some() == tag_at(sql@, at as int),
        end matches Some(end) ==>
            end == run_end(sql@, at + 1, Run::Tag) + 1 && at + 2 <= end <= sql@.len(),
))]
fn after_tag(sql: &[u8], at: usize) -> Option<usize> {
    if sql[at] != b'$' || sql.len() - at < 2 || sql[at + 1].is_ascii_digit() {
        return None;
    }
    let close = after_run(sql, at + 1, Run::Tag);
    if close < sql.len() && sql[close] == b'$' {
        Some(close + 1)
    } else {
        None
    }
}

/// Past the next `sql[tag..body]` from `at`.
#[cfg_attr(verus_only, verus_spec(end =>
    requires tag < body <= at <= sql@.len(),
    ensures
        end == dollar_end(sql@, at as int, sql@.subrange(tag as int, body as int)),
        at <= end <= sql@.len(),
))]
fn after_dollars(sql: &[u8], at: usize, tag: usize, body: usize) -> usize {
    let length = body - tag;
    let mut next = at;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            tag < body <= at <= next <= sql@.len(),
            length == body - tag,
            dollar_end(sql@, at as int, sql@.subrange(tag as int, body as int))
                == dollar_end(sql@, next as int, sql@.subrange(tag as int, body as int)),
        decreases sql@.len() - next,
    ))]
    while sql.len() - next >= length {
        let mut same = 0;
        #[cfg_attr(verus_only, verus_spec(
            invariant
                tag < body <= next,
                length == body - tag,
                next + length <= sql@.len() <= usize::MAX,
                same <= length,
                forall|i: int| 0 <= i < same ==> #[trigger] sql@[next + i] == sql@[tag + i],
            ensures
                same < length ==> sql@[next + same] != sql@[tag + same],
            decreases length - same,
        ))]
        while same < length && sql[next + same] == sql[tag + same] {
            same += 1;
        }
        #[cfg(verus_only)]
        proof! {
            let here = sql@.subrange(next as int, next + length);
            let wanted = sql@.subrange(tag as int, body as int);
            if same == length {
                assert forall|i: int| 0 <= i < length implies here[i] == wanted[i] by {
                    assert(sql@[next + i] == sql@[tag + i]);
                }
                assert(here =~= wanted);
            } else {
                assert(here[same as int] != wanted[same as int]);
            }
        }
        if same == length {
            return next + length;
        }
        next += 1;
    }
    sql.len()
}

/// Whether the `@` at `at` opens a blank, and where what it opens ends. `@@name`
/// is a system variable in GoogleSQL, and an operator in PostgreSQL.
#[cfg_attr(verus_only, verus_spec(found =>
    requires at < sql@.len(),
    ensures
        found.0 == blank_at(sql@, at as int),
        found.1 == at_end(sql@, at as int),
        at < found.1 <= sql@.len(),
))]
fn after_at(sql: &[u8], at: usize) -> (bool, usize) {
    let system = sql.len() - at >= 2 && sql[at + 1] == b'@';
    let start = if system { at + 2 } else { at + 1 };
    if start == sql.len() || sql[start].is_ascii_digit() {
        return (false, start);
    }
    let end = after_run(sql, start, Run::Name);
    (!system && end > start, end)
}

/// Past the name, string, comment or other byte that starts at `at`.
#[cfg_attr(verus_only, verus_spec(end =>
    requires at < sql@.len(),
    ensures end == lexeme_end(sql@, at as int, dialect), at < end <= sql@.len(),
))]
fn after_lexeme(sql: &[u8], at: usize, dialect: Dialect) -> usize {
    let postgres = matches!(dialect, Dialect::Postgres);
    let byte = sql[at];
    if is_quote(byte) {
        return after_quoted(sql, at, dialect);
    }
    if let Some(end) = after_comment(sql, at, dialect) {
        return end;
    }
    if byte == b'@' {
        return after_at(sql, at).1;
    }
    if postgres {
        if let Some(body) = after_tag(sql, at) {
            return after_dollars(sql, body, at, body);
        }
    }
    if !is_in(byte, Run::Word) {
        return at + 1;
    }
    // A word as a whole, so the `$` of `a$b` does not open a dollar quote, nor
    // the `e` of `name'…'` an escape string.
    let end = after_run(sql, at + 1, Run::Word);
    let escapes = postgres && end == at + 1 && (byte == b'E' || byte == b'e');
    if escapes && end < sql.len() && sql[end] == b'\'' {
        after_text(sql, end + 1, b'\'', escape_string())
    } else {
        end
    }
}

/// Where each blank is, from its `@`.
#[cfg_attr(verus_only, verus_spec(found =>
    ensures
        spans(found@)
            == blanks_from(sql@, 0, dialect),
))]
pub fn blanks(sql: &[u8], dialect: Dialect) -> Vec<(usize, usize)> {
    let mut found: Vec<(usize, usize)> = Vec::new();
    let mut at = 0;
    #[cfg(verus_only)]
    proof! {
        assert(spans(found@)
            + blanks_from(sql@, 0, dialect) =~= blanks_from(sql@, 0, dialect));
    }
    #[cfg_attr(verus_only, verus_spec(
        invariant
            at <= sql@.len(),
            spans(found@)
                + blanks_from(sql@, at as int, dialect) == blanks_from(sql@, 0, dialect),
        decreases sql@.len() - at,
    ))]
    while at < sql.len() {
        #[cfg(verus_only)]
        proof_decl! { let ghost before = spans(found@); }
        let end = after_lexeme(sql, at, dialect);
        if sql[at] == b'@' && after_at(sql, at).0 {
            found.push((at, end));
        }
        #[cfg(verus_only)]
        proof! {
            let after =
                spans(found@);
            assert(after + blanks_from(sql@, end as int, dialect)
                =~= before + blanks_from(sql@, at as int, dialect));
        }
        at = end;
    }
    #[cfg(verus_only)]
    proof! {
        assert(spans(found@)
            + blanks_from(sql@, at as int, dialect)
            =~= spans(found@));
    }
    found
}

#[cfg_attr(verus_only, verus_spec(end =>
    requires at <= text@.len(),
    ensures end == digits_end(text@, at as int), at <= end <= text@.len(),
))]
fn after_digits(text: &[u8], at: usize) -> usize {
    let mut next = at;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            at <= next <= text@.len(),
            digits_end(text@, at as int) == digits_end(text@, next as int),
        decreases text@.len() - next,
    ))]
    while next < text.len() && text[next].is_ascii_digit() {
        next += 1;
    }
    next
}

#[cfg_attr(verus_only, verus_spec(yes => ensures yes == signed(text@, at as int)))]
fn has_sign(text: &[u8], at: usize) -> bool {
    at < text.len() && (text[at] == b'+' || text[at] == b'-')
}

/// As SQL writes one: `-1.5e3`, `.5`, `5.`.
#[cfg_attr(verus_only, verus_spec(yes => ensures yes == numeral(text@)))]
pub fn is_number(text: &[u8]) -> bool {
    let from = if has_sign(text, 0) { 1 } else { 0 };
    let whole = after_digits(text, from);
    let (mantissa, digits) = if whole < text.len() && text[whole] == b'.' {
        let end = after_digits(text, whole + 1);
        (end, end - from - 1)
    } else {
        (whole, whole - from)
    };
    if digits == 0 {
        return false;
    }
    if mantissa == text.len() {
        return true;
    }
    if text[mantissa] != b'e' && text[mantissa] != b'E' {
        return false;
    }
    let exponent = if has_sign(text, mantissa + 1) {
        mantissa + 2
    } else {
        mantissa + 1
    };
    exponent < text.len() && after_digits(text, exponent) == text.len()
}

#[cfg_attr(verus_only, verus_spec(
    ensures final(out)@ == old(out)@ + bytes@,
))]
fn push(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(bytes);
    #[cfg(verus_only)]
    proof! { assert(out@ =~= old(out)@ + bytes@); }
}

/// `text` between two of `quote`.
#[cfg_attr(verus_only, verus_spec(
    requires style.doubles || style.backslashes,
    ensures final(out)@ == old(out)@ + quoted(text@, quote, style),
))]
fn push_quoted(out: &mut Vec<u8>, text: &[u8], quote: u8, style: Style) {
    out.push(quote);
    let mut at = 0;
    #[cfg(verus_only)]
    proof! { assert(text@.skip(0) =~= text@); }
    #[cfg_attr(verus_only, verus_spec(
        invariant
            at <= text@.len(),
            out@ + escaped(text@.skip(at as int), quote, style)
                == old(out)@.push(quote) + escaped(text@, quote, style),
        decreases text@.len() - at,
    ))]
    while at < text.len() {
        let byte = text[at];
        #[cfg(verus_only)]
        proof_decl! { let ghost before = out@; }
        if byte == quote || style.backslashes && byte == b'\\' {
            out.push(if byte == quote && !style.doubles {
                b'\\'
            } else {
                byte
            });
            out.push(byte);
        } else if !style.doubles && (byte == b'\n' || byte == b'\r') {
            // A GoogleSQL literal cannot hold a line break as written.
            out.push(b'\\');
            out.push(if byte == b'\n' { b'n' } else { b'r' });
        } else {
            out.push(byte);
        }
        #[cfg(verus_only)]
        proof! {
            assert(text@.skip(at as int).drop_first() =~= text@.skip(at + 1));
            assert(out@ =~= before + escape(byte, quote, style));
            assert(out@ + escaped(text@.skip(at + 1), quote, style)
                =~= before + escaped(text@.skip(at as int), quote, style));
        }
        at += 1;
    }
    #[cfg(verus_only)]
    proof! {
        assert(out@ + escaped(text@.skip(at as int), quote, style) =~= out@);
    }
    out.push(quote);
    #[cfg(verus_only)]
    proof! {
        assert(out@ =~= old(out)@ + quoted(text@, quote, style));
    }
}

#[cfg_attr(verus_only, verus_spec(yes => ensures yes == text@.contains(b'\\')))]
fn has_backslash(text: &[u8]) -> bool {
    let mut at = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            at <= text@.len(),
            forall|i: int| 0 <= i < at ==> text@[i] != b'\\',
        decreases text@.len() - at,
    ))]
    while at < text.len() {
        if text[at] == b'\\' {
            return true;
        }
        at += 1;
    }
    false
}

/// A string holding `text`. PostgreSQL reads a backslash in a plain one by the
/// session's `standard_conforming_strings`, so text with one is an `E'…'`, which
/// is read one way only.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        out@ == literal_of(text@, dialect),
        one_lexeme(out@, dialect),
        string_value(out@, dialect, true) == Some(text@),
        string_value(out@, dialect, false) == Some(text@),
))]
pub fn literal(text: &[u8], dialect: Dialect) -> Vec<u8> {
    let mut out = Vec::new();
    if matches!(dialect, Dialect::Postgres) && has_backslash(text) {
        out.push(b'E');
        push_quoted(&mut out, text, b'\'', escape_string());
    } else {
        push_quoted(&mut out, text, b'\'', style(b'\'', dialect));
    }
    #[cfg(verus_only)]
    proof! {
        assert(out@ =~= literal_of(text@, dialect));
        lemma_literal(text@, dialect);
    }
    out
}

/// `name` as a quoted name.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        one_lexeme(out@, dialect),
        name_value(out@, dialect) == Some(name@),
))]
pub fn identifier(name: &[u8], dialect: Dialect) -> Vec<u8> {
    let quote = match dialect {
        Dialect::Postgres => b'"',
        Dialect::BigQuery => b'`',
    };
    let mut out = Vec::new();
    push_quoted(&mut out, name, quote, style(quote, dialect));
    #[cfg(verus_only)]
    proof! {
        assert(out@ =~= quoted(name@, quote, style_of(quote, dialect)));
        lemma_identifier(name@, dialect);
    }
    out
}

/// Whether an array's element is read as something else unless it is quoted.
#[cfg_attr(verus_only, verus_spec(yes => ensures yes == !bare(text@)))]
fn needs_quotes(text: &[u8]) -> bool {
    let null = text.len() == 4
        && (text[0] == b'N' || text[0] == b'n')
        && (text[1] == b'U' || text[1] == b'u')
        && (text[2] == b'L' || text[2] == b'l')
        && (text[3] == b'L' || text[3] == b'l');
    if null || text.is_empty() {
        return true;
    }
    let mut at = 0;
    #[cfg_attr(verus_only, verus_spec(
        invariant
            at <= text@.len(),
            text@.len() > 0,
            !null_word(text@),
            forall|i: int| 0 <= i < at ==> !telling(#[trigger] text@[i]),
        decreases text@.len() - at,
    ))]
    while at < text.len() {
        let byte = text[at];
        if matches!(
            byte,
            b'{' | b'}' | b',' | b'"' | b'\\' | b' ' | b'\t'..=b'\r'
        ) {
            return true;
        }
        at += 1;
    }
    false
}

/// An element of a PostgreSQL array's text, `None` for a null one, quoted only
/// where PostgreSQL itself would.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        forall|s: Seq<u8>, at: int| #[trigger] stands(s, at, out@)
            ==> element_at(s, at) == Some((item(text), at + out@.len())),
))]
// Verus does not know what is in a byte string.
#[allow(clippy::byte_char_slices)]
pub fn element(text: Option<&[u8]>) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let Some(text) = text else {
        push(&mut out, &[b'N', b'U', b'L', b'L']);
        #[cfg(verus_only)]
        proof! { lemma_null_read(out@); }
        return out;
    };
    if !needs_quotes(text) {
        push(&mut out, text);
        #[cfg(verus_only)]
        proof! {
            assert(out@ =~= text@);
            lemma_bare_read(text@);
        }
        return out;
    }
    out.push(b'"');
    let mut at = 0;
    #[cfg(verus_only)]
    proof! { assert(text@.skip(0) =~= text@); }
    #[cfg_attr(verus_only, verus_spec(
        invariant
            at <= text@.len(),
            out@ + backslashed(text@.skip(at as int)) == seq![b'"'] + backslashed(text@),
        decreases text@.len() - at,
    ))]
    while at < text.len() {
        let byte = text[at];
        #[cfg(verus_only)]
        proof_decl! { let ghost before = out@; }
        if byte == b'"' || byte == b'\\' {
            out.push(b'\\');
        }
        out.push(byte);
        #[cfg(verus_only)]
        proof! {
            assert(text@.skip(at as int).drop_first() =~= text@.skip(at + 1));
            assert(out@ + backslashed(text@.skip(at + 1))
                =~= before + backslashed(text@.skip(at as int)));
        }
        at += 1;
    }
    #[cfg(verus_only)]
    proof! { assert(out@ + backslashed(text@.skip(at as int)) =~= out@); }
    out.push(b'"');
    #[cfg(verus_only)]
    proof! {
        assert(out@ =~= seq![b'"'] + backslashed(text@) + seq![b'"']);
        lemma_quoted_element_read(text@);
    }
    out
}

#[cfg_attr(verus_only, verus_spec(
    ensures final(out)@ == old(out)@ + written(value, dialect),
))]
// Verus does not know what is in a byte string.
#[allow(clippy::byte_char_slices)]
fn push_value(out: &mut Vec<u8>, value: Value<'_>, dialect: Dialect) {
    match value {
        Value::Text(text) => {
            let literal = literal(text, dialect);
            push(out, &literal);
        }
        // Written after a minus, `-5` would start a `--` comment.
        Value::Number(number) if is_number(number) && has_sign(number, 0) => {
            out.push(b'(');
            push(out, number);
            out.push(b')');
            #[cfg(verus_only)]
            proof! { assert(out@ =~= old(out)@ + written(value, dialect)); }
        }
        Value::Number(sql) | Value::Raw(sql) => push(out, sql),
        Value::True => push(out, &[b'T', b'R', b'U', b'E']),
        Value::False => push(out, &[b'F', b'A', b'L', b'S', b'E']),
        Value::Null => push(out, &[b'N', b'U', b'L', b'L']),
    }
}

/// `value` in the place of `sql[at..end]`, set apart from what it would run into.
#[cfg_attr(verus_only, verus_spec(
    requires at < end <= sql@.len(),
    ensures
        final(out)@ == old(out)@ + placed(sql@, at as int, end as int, value, dialect),
))]
fn push_placed(
    out: &mut Vec<u8>,
    sql: &[u8],
    at: usize,
    end: usize,
    value: Value<'_>,
    dialect: Dialect,
) {
    // Raw SQL may be half of a name, as in `@dataset.orders`.
    let apart = match value {
        Value::Raw(_) => false,
        Value::Number(number) => is_number(number),
        _ => true,
    };
    if apart && at > 0 && joins(sql[at - 1]) {
        out.push(b' ');
    }
    push_value(out, value, dialect);
    if apart && end < sql.len() && joins(sql[end]) {
        out.push(b' ');
    }
    #[cfg(verus_only)]
    proof! {
        assert(out@ =~= old(out)@ + placed(sql@, at as int, end as int, value, dialect));
    }
}

/// `sql` with each blank's value in its place, a blank past the last of them
/// left as it is. As long as every value is a value and not SQL, the statement
/// splits as `sql` did, but for the blanks: no value ends a string, opens a
/// comment or runs into a word beside it.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        (forall|i: int| 0 <= i < values@.len() ==> whole(#[trigger] values@[i]))
            ==> lexemes(out@, 0, dialect) == expected(sql@, 0, values@, dialect),
))]
pub fn fill(sql: &[u8], dialect: Dialect, values: &[Value<'_>]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut at = 0;
    let mut used = 0;
    #[cfg(verus_only)]
    proof! {
        assert(values@.skip(0) =~= values@);
        assert(out@ + filled(sql@, 0, values@, dialect) =~= filled(sql@, 0, values@, dialect));
    }
    #[cfg_attr(verus_only, verus_spec(
        invariant
            at <= sql@.len(),
            used <= values@.len(),
            out@ + filled(sql@, at as int, values@.skip(used as int), dialect)
                == filled(sql@, 0, values@, dialect),
        decreases sql@.len() - at,
    ))]
    while at < sql.len() {
        #[cfg(verus_only)]
        proof_decl! { let ghost before = out@; }
        #[cfg(verus_only)]
        proof_decl! { let ghost left = values@.skip(used as int); }
        let end = after_lexeme(sql, at, dialect);
        if used < values.len() && sql[at] == b'@' && after_at(sql, at).0 {
            push_placed(&mut out, sql, at, end, values[used], dialect);
            used += 1;
            #[cfg(verus_only)]
            proof! {
                assert(left.drop_first() =~= values@.skip(used as int));
            }
        } else {
            push(&mut out, &sql[at..end]);
        }
        #[cfg(verus_only)]
        proof! {
            assert(out@ + filled(sql@, end as int, values@.skip(used as int), dialect)
                =~= before + filled(sql@, at as int, left, dialect));
        }
        at = end;
    }
    #[cfg(verus_only)]
    proof! {
        assert(out@ =~= filled(sql@, 0, values@, dialect));
        if forall|i: int| 0 <= i < values@.len() ==> whole(#[trigger] values@[i]) {
            lemma_filled(Seq::empty(), sql@, 0, values@, dialect);
            assert(Seq::<u8>::empty() + out@ =~= out@);
        }
    }
    out
}
