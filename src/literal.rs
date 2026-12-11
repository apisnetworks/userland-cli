//! Default values as the panel writes them, turned into values that can be
//! sent.
//!
//! Two spellings occur.  PHP source form, as in a signature written out by
//! hand: `null`, `true`, `12`, `'text'`, `[]`, `['a' => 1]`, `array()`.  And
//! what PHP's `ReflectionParameter` prints, which is what the panel returns:
//! `NULL`, `'text'`, `[]`, `['a' => 1]`, and on older PHP `Array` and strings
//! cut off after fifteen characters.  A constant or an expression has no
//! value outside the panel; such a default is unknown, never guessed.

use crate::beacon::{self, PArr, PKey, PVal};
use crate::json::Value;

/// Read a literal in PHP source form: `null`, `true`, `12`, `1.5`, `'text'`,
/// `[]`, `['a' => 1]`, `array()`.  Anything else gives `None`.
pub fn php_literal(text: &str) -> Option<PVal> {
    let mut p = Literal { b: text.as_bytes(), i: 0 };
    let v = p.value(0)?;
    p.space();
    (p.i == p.b.len()).then_some(v)
}

struct Literal<'a> {
    b: &'a [u8],
    i: usize,
}

impl Literal<'_> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn space(&mut self) {
        while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            self.i += 1;
        }
    }

    fn eat(&mut self, token: &[u8]) -> bool {
        let hit = self.b[self.i..].starts_with(token);
        if hit {
            self.i += token.len();
        }
        hit
    }

    fn value(&mut self, depth: usize) -> Option<PVal> {
        self.space();
        match self.peek()? {
            b'[' => {
                self.i += 1;
                self.array(b']', depth)
            }
            b'\'' | b'"' => self.string().map(PVal::Str),
            c if c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.') => self.number(),
            c if c.is_ascii_alphabetic() || c == b'_' || c == b'\\' => {
                let start = self.i;
                while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'\\') {
                    self.i += 1;
                }
                let word = self.b[start..self.i].to_ascii_lowercase();
                match word.as_slice() {
                    b"null" => Some(PVal::Null),
                    b"true" => Some(PVal::Bool(true)),
                    b"false" => Some(PVal::Bool(false)),
                    b"array" => {
                        self.space();
                        self.eat(b"(").then_some(())?;
                        self.array(b')', depth)
                    }
                    _ => None, // a constant
                }
            }
            _ => None,
        }
    }

    fn array(&mut self, close: u8, depth: usize) -> Option<PVal> {
        if depth >= 32 {
            return None;
        }
        let mut arr = PArr::default();
        loop {
            self.space();
            if self.peek()? == close {
                self.i += 1;
                return Some(PVal::Arr(arr));
            }
            let first = self.value(depth + 1)?;
            self.space();
            if self.eat(b"=>") {
                let key = match first {
                    PVal::Int(n) => PKey::Int(n),
                    PVal::Str(s) => beacon::string_key(&s),
                    _ => return None,
                };
                let value = self.value(depth + 1)?;
                arr.set(key, value);
            } else {
                arr.push(first);
            }
            self.space();
            match self.peek()? {
                b',' => self.i += 1,
                c if c == close => {}
                _ => return None,
            }
        }
    }

    fn string(&mut self) -> Option<Vec<u8>> {
        let quote = self.peek()?;
        self.i += 1;
        let mut out = Vec::new();
        loop {
            let c = self.peek()?;
            self.i += 1;
            if c == quote {
                return Some(out);
            }
            if c == b'$' && quote == b'"' {
                return None; // interpolation
            }
            if c != b'\\' {
                out.push(c);
                continue;
            }
            let next = self.peek()?;
            let escaped = match (quote, next) {
                (_, b'\\') => Some(b'\\'),
                (b'\'', b'\'') => Some(b'\''),
                (b'\'', _) => None, // a backslash is itself in single quotes
                (b'"', b'"') => Some(b'"'),
                (b'"', b'$') => Some(b'$'),
                (b'"', b'n') => Some(b'\n'),
                (b'"', b't') => Some(b'\t'),
                (b'"', b'r') => Some(b'\r'),
                (b'"', b'v') => Some(0x0b),
                (b'"', b'f') => Some(0x0c),
                (b'"', b'e') => Some(0x1b),
                // \x41, \101, \u{..}: not worth guessing at
                (b'"', c) if c.is_ascii_alphanumeric() => return None,
                _ => None,
            };
            match escaped {
                Some(e) => {
                    out.push(e);
                    self.i += 1;
                }
                None => out.push(b'\\'),
            }
        }
    }

    fn number(&mut self) -> Option<PVal> {
        let start = self.i;
        if matches!(self.peek(), Some(b'-' | b'+')) {
            self.i += 1;
        }
        let digits = self.i;
        let mut float = false;
        while let Some(c) = self.peek() {
            match c {
                b'0'..=b'9' | b'_' => {}
                b'.' => float = true,
                b'e' | b'E' if self.i > digits => {
                    float = true;
                    if matches!(self.b.get(self.i + 1), Some(b'-' | b'+')) {
                        self.i += 1;
                    }
                }
                _ => break,
            }
            self.i += 1;
        }
        let text: String = self.b[start..self.i].iter().filter(|c| **c != b'_').map(|c| *c as char).collect();
        let body = text.trim_start_matches(['-', '+']);
        if body.is_empty() || !body.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
            return None;
        }
        if float {
            return text.parse::<f64>().ok().filter(|x| x.is_finite()).map(PVal::Float);
        }
        // 0755, 0x1f and 0b11 are not decimal; rather none than the wrong number
        if body.len() > 1 && body.starts_with('0') {
            return None;
        }
        match text.parse::<i64>() {
            Ok(n) => Some(PVal::Int(n)),
            Err(_) => text.parse::<f64>().ok().map(PVal::Float),
        }
    }
}


