//! JSON helpers that reproduce how a JavaScript peer sees values.
//!
//! The desktop parses every number as an IEEE-754 double and compares strings
//! by UTF-16 code unit. Anything Yutty decides by comparison (equality of
//! values, ordering of ids, winner tie-breaks) must use these helpers, not
//! Rust's defaults, or the two sides will disagree on a few inputs.

use std::cmp::Ordering;

use serde_json::Value;

/// `a < b` as JavaScript evaluates it for strings: lexicographic over UTF-16
/// code units. Differs from Rust's byte order when one string has a
/// character above U+FFFF and the other one in U+E000..=U+FFFF.
pub fn cmp_utf16(a: &str, b: &str) -> Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

/// The number as a JavaScript peer holds it.
pub fn as_f64(n: &serde_json::Number) -> f64 {
    // `as_f64` is lossy for large u64/i64 exactly the way JSON.parse is.
    n.as_f64().unwrap_or(f64::NAN)
}

/// Structural equality as a JavaScript peer would decide it after
/// `JSON.parse`: numbers compare as doubles (so `1`, `1.0` and `-0` vs `0`
/// are equal), object key order is irrelevant, arrays compare in order.
pub fn js_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => as_f64(x) == as_f64(y),
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| js_eq(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| js_eq(v, w)))
        }
        _ => false,
    }
}

/// A number as JavaScript would write it: integral values without a
/// fraction (`6000`, not `6000.0`).
pub fn js_number(v: f64) -> Value {
    if v.fract() == 0.0 && v.abs() <= 9_007_199_254_740_991.0 {
        Value::from(v as i64)
    } else {
        Value::from(v)
    }
}

/// JavaScript's `\s` / `String.prototype.trim` whitespace (WhiteSpace and
/// LineTerminator). Differs from Rust's `char::is_whitespace`: it includes
/// U+FEFF and excludes U+0085.
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
            | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
    )
}

/// `s.trim()` as JavaScript does it.
pub fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn utf16_order_differs_from_byte_order() {
        // U+1F600 encodes as surrogates D83D DE00; U+FF5E is a single unit.
        let astral = "\u{1F600}";
        let bmp_high = "\u{FF5E}";
        assert_eq!(astral.cmp(bmp_high), Ordering::Greater);
        assert_eq!(cmp_utf16(astral, bmp_high), Ordering::Less);
    }

    #[test]
    fn numbers_compare_as_doubles() {
        let a: Value = serde_json::from_str("1").unwrap();
        let b: Value = serde_json::from_str("1.0").unwrap();
        assert!(js_eq(&a, &b));
        assert!(js_eq(&json!(0.0), &serde_json::from_str("-0").unwrap()));
        assert!(!js_eq(&json!(1), &json!("1")));
    }

    #[test]
    fn object_key_order_is_irrelevant() {
        let a: Value = serde_json::from_str(r#"{"a":1,"b":[1,2]}"#).unwrap();
        let b: Value = serde_json::from_str(r#"{"b":[1,2],"a":1}"#).unwrap();
        assert!(js_eq(&a, &b));
        let c: Value = serde_json::from_str(r#"{"b":[2,1],"a":1}"#).unwrap();
        assert!(!js_eq(&a, &c));
    }
}

