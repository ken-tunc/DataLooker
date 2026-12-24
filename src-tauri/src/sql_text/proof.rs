//! What Verus holds `sql_text` to. The specifications come first: they say how
//! PostgreSQL and GoogleSQL read SQL, and are what a person has to check. The
//! lemmas after them are checked by Verus and need no reader.

use super::{Dialect, Run, Style, Value};
use vstd::prelude::*;

verus! {

broadcast use vstd::seq::group_seq_axioms;

// How a statement is read.

pub open spec fn digit(byte: u8) -> bool {
    b'0' <= byte <= b'9'
}

pub open spec fn in_run(byte: u8, run: Run) -> bool {
    let name = b'a' <= byte <= b'z' || b'A' <= byte <= b'Z' || digit(byte) || byte == b'_';
    match run {
        Run::Name => name,
        Run::Tag => name || byte >= 0x80,
        Run::Word => name || byte >= 0x80 || byte == b'$',
    }
}

pub open spec fn run_end(s: Seq<u8>, at: int, run: Run) -> int
    decreases s.len() - at,
{
    if 0 <= at < s.len() && in_run(s[at], run) {
        run_end(s, at + 1, run)
    } else {
        at
    }
}

pub open spec fn quote_byte(byte: u8) -> bool {
    byte == b'\'' || byte == b'"' || byte == b'`'
}

pub open spec fn style_of(quote: u8, dialect: Dialect) -> Style {
    let doubles = dialect is Postgres && quote != b'`';
    Style { doubles, backslashes: !doubles }
}

pub open spec fn escape_style() -> Style {
    Style { doubles: true, backslashes: true }
}

/// What a backslash and `byte` stand for, of the escapes `escape` writes. No
/// other is written, so what `read` makes of another is of no account.
pub open spec fn unescaped(byte: u8) -> u8 {
    if byte == b'n' {
        b'\n'
    } else if byte == b'r' {
        b'\r'
    } else {
        byte
    }
}

pub open spec fn prepend(byte: u8, rest: Option<(Seq<u8>, int)>) -> Option<(Seq<u8>, int)> {
    match rest {
        Some((text, end)) => Some((seq![byte] + text, end)),
        None => None,
    }
}

/// The text from `at` to the quote that closes it, as the database takes it, and
/// where that quote ends. `None` when nothing closes it.
pub open spec fn read(s: Seq<u8>, at: int, quote: u8, style: Style) -> Option<(Seq<u8>, int)>
    decreases s.len() - at,
{
    if at < 0 || at >= s.len() {
        None
    } else if style.backslashes && s[at] == b'\\' {
        if at + 1 >= s.len() {
            None
        } else {
            prepend(unescaped(s[at + 1]), read(s, at + 2, quote, style))
        }
    } else if s[at] == quote {
        if style.doubles && at + 1 < s.len() && s[at + 1] == quote {
            prepend(quote, read(s, at + 2, quote, style))
        } else {
            Some((Seq::empty(), at + 1))
        }
    } else {
        prepend(s[at], read(s, at + 1, quote, style))
    }
}

pub open spec fn text_end(s: Seq<u8>, at: int, quote: u8, style: Style) -> int {
    match read(s, at, quote, style) {
        Some((_, end)) => end,
        None => s.len() as int,
    }
}

pub open spec fn triple_at(s: Seq<u8>, at: int, quote: u8) -> bool {
    at + 3 <= s.len() && s[at] == quote && s[at + 1] == quote && s[at + 2] == quote
}

pub open spec fn triple_end(s: Seq<u8>, at: int, quote: u8) -> int
    decreases s.len() - at,
{
    if at < 0 || at >= s.len() || s[at] == b'\\' && at + 1 == s.len() {
        s.len() as int
    } else if s[at] == b'\\' {
        triple_end(s, at + 2, quote)
    } else if triple_at(s, at, quote) {
        at + 3
    } else {
        triple_end(s, at + 1, quote)
    }
}

pub open spec fn quoted_end(s: Seq<u8>, at: int, dialect: Dialect) -> int {
    let quote = s[at];
    if dialect is BigQuery && quote != b'`' && triple_at(s, at, quote) {
        triple_end(s, at + 3, quote)
    } else {
        text_end(s, at + 1, quote, style_of(quote, dialect))
    }
}

pub open spec fn line_break(byte: u8) -> bool {
    byte == b'\n' || byte == b'\r'
}

pub open spec fn line_end(s: Seq<u8>, at: int) -> int
    decreases s.len() - at,
{
    if at < 0 || at >= s.len() {
        s.len() as int
    } else if line_break(s[at]) {
        at + 1
    } else {
        line_end(s, at + 1)
    }
}

pub open spec fn pair_at(s: Seq<u8>, at: int, first: u8, second: u8) -> bool {
    at + 2 <= s.len() && s[at] == first && s[at + 1] == second
}

pub open spec fn block_end(s: Seq<u8>, at: int, depth: nat, nests: bool) -> int
    decreases s.len() - at,
{
    if at < 0 || at >= s.len() {
        s.len() as int
    } else if nests && pair_at(s, at, b'/', b'*') {
        block_end(s, at + 2, depth + 1, nests)
    } else if pair_at(s, at, b'*', b'/') {
        if depth <= 1 {
            at + 2
        } else {
            block_end(s, at + 2, (depth - 1) as nat, nests)
        }
    } else {
        block_end(s, at + 1, depth, nests)
    }
}

pub open spec fn comment_at(s: Seq<u8>, at: int, dialect: Dialect) -> bool {
    pair_at(s, at, b'/', b'*') || pair_at(s, at, b'-', b'-') || dialect is BigQuery && s[at] == b'#'
}

pub open spec fn comment_end(s: Seq<u8>, at: int, dialect: Dialect) -> int {
    if pair_at(s, at, b'/', b'*') {
        block_end(s, at + 2, 1, dialect is Postgres)
    } else {
        line_end(s, at)
    }
}

pub open spec fn tag_at(s: Seq<u8>, at: int) -> bool {
    let close = run_end(s, at + 1, Run::Tag);
    s[at] == b'$' && at + 1 < s.len() && !digit(s[at + 1]) && close < s.len() && s[close] == b'$'
}

pub open spec fn dollar_end(s: Seq<u8>, at: int, tag: Seq<u8>) -> int
    decreases s.len() - at,
{
    if at < 0 || at + tag.len() > s.len() || at >= s.len() {
        s.len() as int
    } else if s.subrange(at, at + tag.len()) == tag {
        at + tag.len()
    } else {
        dollar_end(s, at + 1, tag)
    }
}

/// Where a name behind the `@` at `at` would start.
pub open spec fn at_name(s: Seq<u8>, at: int) -> int {
    if at + 1 < s.len() && s[at + 1] == b'@' {
        at + 2
    } else {
        at + 1
    }
}

pub open spec fn at_end(s: Seq<u8>, at: int) -> int {
    let name = at_name(s, at);
    if name < s.len() && digit(s[name]) {
        name
    } else {
        run_end(s, name, Run::Name)
    }
}

pub open spec fn blank_at(s: Seq<u8>, at: int) -> bool {
    at_name(s, at) == at + 1 && at_end(s, at) > at + 1
}

/// Where the name, string, comment or other byte that starts at `at` ends.
pub open spec fn lexeme_end(s: Seq<u8>, at: int, dialect: Dialect) -> int {
    let byte = s[at];
    let word = run_end(s, at + 1, Run::Word);
    let tag = run_end(s, at + 1, Run::Tag) + 1;
    if quote_byte(byte) {
        quoted_end(s, at, dialect)
    } else if comment_at(s, at, dialect) {
        comment_end(s, at, dialect)
    } else if byte == b'@' {
        at_end(s, at)
    } else if dialect is Postgres && tag_at(s, at) {
        dollar_end(s, tag, s.subrange(at, tag))
    } else if !in_run(byte, Run::Word) {
        at + 1
    } else if dialect is Postgres && word == at + 1 && (byte == b'E' || byte == b'e') && word
        < s.len() && s[word] == b'\'' {
        text_end(s, word + 1, b'\'', escape_style())
    } else {
        word
    }
}

/// The lexemes from `at` on. A space parts two and is none itself.
pub open spec fn lexemes(s: Seq<u8>, at: int, dialect: Dialect) -> Seq<Seq<u8>>
    decreases s.len() - at,
{
    let end = lexeme_end(s, at, dialect);
    if at < 0 || !(at < end <= s.len()) {
        Seq::empty()
    } else {
        unless_space(s.subrange(at, end)) + lexemes(s, end, dialect)
    }
}

pub open spec fn unless_space(lexeme: Seq<u8>) -> Seq<Seq<u8>> {
    if lexeme.len() == 1 && lexeme[0] == b' ' {
        Seq::empty()
    } else {
        seq![lexeme]
    }
}

pub open spec fn blanks_from(s: Seq<u8>, at: int, dialect: Dialect) -> Seq<(int, int)>
    decreases s.len() - at,
{
    let end = lexeme_end(s, at, dialect);
    if at < 0 || !(at < end <= s.len()) {
        Seq::empty()
    } else if s[at] == b'@' && blank_at(s, at) {
        seq![(at, end)] + blanks_from(s, end, dialect)
    } else {
        blanks_from(s, end, dialect)
    }
}

pub open spec fn spans(blanks: Seq<(usize, usize)>) -> Seq<(int, int)> {
    blanks.map_values(|blank: (usize, usize)| (blank.0 as int, blank.1 as int))
}

// What is asked of a value written into one.

/// Whatever comes after a space, `s` is read as one lexeme.
pub open spec fn one_lexeme(s: Seq<u8>, dialect: Dialect) -> bool {
    s.len() > 0 && lexeme_end(s.push(b' '), 0, dialect) == s.len()
}

pub open spec fn all_of(s: Seq<u8>, read: Option<(Seq<u8>, int)>) -> Option<Seq<u8>> {
    match read {
        Some((text, end)) if end == s.len() => Some(text),
        _ => None,
    }
}

/// The text the literal `s` stands for. `conforming` is PostgreSQL's
/// `standard_conforming_strings`, off which a plain string has escapes too.
pub open spec fn string_value(s: Seq<u8>, dialect: Dialect, conforming: bool) -> Option<Seq<u8>> {
    if s.len() > 1 && s[0] == b'\'' {
        let style = if dialect is Postgres && !conforming {
            escape_style()
        } else {
            style_of(b'\'', dialect)
        };
        all_of(s, read(s, 1, b'\'', style))
    } else if dialect is Postgres && s.len() > 2 && s[0] == b'E' && s[1] == b'\'' {
        all_of(s, read(s, 2, b'\'', escape_style()))
    } else {
        None
    }
}

/// The name the quoted name `s` stands for.
pub open spec fn name_value(s: Seq<u8>, dialect: Dialect) -> Option<Seq<u8>> {
    let quote = if dialect is Postgres { b'"' } else { b'`' };
    if s.len() > 1 && s[0] == quote {
        all_of(s, read(s, 1, quote, style_of(quote, dialect)))
    } else {
        None
    }
}

pub open spec fn digits_end(s: Seq<u8>, at: int) -> int
    decreases s.len() - at,
{
    if 0 <= at < s.len() && digit(s[at]) {
        digits_end(s, at + 1)
    } else {
        at
    }
}

pub open spec fn signed(s: Seq<u8>, at: int) -> bool {
    at < s.len() && (s[at] == b'+' || s[at] == b'-')
}

pub open spec fn numeral(s: Seq<u8>) -> bool {
    let from = if signed(s, 0) { 1int } else { 0 };
    let whole = digits_end(s, from);
    let point = whole < s.len() && s[whole] == b'.';
    let mantissa = if point { digits_end(s, whole + 1) } else { whole };
    let exponent = if signed(s, mantissa + 1) { mantissa + 2 } else { mantissa + 1 };
    &&& mantissa - from > if point { 1int } else { 0 }
    &&& mantissa == s.len() || (s[mantissa] == b'e' || s[mantissa] == b'E') && exponent < s.len()
        && digits_end(s, exponent) == s.len()
}

/// Whether it is a value, rather than SQL that may be anything.
pub open spec fn whole(value: Value<'_>) -> bool {
    match value {
        Value::Raw(_) => false,
        Value::Number(number) => numeral(number@),
        _ => true,
    }
}

/// The lexemes of `s` with each blank's replaced by those of its value.
pub open spec fn expected(s: Seq<u8>, at: int, values: Seq<Value<'_>>, dialect: Dialect) -> Seq<
    Seq<u8>,
>
    decreases s.len() - at,
{
    let end = lexeme_end(s, at, dialect);
    if at < 0 || !(at < end <= s.len()) {
        Seq::empty()
    } else if values.len() > 0 && s[at] == b'@' && blank_at(s, at) {
        lexemes(written(values[0], dialect).push(b' '), 0, dialect) + expected(
            s,
            end,
            values.drop_first(),
            dialect,
        )
    } else {
        unless_space(s.subrange(at, end)) + expected(s, end, values, dialect)
    }
}

// How PostgreSQL reads an element of an array's text.

pub open spec fn array_space(byte: u8) -> bool {
    byte == b' ' || b'\t' <= byte <= b'\r'
}

/// Whether `byte` says something about the array, or is dropped around an element.
pub open spec fn telling(byte: u8) -> bool {
    byte == b'{' || byte == b'}' || byte == b',' || byte == b'"' || byte == b'\\' || array_space(byte)
}

/// `NULL` in any case, which unquoted is no text.
pub open spec fn null_word(s: Seq<u8>) -> bool {
    &&& s.len() == 4
    &&& s[0] == b'N' || s[0] == b'n'
    &&& s[1] == b'U' || s[1] == b'u'
    &&& s[2] == b'L' || s[2] == b'l'
    &&& s[3] == b'L' || s[3] == b'l'
}

/// The text from `at` to the `"` that closes it, and where that ends. Unlike in
/// a string, a backslash stands only for the byte behind it.
pub open spec fn read_element(s: Seq<u8>, at: int) -> Option<(Seq<u8>, int)>
    decreases s.len() - at,
{
    if at < 0 || at >= s.len() {
        None
    } else if s[at] == b'\\' {
        if at + 1 >= s.len() {
            None
        } else {
            prepend(s[at + 1], read_element(s, at + 2))
        }
    } else if s[at] == b'"' {
        Some((Seq::empty(), at + 1))
    } else {
        prepend(s[at], read_element(s, at + 1))
    }
}

pub open spec fn plain_end(s: Seq<u8>, at: int) -> int
    decreases s.len() - at,
{
    if 0 <= at < s.len() && !telling(s[at]) {
        plain_end(s, at + 1)
    } else {
        at
    }
}

/// Whether an element ends at `at`, since the next one or the end of the array
/// follows.
pub open spec fn closes(s: Seq<u8>, at: int) -> bool {
    0 <= at < s.len() && (s[at] == b',' || s[at] == b'}')
}

/// The element at `at`, itself `None` when null, and where it ends. PostgreSQL
/// reads more than this: an unquoted element may have a backslash, or a space
/// inside it. Neither is written, so `None` stands for them.
pub open spec fn element_at(s: Seq<u8>, at: int) -> Option<(Option<Seq<u8>>, int)> {
    if at < 0 || at >= s.len() {
        None
    } else if s[at] == b'"' {
        match read_element(s, at + 1) {
            Some((text, end)) if closes(s, end) => Some((Some(text), end)),
            _ => None,
        }
    } else {
        let end = plain_end(s, at);
        let text = s.subrange(at, end);
        if end == at || !closes(s, end) {
            None
        } else if null_word(text) {
            Some((None, end))
        } else {
            Some((Some(text), end))
        }
    }
}

/// Whether `s` holds `element` at `at`, as an array does.
pub open spec fn stands(s: Seq<u8>, at: int, element: Seq<u8>) -> bool {
    &&& 0 <= at
    &&& closes(s, at + element.len())
    &&& s.subrange(at, at + element.len()) == element
}

// What the code writes.

pub open spec fn item(text: Option<&[u8]>) -> Option<Seq<u8>> {
    match text {
        Some(text) => Some(text@),
        None => None,
    }
}

pub open spec fn bare(text: Seq<u8>) -> bool {
    &&& text.len() > 0
    &&& !null_word(text)
    &&& forall|i: int| 0 <= i < text.len() ==> !telling(#[trigger] text[i])
}

pub open spec fn backslashed(text: Seq<u8>) -> Seq<u8>
    decreases text.len(),
{
    if text.len() == 0 {
        Seq::empty()
    } else if text[0] == b'"' || text[0] == b'\\' {
        seq![b'\\', text[0]] + backslashed(text.drop_first())
    } else {
        seq![text[0]] + backslashed(text.drop_first())
    }
}

pub open spec fn escape(byte: u8, quote: u8, style: Style) -> Seq<u8> {
    if byte == quote {
        seq![if style.doubles { quote } else { b'\\' }, quote]
    } else if style.backslashes && byte == b'\\' {
        seq![b'\\', b'\\']
    } else if !style.doubles && byte == b'\n' {
        seq![b'\\', b'n']
    } else if !style.doubles && byte == b'\r' {
        seq![b'\\', b'r']
    } else {
        seq![byte]
    }
}

pub open spec fn escaped(text: Seq<u8>, quote: u8, style: Style) -> Seq<u8>
    decreases text.len(),
{
    if text.len() == 0 {
        Seq::empty()
    } else {
        escape(text[0], quote, style) + escaped(text.drop_first(), quote, style)
    }
}

pub open spec fn quoted(text: Seq<u8>, quote: u8, style: Style) -> Seq<u8> {
    seq![quote] + escaped(text, quote, style) + seq![quote]
}

pub open spec fn literal_of(text: Seq<u8>, dialect: Dialect) -> Seq<u8> {
    if dialect is Postgres && text.contains(b'\\') {
        seq![b'E'] + quoted(text, b'\'', escape_style())
    } else {
        quoted(text, b'\'', style_of(b'\'', dialect))
    }
}

pub open spec fn written(value: Value<'_>, dialect: Dialect) -> Seq<u8> {
    match value {
        Value::Text(text) => literal_of(text@, dialect),
        Value::Number(number) => if numeral(number@) && signed(number@, 0) {
            seq![b'('] + number@ + seq![b')']
        } else {
            number@
        },
        Value::True => seq![b'T', b'R', b'U', b'E'],
        Value::False => seq![b'F', b'A', b'L', b'S', b'E'],
        Value::Null => seq![b'N', b'U', b'L', b'L'],
        Value::Raw(sql) => sql@,
    }
}

pub open spec fn joining(byte: u8) -> bool {
    in_run(byte, Run::Word) || quote_byte(byte) || byte == b'.' || byte == b'@'
}

pub open spec fn space_if(needed: bool) -> Seq<u8> {
    if needed {
        seq![b' ']
    } else {
        Seq::empty()
    }
}

pub open spec fn placed(s: Seq<u8>, at: int, end: int, value: Value<'_>, dialect: Dialect) -> Seq<
    u8,
> {
    space_if(whole(value) && at > 0 && joining(s[at - 1])) + written(value, dialect) + space_if(
        whole(value) && end < s.len() && joining(s[end]),
    )
}

pub open spec fn filled(s: Seq<u8>, at: int, values: Seq<Value<'_>>, dialect: Dialect) -> Seq<u8>
    decreases s.len() - at,
{
    let end = lexeme_end(s, at, dialect);
    if at < 0 || !(at < end <= s.len()) {
        Seq::empty()
    } else if values.len() > 0 && s[at] == b'@' && blank_at(s, at) {
        placed(s, at, end, values[0], dialect) + filled(s, end, values.drop_first(), dialect)
    } else {
        s.subrange(at, end) + filled(s, end, values, dialect)
    }
}

// That what is written is read back.

proof fn lemma_escaped_read(s: Seq<u8>, at: int, text: Seq<u8>, quote: u8, style: Style)
    requires
        quote_byte(quote),
        style.doubles || style.backslashes,
        0 <= at,
        at + escaped(text, quote, style).len() < s.len(),
        s.subrange(at, at + escaped(text, quote, style).len()) == escaped(text, quote, style),
        ({
            let close = at + escaped(text, quote, style).len();
            s[close] == quote && (close + 1 == s.len() || s[close + 1] != quote)
        }),
    ensures
        read(s, at, quote, style) == Some((text, at + escaped(text, quote, style).len() + 1)),
    decreases text.len(),
{
    let all = escaped(text, quote, style);
    if text.len() == 0 {
        assert(text =~= Seq::empty());
    } else {
        let first = escape(text[0], quote, style);
        let rest = escaped(text.drop_first(), quote, style);
        let here = s.subrange(at, at + all.len());
        assert(all == first + rest);
        assert(s.subrange(at + first.len(), at + first.len() + rest.len()) =~= rest) by {
            assert forall|i: int| 0 <= i < rest.len() implies s[at + first.len() + i] == rest[i] by {
                assert(here[first.len() + i] == all[first.len() + i]);
            }
        }
        assert(s[at] == here[0] && here[0] == first[0]);
        if first.len() == 2 {
            assert(s[at + 1] == here[1] && here[1] == first[1]);
        }
        lemma_escaped_read(s, at + first.len(), text.drop_first(), quote, style);
        assert(seq![text[0]] + text.drop_first() =~= text);
    }
}

/// Without a backslash in it, a text is written alike in both of PostgreSQL's
/// styles.
proof fn lemma_plain_is_escape(text: Seq<u8>, quote: u8, dialect: Dialect)
    requires
        !text.contains(b'\\'),
        dialect is Postgres,
        quote != b'`',
    ensures
        escaped(text, quote, style_of(quote, dialect)) == escaped(text, quote, escape_style()),
    decreases text.len(),
{
    if text.len() > 0 {
        assert(text.contains(text[0]));
        assert forall|byte: u8| text.drop_first().contains(byte) implies #[trigger] text.contains(byte) by {
            let i = choose|i: int| 0 <= i < text.drop_first().len() && text.drop_first()[i] == byte;
            assert(text[i + 1] == byte);
        }
        lemma_plain_is_escape(text.drop_first(), quote, dialect);
    }
}

proof fn lemma_quoted_read(s: Seq<u8>, at: int, text: Seq<u8>, quote: u8, style: Style)
    requires
        quote_byte(quote),
        style.doubles || style.backslashes,
        0 <= at,
        ({
            let end = at + quoted(text, quote, style).len();
            &&& end <= s.len()
            &&& s.subrange(at, end) == quoted(text, quote, style)
            &&& end == s.len() || s[end] != quote
        }),
    ensures
        read(s, at + 1, quote, style) == Some((text, at + quoted(text, quote, style).len())),
{
    let all = quoted(text, quote, style);
    let inner = escaped(text, quote, style);
    let here = s.subrange(at, at + all.len());
    assert(s.subrange(at + 1, at + 1 + inner.len()) =~= inner) by {
        assert forall|i: int| 0 <= i < inner.len() implies s[at + 1 + i] == inner[i] by {
            assert(here[1 + i] == all[1 + i]);
        }
    }
    assert(s[at + 1 + inner.len()] == here[inner.len() as int + 1]);
    lemma_escaped_read(s, at + 1, text, quote, style);
}

/// `''` alone and a space are not three quotes.
proof fn lemma_quoted_opens(text: Seq<u8>, quote: u8, style: Style)
    requires
        quote_byte(quote),
        !style.doubles,
        style.backslashes,
    ensures
        !triple_at(quoted(text, quote, style).push(b' '), 0, quote),
{
    if text.len() > 0 {
        let first = escape(text[0], quote, style);
        assert(quoted(text, quote, style)[1] == first[0]);
    }
}

pub proof fn lemma_literal(text: Seq<u8>, dialect: Dialect)
    ensures
        one_lexeme(literal_of(text, dialect), dialect),
        string_value(literal_of(text, dialect), dialect, true) == Some(text),
        string_value(literal_of(text, dialect), dialect, false) == Some(text),
{
    let s = literal_of(text, dialect);
    let spaced = s.push(b' ');
    let quote = b'\'';
    if dialect is Postgres && text.contains(b'\\') {
        let body = quoted(text, quote, escape_style());
        assert(s.subrange(1, s.len() as int) =~= body);
        assert(spaced.subrange(1, s.len() as int) =~= body);
        lemma_quoted_read(s, 1, text, quote, escape_style());
        lemma_quoted_read(spaced, 1, text, quote, escape_style());
        assert(s[1] == quote);
        assert(run_end(spaced, 1, Run::Word) == 1);
    } else {
        let style = style_of(quote, dialect);
        assert(s.subrange(0, s.len() as int) =~= s);
        assert(spaced.subrange(0, s.len() as int) =~= s);
        lemma_quoted_read(s, 0, text, quote, style);
        lemma_quoted_read(spaced, 0, text, quote, style);
        if dialect is Postgres {
            lemma_plain_is_escape(text, quote, dialect);
            lemma_quoted_read(s, 0, text, quote, escape_style());
        } else {
            lemma_quoted_opens(text, quote, style);
        }
    }
}

pub proof fn lemma_identifier(name: Seq<u8>, dialect: Dialect)
    ensures
        ({
            let quote = if dialect is Postgres { b'"' } else { b'`' };
            let s = quoted(name, quote, style_of(quote, dialect));
            one_lexeme(s, dialect) && name_value(s, dialect) == Some(name)
        }),
{
    let quote = if dialect is Postgres { b'"' } else { b'`' };
    let style = style_of(quote, dialect);
    let s = quoted(name, quote, style);
    assert(s.subrange(0, s.len() as int) =~= s);
    assert(s.push(b' ').subrange(0, s.len() as int) =~= s);
    lemma_quoted_read(s, 0, name, quote, style);
    lemma_quoted_read(s.push(b' '), 0, name, quote, style);
}

proof fn lemma_plain_end(s: Seq<u8>, at: int, end: int)
    requires
        0 <= at <= end,
        closes(s, end),
        forall|i: int| at <= i < end ==> !telling(#[trigger] s[i]),
    ensures
        plain_end(s, at) == end,
    decreases end - at,
{
    if at < end {
        lemma_plain_end(s, at + 1, end);
    }
}

proof fn lemma_unquoted_read(text: Seq<u8>)
    requires
        text.len() > 0,
        forall|i: int| 0 <= i < text.len() ==> !telling(#[trigger] text[i]),
    ensures
        forall|s: Seq<u8>, at: int| #[trigger] stands(s, at, text) ==> element_at(s, at) == Some(
            (if null_word(text) { None } else { Some(text) }, at + text.len()),
        ),
{
    assert forall|s: Seq<u8>, at: int| #[trigger] stands(s, at, text) implies element_at(s, at)
        == Some((if null_word(text) { None } else { Some(text) }, at + text.len())) by {
        let end = at + text.len();
        assert forall|i: int| at <= i < end implies !telling(#[trigger] s[i]) by {
            assert(s.subrange(at, end)[i - at] == text[i - at]);
        }
        lemma_plain_end(s, at, end);
        assert(!telling(s[at]));
    }
}

pub proof fn lemma_bare_read(text: Seq<u8>)
    requires
        bare(text),
    ensures
        forall|s: Seq<u8>, at: int| #[trigger] stands(s, at, text) ==> element_at(s, at) == Some(
            (Some(text), at + text.len()),
        ),
{
    lemma_unquoted_read(text);
}

pub proof fn lemma_null_read(word: Seq<u8>)
    requires
        word == seq![b'N', b'U', b'L', b'L'],
    ensures
        forall|s: Seq<u8>, at: int| #[trigger] stands(s, at, word) ==> element_at(s, at) == Some(
            (None::<Seq<u8>>, at + word.len()),
        ),
{
    lemma_unquoted_read(word);
}

proof fn lemma_backslashed_read(s: Seq<u8>, at: int, text: Seq<u8>)
    requires
        0 <= at,
        at + backslashed(text).len() < s.len(),
        s.subrange(at, at + backslashed(text).len()) == backslashed(text),
        s[at + backslashed(text).len()] == b'"',
    ensures
        read_element(s, at) == Some((text, at + backslashed(text).len() + 1)),
    decreases text.len(),
{
    let all = backslashed(text);
    if text.len() == 0 {
        assert(text =~= Seq::empty());
    } else {
        let rest = backslashed(text.drop_first());
        let first = all.len() - rest.len();
        let here = s.subrange(at, at + all.len());
        assert(s.subrange(at + first, at + first + rest.len()) =~= rest) by {
            assert forall|i: int| 0 <= i < rest.len() implies s[at + first + i] == rest[i] by {
                assert(here[first + i] == all[first + i]);
            }
        }
        assert(s[at] == here[0]);
        if first == 2 {
            assert(s[at + 1] == here[1]);
        }
        lemma_backslashed_read(s, at + first, text.drop_first());
        assert(seq![text[0]] + text.drop_first() =~= text);
    }
}

pub proof fn lemma_quoted_element_read(text: Seq<u8>)
    ensures
        ({
            let element = seq![b'"'] + backslashed(text) + seq![b'"'];
            forall|s: Seq<u8>, at: int| #[trigger] stands(s, at, element) ==> element_at(s, at)
                == Some((Some(text), at + element.len()))
        }),
{
    let inner = backslashed(text);
    let element = seq![b'"'] + inner + seq![b'"'];
    assert forall|s: Seq<u8>, at: int| #[trigger] stands(s, at, element) implies element_at(s, at)
        == Some((Some(text), at + element.len())) by {
        let here = s.subrange(at, at + element.len());
        assert(s[at] == here[0]);
        assert(s[at + 1 + inner.len()] == here[1 + inner.len() as int]);
        assert(s.subrange(at + 1, at + 1 + inner.len()) =~= inner) by {
            assert forall|i: int| 0 <= i < inner.len() implies s[at + 1 + i] == inner[i] by {
                assert(here[1 + i] == element[1 + i]);
            }
        }
        lemma_backslashed_read(s, at + 1, text);
    }
}

// That a lexeme is read the same wherever it stands, as long as what follows it
// cannot run into it.

spec fn same(s: Seq<u8>, i: int, t: Seq<u8>, j: int, length: int) -> bool {
    forall|k: int| #![trigger s[k]] i <= k < i + length ==> t[k - i + j] == s[k]
}

/// Whether `after` starts anew when it stands behind `before`.
spec fn apart(before: u8, after: u8) -> bool {
    ||| after == b' '
    ||| !joining(before) && after != b'-' && after != b'*'
    ||| !joining(after) && before != b'-' && before != b'/'
}

spec fn next_apart(s: Seq<u8>, end: int, t: Seq<u8>, there: int) -> bool {
    ||| end == s.len() && there == t.len()
    ||| end < s.len() && (there == t.len() || t[there] == s[end] || apart(t[there - 1], t[there]))
}

proof fn lemma_run_bounds(s: Seq<u8>, at: int, run: Run)
    requires
        0 <= at <= s.len(),
    ensures
        at <= run_end(s, at, run) <= s.len(),
        forall|k: int| at <= k < run_end(s, at, run) ==> in_run(#[trigger] s[k], run),
        run_end(s, at, run) < s.len() ==> !in_run(s[run_end(s, at, run)], run),
    decreases s.len() - at,
{
    if at < s.len() && in_run(s[at], run) {
        lemma_run_bounds(s, at + 1, run);
    }
}

proof fn lemma_run_same(s: Seq<u8>, i: int, t: Seq<u8>, j: int, run: Run)
    requires
        0 <= i <= s.len(),
        0 <= j,
        ({
            let end = run_end(s, i, run);
            let there = j + end - i;
            &&& there <= t.len()
            &&& same(s, i, t, j, end - i)
            &&& there == t.len() || !in_run(t[there], run)
        }),
    ensures
        run_end(t, j, run) == j + run_end(s, i, run) - i,
    decreases s.len() - i,
{
    lemma_run_bounds(s, i, run);
    if i < s.len() && in_run(s[i], run) {
        lemma_run_bounds(s, i + 1, run);
        assert(t[j] == s[i]);
        lemma_run_same(s, i + 1, t, j + 1, run);
    }
}

proof fn lemma_text_bounds(s: Seq<u8>, at: int, quote: u8, style: Style)
    requires
        0 <= at <= s.len(),
    ensures
        at <= text_end(s, at, quote, style) <= s.len(),
        at < s.len() ==> at < text_end(s, at, quote, style),
    decreases s.len() - at,
{
    if at < s.len() {
        lemma_text_bounds(s, at + 1, quote, style);
        if at + 1 < s.len() {
            lemma_text_bounds(s, at + 2, quote, style);
        }
    }
}

proof fn lemma_text_same(s: Seq<u8>, i: int, t: Seq<u8>, j: int, quote: u8, style: Style)
    requires
        0 <= i <= s.len(),
        0 <= j,
        ({
            let end = text_end(s, i, quote, style);
            let there = j + end - i;
            &&& there <= t.len()
            &&& same(s, i, t, j, end - i)
            &&& end == s.len() && there == t.len() || end < s.len() && (there == t.len()
                || !style.doubles || t[there] != quote)
        }),
    ensures
        text_end(t, j, quote, style) == j + text_end(s, i, quote, style) - i,
    decreases s.len() - i,
{
    lemma_text_bounds(s, i, quote, style);
    if i < s.len() {
        assert(t[j] == s[i]);
        if i + 1 < s.len() {
            lemma_text_bounds(s, i + 1, quote, style);
            lemma_text_bounds(s, i + 2, quote, style);
        }
        if style.backslashes && s[i] == b'\\' {
            if i + 1 < s.len() {
                assert(t[j + 1] == s[i + 1]);
                lemma_text_same(s, i + 2, t, j + 2, quote, style);
            }
        } else if s[i] == quote {
            if style.doubles && i + 1 < s.len() && s[i + 1] == quote {
                assert(t[j + 1] == s[i + 1]);
                lemma_text_same(s, i + 2, t, j + 2, quote, style);
            }
        } else {
            lemma_text_same(s, i + 1, t, j + 1, quote, style);
        }
    }
}

proof fn lemma_triple_bounds(s: Seq<u8>, at: int, quote: u8)
    requires
        0 <= at,
    ensures
        triple_end(s, at, quote) <= s.len(),
        at < s.len() ==> at < triple_end(s, at, quote),
    decreases s.len() - at,
{
    if at < s.len() {
        lemma_triple_bounds(s, at + 1, quote);
        if at + 1 < s.len() {
            lemma_triple_bounds(s, at + 2, quote);
        }
    }
}

proof fn lemma_triple_same(s: Seq<u8>, i: int, t: Seq<u8>, j: int, quote: u8)
    requires
        quote != b'\\',
        0 <= i <= s.len(),
        0 <= j,
        ({
            let end = triple_end(s, i, quote);
            let there = j + end - i;
            &&& there <= t.len()
            &&& same(s, i, t, j, end - i)
        }),
        triple_end(s, i, quote) == s.len() ==> j + s.len() - i == t.len(),
    ensures
        triple_end(t, j, quote) == j + triple_end(s, i, quote) - i,
    decreases s.len() - i,
{
    lemma_triple_bounds(s, i, quote);
    if i < s.len() {
        let end = triple_end(s, i, quote);
        assert(t[j] == s[i]);
        lemma_triple_bounds(s, i + 1, quote);
        lemma_triple_bounds(s, i + 2, quote);
        if i + 1 < end {
            assert(t[j + 1] == s[i + 1]);
        }
        if i + 2 < end {
            assert(t[j + 2] == s[i + 2]);
        }
        if s[i] == b'\\' {
            if i + 2 <= s.len() {
                lemma_triple_same(s, i + 2, t, j + 2, quote);
            }
        } else if !triple_at(s, i, quote) {
            lemma_triple_ends_late(s, i + 1, quote);
            lemma_triple_same(s, i + 1, t, j + 1, quote);
        }
    }
}

/// A close is three bytes, so none is found sooner than that.
proof fn lemma_triple_ends_late(s: Seq<u8>, at: int, quote: u8)
    requires
        0 <= at,
    ensures
        triple_end(s, at, quote) == s.len() || triple_end(s, at, quote) >= at + 3,
    decreases s.len() - at,
{
    if at < s.len() {
        lemma_triple_ends_late(s, at + 1, quote);
        if at + 1 < s.len() {
            lemma_triple_ends_late(s, at + 2, quote);
        }
    }
}

proof fn lemma_line_bounds(s: Seq<u8>, at: int)
    requires
        0 <= at,
    ensures
        line_end(s, at) <= s.len(),
        at < s.len() ==> at < line_end(s, at),
    decreases s.len() - at,
{
    if at < s.len() {
        lemma_line_bounds(s, at + 1);
    }
}

proof fn lemma_line_same(s: Seq<u8>, i: int, t: Seq<u8>, j: int)
    requires
        0 <= i <= s.len(),
        0 <= j,
        j + line_end(s, i) - i <= t.len(),
        same(s, i, t, j, line_end(s, i) - i),
        line_end(s, i) == s.len() ==> j + s.len() - i == t.len(),
    ensures
        line_end(t, j) == j + line_end(s, i) - i,
    decreases s.len() - i,
{
    lemma_line_bounds(s, i);
    if i < s.len() {
        assert(t[j] == s[i]);
        lemma_line_bounds(s, i + 1);
        if !line_break(s[i]) {
            lemma_line_same(s, i + 1, t, j + 1);
        }
    }
}

proof fn lemma_block_bounds(s: Seq<u8>, at: int, depth: nat, nests: bool)
    requires
        0 <= at,
    ensures
        block_end(s, at, depth, nests) <= s.len(),
        at < s.len() ==> at < block_end(s, at, depth, nests),
        block_end(s, at, depth, nests) == s.len() || block_end(s, at, depth, nests) >= at + 2,
    decreases s.len() - at,
{
    if at < s.len() {
        lemma_block_bounds(s, at + 1, depth, nests);
        if at + 1 < s.len() {
            lemma_block_bounds(s, at + 2, depth + 1, nests);
        }
        if at + 1 < s.len() && depth > 1 {
            lemma_block_bounds(s, at + 2, (depth - 1) as nat, nests);
        }
    }
}

proof fn lemma_block_same(s: Seq<u8>, i: int, t: Seq<u8>, j: int, depth: nat, nests: bool)
    requires
        0 <= i <= s.len(),
        0 <= j,
        j + block_end(s, i, depth, nests) - i <= t.len(),
        same(s, i, t, j, block_end(s, i, depth, nests) - i),
        block_end(s, i, depth, nests) == s.len() ==> j + s.len() - i == t.len(),
    ensures
        block_end(t, j, depth, nests) == j + block_end(s, i, depth, nests) - i,
    decreases s.len() - i,
{
    lemma_block_bounds(s, i, depth, nests);
    if i < s.len() {
        assert(t[j] == s[i]);
        if i + 1 < block_end(s, i, depth, nests) {
            assert(t[j + 1] == s[i + 1]);
        }
        if nests && pair_at(s, i, b'/', b'*') {
            lemma_block_bounds(s, i + 2, depth + 1, nests);
            lemma_block_same(s, i + 2, t, j + 2, depth + 1, nests);
        } else if pair_at(s, i, b'*', b'/') {
            if depth > 1 {
                lemma_block_bounds(s, i + 2, (depth - 1) as nat, nests);
                lemma_block_same(s, i + 2, t, j + 2, (depth - 1) as nat, nests);
            }
        } else {
            lemma_block_bounds(s, i + 1, depth, nests);
            lemma_block_same(s, i + 1, t, j + 1, depth, nests);
        }
    }
}

proof fn lemma_dollar_bounds(s: Seq<u8>, at: int, tag: Seq<u8>)
    requires
        0 <= at <= s.len(),
        tag.len() > 0,
    ensures
        dollar_end(s, at, tag) <= s.len(),
        dollar_end(s, at, tag) == s.len() || dollar_end(s, at, tag) >= at + tag.len(),
        at <= dollar_end(s, at, tag),
    decreases s.len() - at,
{
    if at < s.len() {
        lemma_dollar_bounds(s, at + 1, tag);
    }
}

proof fn lemma_dollar_same(s: Seq<u8>, i: int, t: Seq<u8>, j: int, tag: Seq<u8>)
    requires
        tag.len() > 0,
        0 <= i <= s.len(),
        0 <= j,
        j + dollar_end(s, i, tag) - i <= t.len(),
        same(s, i, t, j, dollar_end(s, i, tag) - i),
        dollar_end(s, i, tag) == s.len() ==> j + s.len() - i == t.len(),
    ensures
        dollar_end(t, j, tag) == j + dollar_end(s, i, tag) - i,
    decreases s.len() - i,
{
    lemma_dollar_bounds(s, i, tag);
    if i + tag.len() <= s.len() {
        let here = s.subrange(i, i + tag.len());
        let there = t.subrange(j, j + tag.len());
        assert(here =~= there) by {
            assert forall|k: int| 0 <= k < tag.len() implies here[k] == there[k] by {
                assert(t[(i + k) - i + j] == s[i + k]);
            }
        }
        if here != tag {
            lemma_dollar_bounds(s, i + 1, tag);
            lemma_dollar_same(s, i + 1, t, j + 1, tag);
        }
    }
}

proof fn lemma_lexeme_bounds(s: Seq<u8>, at: int, dialect: Dialect)
    requires
        0 <= at < s.len(),
    ensures
        at < lexeme_end(s, at, dialect) <= s.len(),
{
    let word = run_end(s, at + 1, Run::Word);
    let tag = run_end(s, at + 1, Run::Tag) + 1;
    lemma_run_bounds(s, at + 1, Run::Word);
    lemma_run_bounds(s, at + 1, Run::Tag);
    lemma_run_bounds(s, at_name(s, at), Run::Name);
    lemma_text_bounds(s, at + 1, s[at], style_of(s[at], dialect));
    lemma_triple_bounds(s, at + 3, s[at]);
    lemma_line_bounds(s, at);
    lemma_block_bounds(s, at + 2, 1, dialect is Postgres);
    if tag_at(s, at) {
        lemma_dollar_bounds(s, tag, s.subrange(at, tag));
    }
    if word < s.len() {
        lemma_text_bounds(s, word + 1, b'\'', escape_style());
    }
}

proof fn lemma_lexeme_same(s: Seq<u8>, i: int, t: Seq<u8>, j: int, dialect: Dialect)
    requires
        0 <= i < s.len(),
        0 <= j,
        ({
            let end = lexeme_end(s, i, dialect);
            let there = j + end - i;
            &&& there <= t.len()
            &&& same(s, i, t, j, end - i)
            &&& next_apart(s, end, t, there)
        }),
    ensures
        lexeme_end(t, j, dialect) == j + lexeme_end(s, i, dialect) - i,
{
    let byte = s[i];
    let end = lexeme_end(s, i, dialect);
    let there = j + end - i;
    lemma_lexeme_bounds(s, i, dialect);
    assert(t[j] == byte);
    assert(t[there - 1] == s[end - 1]);
    if i + 1 < end {
        assert(t[j + 1] == s[i + 1]);
    }
    if i + 2 < end {
        assert(t[j + 2] == s[i + 2]);
    }
    if quote_byte(byte) {
        lemma_quoted_same(s, i, t, j, dialect);
    } else if comment_at(s, i, dialect) {
        if pair_at(s, i, b'/', b'*') {
            lemma_block_bounds(s, i + 2, 1, dialect is Postgres);
            lemma_block_same(s, i + 2, t, j + 2, 1, dialect is Postgres);
        } else {
            lemma_line_same(s, i, t, j);
        }
    } else if byte == b'@' {
        lemma_run_bounds(s, at_name(s, i), Run::Name);
        if !(at_name(s, i) < s.len() && digit(s[at_name(s, i)])) {
            lemma_run_same(s, at_name(s, i), t, j + at_name(s, i) - i, Run::Name);
        }
    } else if in_run(byte, Run::Word) {
        lemma_word_same(s, i, t, j, dialect);
    }
}

proof fn lemma_quoted_same(s: Seq<u8>, i: int, t: Seq<u8>, j: int, dialect: Dialect)
    requires
        0 <= i < s.len(),
        0 <= j,
        quote_byte(s[i]),
        ({
            let end = quoted_end(s, i, dialect);
            let there = j + end - i;
            &&& there <= t.len()
            &&& same(s, i, t, j, end - i)
            &&& next_apart(s, end, t, there)
        }),
    ensures
        quoted_end(t, j, dialect) == j + quoted_end(s, i, dialect) - i,
{
    let quote = s[i];
    let end = quoted_end(s, i, dialect);
    let there = j + end - i;
    lemma_text_bounds(s, i + 1, quote, style_of(quote, dialect));
    lemma_triple_bounds(s, i + 3, quote);
    assert(i < end);
    assert(t[j] == quote);
    assert(t[there - 1] == s[end - 1]);
    if i + 1 < end {
        assert(t[j + 1] == s[i + 1]);
    }
    if i + 2 < end {
        assert(t[j + 2] == s[i + 2]);
    }
    if dialect is BigQuery && quote != b'`' && triple_at(s, i, quote) {
        lemma_triple_ends_late(s, i + 3, quote);
        lemma_triple_same(s, i + 3, t, j + 3, quote);
    } else {
        let style = style_of(quote, dialect);
        lemma_text_closed(s, i + 1, quote, style);
        lemma_text_same(s, i + 1, t, j + 1, quote, style);
    }
}

/// A text that ends before `s` does ends in its quote, and in PostgreSQL not
/// with a second one behind it.
proof fn lemma_text_closed(s: Seq<u8>, at: int, quote: u8, style: Style)
    requires
        0 <= at <= s.len(),
    ensures
        ({
            let end = text_end(s, at, quote, style);
            end < s.len() ==> s[end - 1] == quote && (style.doubles ==> s[end] != quote)
        }),
    decreases s.len() - at,
{
    if at < s.len() {
        lemma_text_closed(s, at + 1, quote, style);
        if at + 1 < s.len() {
            lemma_text_closed(s, at + 2, quote, style);
        }
    }
}

proof fn lemma_word_same(s: Seq<u8>, i: int, t: Seq<u8>, j: int, dialect: Dialect)
    requires
        0 <= i < s.len(),
        0 <= j,
        in_run(s[i], Run::Word),
        ({
            let end = lexeme_end(s, i, dialect);
            let there = j + end - i;
            &&& there <= t.len()
            &&& same(s, i, t, j, end - i)
            &&& next_apart(s, end, t, there)
        }),
    ensures
        lexeme_end(t, j, dialect) == j + lexeme_end(s, i, dialect) - i,
{
    let end = lexeme_end(s, i, dialect);
    let there = j + end - i;
    let word = run_end(s, i + 1, Run::Word);
    let close = run_end(s, i + 1, Run::Tag);
    lemma_lexeme_bounds(s, i, dialect);
    lemma_run_bounds(s, i + 1, Run::Word);
    lemma_run_bounds(s, i + 1, Run::Tag);
    assert(t[j] == s[i]);
    assert(t[there - 1] == s[end - 1]);
    if i + 1 < end {
        assert(t[j + 1] == s[i + 1]);
    }
    if dialect is Postgres && tag_at(s, i) {
        let tag = s.subrange(i, close + 1);
        lemma_dollar_bounds(s, close + 1, tag);
        assert(t[close - i + j] == s[close]);
        lemma_run_same(s, i + 1, t, j + 1, Run::Tag);
        assert(t.subrange(j, close - i + j + 1) =~= tag) by {
            assert forall|k: int| 0 <= k < tag.len() implies t[j + k] == tag[k] by {
                assert(t[(i + k) - i + j] == s[i + k]);
            }
        }
        lemma_dollar_same(s, close + 1, t, close + 1 - i + j, tag);
    } else if dialect is Postgres && word == i + 1 && (s[i] == b'E' || s[i] == b'e') && word
        < s.len() && s[word] == b'\'' {
        lemma_text_bounds(s, i + 2, b'\'', escape_style());
        lemma_run_same(s, i + 1, t, j + 1, Run::Word);
        lemma_text_closed(s, i + 2, b'\'', escape_style());
        lemma_text_same(s, i + 2, t, j + 2, b'\'', escape_style());
    } else {
        assert(end == word);
        lemma_run_same(s, i + 1, t, j + 1, Run::Word);
        if s[i] == b'$' {
            lemma_tag_within_word(s, i + 1);
            if close < end {
                assert(t[close - i + j] == s[close]);
            }
            lemma_run_same(s, i + 1, t, j + 1, Run::Tag);
        }
    }
}

proof fn lemma_tag_within_word(s: Seq<u8>, at: int)
    requires
        0 <= at <= s.len(),
    ensures
        run_end(s, at, Run::Tag) <= run_end(s, at, Run::Word),
    decreases s.len() - at,
{
    if at < s.len() {
        lemma_tag_within_word(s, at + 1);
        lemma_run_bounds(s, at + 1, Run::Word);
    }
}

// That a value is read as itself, whatever stands behind it.

/// Whether a lexeme that starts at `at` ends at `to`, lexeme by lexeme.
spec fn reaches(s: Seq<u8>, at: int, to: int, dialect: Dialect) -> bool
    decreases to - at,
{
    let end = lexeme_end(s, at, dialect);
    at == to || 0 <= at < to && at < end <= to && reaches(s, end, to, dialect)
}

/// Words, points, parentheses, and signs none of which stand together.
spec fn plain(s: Seq<u8>) -> bool {
    forall|i: int| 0 <= i < s.len() ==> plain_at(s, i)
}

spec fn plain_at(s: Seq<u8>, i: int) -> bool {
    let byte = #[trigger] s[i];
    ||| in_run(byte, Run::Name) || byte == b'.' || byte == b'(' || byte == b')'
    ||| (byte == b'+' || byte == b'-') && i + 1 < s.len() && s[i + 1] != b'-'
}

proof fn lemma_plain_reaches(v: Seq<u8>, at: int, dialect: Dialect)
    requires
        plain(v),
        0 <= at <= v.len(),
    ensures
        reaches(v.push(b' '), at, v.len() as int, dialect),
    decreases v.len() - at,
{
    let s = v.push(b' ');
    if at < v.len() {
        assert(plain_at(v, at));
        assert(s[at] == v[at]);
        lemma_run_bounds(s, at + 1, Run::Word);
        let word = run_end(s, at + 1, Run::Word);
        assert(s[v.len() as int] == b' ');
        if word < v.len() {
            assert(plain_at(v, word));
        }
        lemma_lexeme_bounds(s, at, dialect);
        if at + 1 < v.len() {
            assert(s[at + 1] == v[at + 1]);
            assert(plain_at(v, at + 1));
        }
        assert(lexeme_end(s, at, dialect) <= v.len());
        lemma_plain_reaches(v, lexeme_end(s, at, dialect), dialect);
    }
}

proof fn lemma_digits(s: Seq<u8>, at: int)
    requires
        0 <= at <= s.len(),
    ensures
        at <= digits_end(s, at) <= s.len(),
        forall|k: int| at <= k < digits_end(s, at) ==> digit(#[trigger] s[k]),
    decreases s.len() - at,
{
    if at < s.len() && digit(s[at]) {
        lemma_digits(s, at + 1);
    }
}

proof fn lemma_numeral_plain(s: Seq<u8>)
    requires
        numeral(s),
    ensures
        plain(s),
        s.len() > 0,
        !(s.last() == b'-') && !(s.last() == b'/'),
{
    let from = if signed(s, 0) { 1int } else { 0 };
    if s.len() == 0 {
        assert(digits_end(s, 0) == 0);
    }
    lemma_digits(s, from);
    let whole = digits_end(s, from);
    if whole < s.len() {
        lemma_digits(s, whole + 1);
    }
    let mantissa = if whole < s.len() && s[whole] == b'.' {
        digits_end(s, whole + 1)
    } else {
        whole
    };
    if mantissa < s.len() {
        let exponent = if signed(s, mantissa + 1) { mantissa + 2 } else { mantissa + 1 };
        lemma_digits(s, exponent);
        assert(digit(s[exponent]));
        assert forall|i: int| 0 <= i < s.len() implies plain_at(s, i) by {
            if i == 0 && from == 1 {
                assert(from < whole || s[1] == b'.');
            }
        }
    } else {
        assert forall|i: int| 0 <= i < s.len() implies plain_at(s, i) by {
            if i == 0 && from == 1 {
                assert(from < whole || s[1] == b'.');
            }
        }
    }
}

/// What `lemma_filled` needs to know of a value.
proof fn lemma_written(value: Value<'_>, dialect: Dialect)
    requires
        whole(value),
    ensures
        ({
            let v = written(value, dialect);
            &&& v.len() > 0
            &&& v[0] != b'-' && v[0] != b'*'
            &&& v.last() != b'-' && v.last() != b'/'
            &&& reaches(v.push(b' '), 0, v.len() as int, dialect)
        }),
{
    let v = written(value, dialect);
    match value {
        Value::Text(text) => {
            lemma_literal(text@, dialect);
            assert(v.last() == b'\'');
            assert(reaches(v.push(b' '), v.len() as int, v.len() as int, dialect));
        },
        Value::Number(number) => {
            let n = number@;
            lemma_numeral_plain(n);
            if signed(n, 0) {
                assert forall|i: int| 0 <= i < v.len() implies plain_at(v, i) by {
                    if 0 < i < v.len() - 1 {
                        assert(v[i] == n[i - 1]);
                        assert(plain_at(n, i - 1));
                        if i < v.len() - 2 {
                            assert(v[i + 1] == n[i]);
                        }
                    }
                }
            } else {
                assert(plain_at(n, 0));
            }
            lemma_plain_reaches(v, 0, dialect);
        },
        _ => {
            lemma_plain_reaches(v, 0, dialect);
        },
    }
}

/// Reads `v`, which stands at `j` in `t`, from its `i` on.
proof fn lemma_walk(v: Seq<u8>, i: int, t: Seq<u8>, j: int, dialect: Dialect)
    requires
        0 <= i <= v.len(),
        0 < v.len(),
        0 <= j,
        j + v.len() <= t.len(),
        t.subrange(j, j + v.len()) == v,
        reaches(v.push(b' '), i, v.len() as int, dialect),
        j + v.len() == t.len() || apart(v.last(), t[j + v.len()]),
    ensures
        lexemes(t, j + i, dialect) == lexemes(v.push(b' '), i, dialect) + lexemes(
            t,
            j + v.len(),
            dialect,
        ),
    decreases v.len() - i,
{
    let s = v.push(b' ');
    let length = v.len() as int;
    if i == length {
        assert(lexeme_end(s, i, dialect) == i + 1) by {
            assert(s[i] == b' ');
        }
        assert(s.subrange(i, i + 1) =~= seq![b' ']);
        assert(lexemes(s, i + 1, dialect) =~= Seq::empty());
        assert(lexemes(s, i, dialect) =~= Seq::empty());
        assert(lexemes(t, j + i, dialect) =~= lexemes(s, i, dialect) + lexemes(t, j + i, dialect));
    } else {
        let end = lexeme_end(s, i, dialect);
        assert forall|k: int| 0 <= k < length implies #[trigger] s[k] == t[k + j] by {
            assert(t.subrange(j, j + length)[k] == v[k]);
        }
        assert(same(s, i, t, j + i, end - i)) by {
            assert forall|k: int| #![trigger s[k]] i <= k < i + (end - i) implies t[k - i + (j + i)]
                == s[k] by {
                assert(t[k + j] == s[k]);
            }
        }
        if end < length {
            assert(t[end + j] == s[end]);
        } else {
            assert(s[end] == b' ');
            assert(t[length - 1 + j] == s[length - 1]);
        }
        lemma_lexeme_same(s, i, t, j + i, dialect);
        assert(t.subrange(j + i, j + end) =~= s.subrange(i, end)) by {
            assert forall|k: int| 0 <= k < end - i implies #[trigger] t[j + i + k] == s[i + k] by {
                assert(t[(i + k) + j] == s[i + k]);
            }
        }
        lemma_walk(v, end, t, j, dialect);
        assert(lexemes(t, j + i, dialect) =~= lexemes(s, i, dialect) + lexemes(
            t,
            j + length,
            dialect,
        ));
    }
}

proof fn lemma_space(t: Seq<u8>, at: int, dialect: Dialect)
    requires
        0 <= at < t.len(),
        t[at] == b' ',
    ensures
        lexemes(t, at, dialect) == lexemes(t, at + 1, dialect),
{
    assert(t.subrange(at, at + 1) =~= seq![b' ']);
    assert(lexemes(t, at, dialect) =~= lexemes(t, at + 1, dialect));
}

/// How what is filled starts: as the statement does, or with a value that has
/// been set apart from what is before it.
proof fn lemma_filled_starts(s: Seq<u8>, at: int, values: Seq<Value<'_>>, dialect: Dialect)
    requires
        0 <= at <= s.len(),
        forall|i: int| 0 <= i < values.len() ==> whole(#[trigger] values[i]),
    ensures
        ({
            let out = filled(s, at, values, dialect);
            &&& at == s.len() <==> out.len() == 0
            &&& at < s.len() ==> out[0] == s[at] || out[0] == b' ' || s[at] == b'@' && (at > 0
                ==> !joining(s[at - 1])) && out[0] != b'-' && out[0] != b'*'
        }),
{
    if at < s.len() {
        lemma_lexeme_bounds(s, at, dialect);
        if values.len() > 0 && s[at] == b'@' && blank_at(s, at) {
            assert(whole(values[0]));
            lemma_written(values[0], dialect);
        } else {
            let end = lexeme_end(s, at, dialect);
            assert(s.subrange(at, end)[0] == s[at]);
        }
    }
}

/// `lemma_filled` for a value, given that it holds of `rest` behind it.
proof fn lemma_value_filled(
    before: Seq<u8>,
    left: bool,
    value: Value<'_>,
    right: bool,
    rest: Seq<u8>,
    dialect: Dialect,
)
    requires
        whole(value),
        right || rest.len() == 0 || apart(written(value, dialect).last(), rest[0]),
    ensures
        ({
            let v = written(value, dialect);
            let start = before + space_if(left) + v + space_if(right);
            lexemes(start + rest, before.len() as int, dialect) == lexemes(v.push(b' '), 0, dialect)
                + lexemes(start + rest, start.len() as int, dialect)
        }),
{
    hide(lexeme_end);
    hide(lexemes);
    hide(written);
    hide(reaches);
    lemma_written(value, dialect);
    let v = written(value, dialect);
    let at = before.len() + space_if(left).len() as int;
    let close = at + v.len() as int;
    let t = before + space_if(left) + v + space_if(right) + rest;
    assert(t.subrange(at, close) =~= v);
    if left {
        assert(t[before.len() as int] == b' ');
        lemma_space(t, before.len() as int, dialect);
    }
    if right {
        assert(t[close] == b' ');
        lemma_space(t, close, dialect);
    } else if rest.len() > 0 {
        assert(t[close] == rest[0]);
    }
    lemma_walk(v, 0, t, at, dialect);
}

/// `lemma_filled` for a lexeme that stays, given that it holds of `rest` behind
/// it.
proof fn lemma_lexeme_filled(
    before: Seq<u8>,
    s: Seq<u8>,
    at: int,
    rest: Seq<u8>,
    dialect: Dialect,
)
    requires
        0 <= at < s.len(),
        ({
            let end = lexeme_end(s, at, dialect);
            &&& end == s.len() <==> rest.len() == 0
            &&& end < s.len() ==> rest[0] == s[end] || apart(s[end - 1], rest[0])
        }),
    ensures
        ({
            let lexeme = s.subrange(at, lexeme_end(s, at, dialect));
            let t = before + lexeme + rest;
            lexemes(t, before.len() as int, dialect) == unless_space(lexeme) + lexemes(
                t,
                (before + lexeme).len() as int,
                dialect,
            )
        }),
{
    hide(lexeme_end);
    lemma_lexeme_bounds(s, at, dialect);
    let end = lexeme_end(s, at, dialect);
    let lexeme = s.subrange(at, end);
    let t = before + lexeme + rest;
    let j = before.len() as int;
    let there = j + end - at;
    assert(same(s, at, t, j, end - at)) by {
        assert forall|k: int| #![trigger s[k]] at <= k < at + (end - at) implies t[k - at + j]
            == s[k] by {
            assert(lexeme[k - at] == s[k]);
        }
    }
    if end < s.len() {
        assert(t[there] == rest[0]);
        assert(t[there - 1] == lexeme[end - at - 1]);
    }
    lemma_lexeme_same(s, at, t, j, dialect);
    assert(t.subrange(j, there) =~= lexeme);
}

pub proof fn lemma_filled(
    before: Seq<u8>,
    s: Seq<u8>,
    at: int,
    values: Seq<Value<'_>>,
    dialect: Dialect,
)
    requires
        0 <= at <= s.len(),
        forall|i: int| 0 <= i < values.len() ==> whole(#[trigger] values[i]),
    ensures
        lexemes(before + filled(s, at, values, dialect), before.len() as int, dialect) == expected(
            s,
            at,
            values,
            dialect,
        ),
    decreases s.len() - at,
{
    hide(lexeme_end);
    hide(lexemes);
    hide(blank_at);
    hide(written);
    hide(reaches);
    if at < s.len() {
        lemma_lexeme_bounds(s, at, dialect);
        let end = lexeme_end(s, at, dialect);
        if values.len() > 0 && s[at] == b'@' && blank_at(s, at) {
            let value = values[0];
            assert(whole(value));
            lemma_written(value, dialect);
            let left = at > 0 && joining(s[at - 1]);
            let right = end < s.len() && joining(s[end]);
            let rest = filled(s, end, values.drop_first(), dialect);
            let start = before + space_if(left) + written(value, dialect) + space_if(right);
            assert forall|i: int| 0 <= i < values.drop_first().len() implies whole(
                #[trigger] values.drop_first()[i],
            ) by {
                assert(whole(values[i + 1]));
            }
            lemma_filled_starts(s, end, values.drop_first(), dialect);
            lemma_value_filled(before, left, value, right, rest, dialect);
            lemma_filled(start, s, end, values.drop_first(), dialect);
            assert(before + filled(s, at, values, dialect) =~= start + rest);
        } else {
            let lexeme = s.subrange(at, end);
            let rest = filled(s, end, values, dialect);
            lemma_filled_starts(s, end, values, dialect);
            lemma_lexeme_filled(before, s, at, rest, dialect);
            lemma_filled(before + lexeme, s, end, values, dialect);
            assert(before + filled(s, at, values, dialect) =~= before + lexeme + rest);
        }
    } else {
        reveal(lexemes);
    }
}

} // verus!