/// A default written in PHP source form, as the value to send.
pub fn source_default(text: &str) -> Option<Value> {
    php_literal(text).and_then(|v| v.to_json().ok())
}

/// A default as `ReflectionParameter` prints it, as the value to send.
///
/// Strings are the delicate part.  Current PHP prints them whole, with
/// control characters and backslashes escaped but quotes as they are; PHP up
/// to 8.0 prints the first fifteen bytes as they are and `...` for the rest.
/// So a string with a backslash reads differently depending on the PHP that
/// printed it, and one that ends in `...` after fifteen characters may be cut
/// short: both are left unknown.
pub fn reflected_default(text: &str) -> Option<Value> {
    let text = text.trim();
    if text.contains('\\') || text.chars().any(|c| c.is_control()) {
        return None;
    }
    let value = match text.strip_prefix('\'').and_then(|t| t.strip_suffix('\'')) {
        // a string on its own runs to the last quote; quotes inside are not escaped
        Some(inner) if text.len() >= 2 => {
            if inner.len() == 18 && inner.ends_with("...") {
                return None;
            }
            PVal::Str(inner.as_bytes().to_vec())
        }
        _ => php_literal(text)?,
    };
    value.to_json().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    #[test]
    fn php_literals() {
        let j = |s: &str| php_literal(s).map(|v| json::encode(&v.to_json().unwrap()));
        let some = |s: &str| Some(s.to_string());
        assert_eq!(j("null"), some("null"));
        assert_eq!(j("NULL"), some("null"));
        assert_eq!(j(" true "), some("true"));
        assert_eq!(j("False"), some("false"));
        assert_eq!(j("0"), some("0"));
        assert_eq!(j("-12"), some("-12"));
        assert_eq!(j("1_000"), some("1000"));
        assert_eq!(j("1.5"), some("1.5"));
        assert_eq!(php_literal("1e3"), Some(PVal::Float(1000.0)));
        assert_eq!(php_literal(".5"), Some(PVal::Float(0.5)));
        assert_eq!(j("''"), some("\"\""));
        assert_eq!(j(r"'it\'s a \\ \n'"), some(r#""it's a \\ \\n""#));
        assert_eq!(j(r#""a\tb\"c\\""#), some(r#""a\tb\"c\\""#));
        assert_eq!(j("[]"), some("[]"));
        assert_eq!(j("array()"), some("[]"));
        assert_eq!(j("array ( )"), some("[]"));
        assert_eq!(j("[1, 'two', [3], ]"), some(r#"[1,"two",[3]]"#));
        assert_eq!(j("['a' => 1, 'b' => ['c' => null]]"), some(r#"{"a":1,"b":{"c":null}}"#));
        // var_export's spelling
        assert_eq!(j("array ( 0 => 'a', 1 => 'b', )"), some(r#"["a","b"]"#));
        assert_eq!(j("array ( 'x' => true, )"), some(r#"{"x":true}"#));
        assert_eq!(j("['5' => 'a', 'b']"), some(r#"{"5":"a","6":"b"}"#));
        for not in [
            "",
            "PHP_INT_MAX",
            "self::FOO",
            "\\Foo\\Bar::BAZ",
            "Array",
            "1 + 2",
            "'a' . 'b'",
            "\"$x\"",
            "\"\\x41\"",
            "0755",
            "0x1F",
            "[1",
            "'open",
            "[1 2]",
            "[[] => 1]",
            "new Foo()",
            "-",
            "1 2",
        ] {
            assert_eq!(php_literal(not), None, "{:?}", not);
        }
        assert_eq!(php_literal("9223372036854775808"), Some(PVal::Float(9223372036854775808.0)));
    }

    #[test]
    fn what_reflection_prints() {
        // PHP 8.3, ReflectionParameter::__toString(), the text after " = "
        let j = |s: &str| reflected_default(s).map(|v| json::encode(&v));
        let some = |s: &str| Some(s.to_string());
        assert_eq!(j("''"), some("\"\""));
        assert_eq!(j("[]"), some("[]"));
        assert_eq!(j("NULL"), some("null"));
        assert_eq!(j("true"), some("true"));
        assert_eq!(j("false"), some("false"));
        assert_eq!(j("0"), some("0"));
        assert_eq!(j("-1"), some("-1"));
        assert_eq!(j("10"), some("10"));
        assert_eq!(j("1.5"), some("1.5"));
        assert_eq!(reflected_default("1.0E+25"), Some(Value::Float(1.0e25)));
        assert_eq!(reflected_default("2.0"), Some(Value::Float(2.0)));
        assert_eq!(j("'max'"), some("\"max\""));
        assert_eq!(j("'12'"), some("\"12\""));
        assert_eq!(j("'abcdefghijklmnopqrstuvwxyz'"), some("\"abcdefghijklmnopqrstuvwxyz\""));
        assert_eq!(j("'abcdefghijklmno'"), some("\"abcdefghijklmno\""));
        assert_eq!(j("'it's'"), some("\"it's\""));
        assert_eq!(j("['a', 'b']"), some(r#"["a","b"]"#));
        assert_eq!(
            j("['x' => [1, 2], 'y' => NULL, 'long' => 'abcdefghijklmnopqrstuvwxyz', 5 => true]"),
            some(r#"{"x":[1,2],"y":null,"long":"abcdefghijklmnopqrstuvwxyz","5":true}"#)
        );
        for unknown in [
            "self::KEEP",
            "PHP_INT_MAX",
            "Array",                 // PHP up to 8.0, any array
            "<default_value>",       // built-in functions
            "'abcdefghijklmno...'",  // PHP up to 8.0: possibly cut short
            "'a\\\\b'",              // a backslash: escaped or not, depending on the PHP
            "'a\\nb'",
            "['it's', 'x']",
            "",
        ] {
            assert_eq!(reflected_default(unknown), None, "{:?}", unknown);
        }
    }
}
