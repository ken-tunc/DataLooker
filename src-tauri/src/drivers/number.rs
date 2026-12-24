//! How a number crosses to the window, whichever database it came from.

use serde_json::{Number, Value};

/// Beyond this, JavaScript rounds a number, so it is sent as a string.
const SAFE_INTEGER: i64 = 9_007_199_254_740_991;

pub fn integer(value: i64) -> Value {
    // `i64::MIN.abs()` has no positive i64 to be, so compare the magnitudes.
    if value.unsigned_abs() <= SAFE_INTEGER.unsigned_abs() {
        Value::Number(value.into())
    } else {
        Value::String(value.to_string())
    }
}

pub fn float(value: f64) -> Value {
    // NaN and the infinities have no JSON number form.
    Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or_else(|| Value::String(value.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers_past_the_safe_range_become_strings() {
        assert_eq!(integer(SAFE_INTEGER), Value::Number(SAFE_INTEGER.into()));
        assert_eq!(
            integer(SAFE_INTEGER + 1),
            Value::String("9007199254740992".into())
        );
        assert_eq!(
            integer(-SAFE_INTEGER - 1),
            Value::String("-9007199254740992".into())
        );
        assert_eq!(
            integer(i64::MIN),
            Value::String("-9223372036854775808".into())
        );
    }

    #[test]
    fn floats_without_a_json_form_become_strings() {
        assert_eq!(float(1.5), Value::Number(Number::from_f64(1.5).unwrap()));
        assert_eq!(float(f64::NAN), Value::String("NaN".into()));
        assert_eq!(float(f64::INFINITY), Value::String("inf".into()));
    }
}
