//! The same for the strings the rest of the app holds.

use super::{element, identifier, literal, Dialect};

/// What was put together from strings at characters' edges, as all of this
/// module is.
pub fn string(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).expect("whole characters")
}

pub fn quote_literal(text: &str, dialect: Dialect) -> String {
    string(literal(text.as_bytes(), dialect))
}

pub fn quote_name(name: &str, dialect: Dialect) -> String {
    string(identifier(name.as_bytes(), dialect))
}

/// An element of a PostgreSQL array's text, `None` for a null one.
pub fn quote_element(text: Option<&str>) -> String {
    string(element(text.map(str::as_bytes)))
}
