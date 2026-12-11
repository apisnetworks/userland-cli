//! YAML output: a port of the dumper in Symfony's Yaml component, which is
//! what the documented output of the panel's `cpcmd` shows (nested
//! sequences indented under their key, single quotes where a scalar needs
//! them, `{  }` for an empty array).
//!
//! `dump(value, inline, indent)` is `Yaml::dump($value, $inline, $indent)`
//! with no flags: block style down to depth `inline`, flow style below it.
//! Checked against Symfony 7.4 on the parity corpus (`tests/parity.sh`).

use crate::beacon::{self, PArr, PKey, PVal};
use crate::json;

/// Indentation of the panel's output, as its documentation shows it.
pub const INDENT: usize = 2;
/// Symfony's default depth at which nested arrays fold into one line; the
/// panel's `cpcmd` takes another from `YAML_INLINE`.
pub const INLINE: i64 = 2;

pub fn dump(value: &PVal, inline: i64, indent: usize) -> String {
    String::from_utf8_lossy(&block(value, inline, 0, indent.max(1))).into_owned()
}

fn filled(v: &PVal) -> Option<&PArr> {
    match v {
        PVal::Arr(a) if !a.items.is_empty() => Some(a),
        _ => None,
    }
}

/// `Dumper::doDump`.
fn block(v: &PVal, inline: i64, indent: usize, step: usize) -> Vec<u8> {
    let prefix = vec![b' '; indent];
    let arr = match filled(v) {
        Some(a) if inline > 0 => a,
        _ => {
            let mut out = prefix;
            out.extend(flow(v));
            return out;
        }
    };
    let map = !arr.is_list();
    let mut out = Vec::new();
    for (key, value) in &arr.items {
        if !out.is_empty() && out.last() != Some(&b'\n') {
            out.push(b'\n');
        }
        let inlined = inline - 1 <= 0 || filled(value).is_none();
        out.extend_from_slice(&prefix);
        if map {
            out.extend(flow_key(key));
            out.push(b':');
        } else {
            out.push(b'-');
        }
        out.push(if inlined { b' ' } else { b'\n' });
        out.extend(block(value, inline - 1, if inlined { 0 } else { indent + step }, step));
        if inlined {
            out.push(b'\n');
        }
    }
    out
}

fn flow_key(key: &PKey) -> Vec<u8> {
    match key {
        PKey::Int(n) => n.to_string().into_bytes(),
        PKey::Str(s) => scalar(s),
    }
}

/// `Inline::dump`.
fn flow(v: &PVal) -> Vec<u8> {
    match v {
        PVal::Null => b"null".to_vec(),
        PVal::Bool(true) => b"true".to_vec(),
        PVal::Bool(false) => b"false".to_vec(),
        PVal::Int(n) => n.to_string().into_bytes(),
        PVal::Float(x) => float(*x).into_bytes(),
        PVal::Str(s) => scalar(s),
        PVal::Arr(a) if !a.items.is_empty() && a.is_list() => {
            let items: Vec<Vec<u8>> = a.items.iter().map(|(_, v)| flow(v)).collect();
            let mut out = b"[".to_vec();
            out.extend(items.join(&b", "[..]));
            out.push(b']');
            out
        }
        PVal::Arr(a) => {
            let items: Vec<Vec<u8>> = a
                .items
                .iter()
                .map(|(k, v)| {
                    let mut pair = flow_key(k);
                    pair.extend_from_slice(b": ");
                    pair.extend(flow(v));
                    pair
                })
                .collect();
            // an empty array is "{  }"
            let mut out = b"{ ".to_vec();
            out.extend(items.join(&b", "[..]));
            out.extend_from_slice(b" }");
            out
        }
        PVal::Stack => b"{  }".to_vec(),
    }
}

/// `var_export` of a float, with YAML's spelling of the non-numbers.
fn float(x: f64) -> String {
    if x.is_nan() {
        return ".NaN".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { ".Inf".into() } else { "-.Inf".into() };
    }
    let mut s = json::php_float(x, None, 'E');
    if !s.contains(['.', 'E']) {
        s.push_str(".0");
    }
    s
}

fn quoted(s: &[u8], quote: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() + 2);
    out.push(quote);
    out.extend_from_slice(s);
    out.push(quote);
    out
}

/// A string, plain where YAML reads it back as the same string.
fn scalar(s: &[u8]) -> Vec<u8> {
    // text that would read as a number
    if beacon::is_numeric(s) && !s.iter().any(|b| matches!(b, 0x0c | b'\n' | b'\r' | b'\t' | 0x0b)) {
        return quoted(s, b'\'');
    }
    if s.is_empty() {
        return b"''".to_vec();
    }
    // not text: bytes that are not UTF-8, or control characters without an escape
    let binary = |b: &u8| !(*b == 0 || (0x07..=0x0d).contains(b) || *b == 0x1b || *b >= 0x20);
    let text = match std::str::from_utf8(s) {
        Ok(text) if !s.iter().any(binary) => text,
        _ => {
            let mut out = b"!!binary ".to_vec();
            out.extend(base64(s));
            return out;
        }
    };
    if text.chars().any(needs_escape) {
        return double_quoted(text);
    }
    if needs_single_quotes(text) {
        let single = single_quoted(text);
        if !text.contains('\'') {
            return single;
        }
        // doubling the quotes may come out longer than escaping
        let double = double_quoted(text);
        return if double.len() < single.len() { double } else { single };
    }
    if number_like(s) || timestamp_like(s) {
        return single_quoted(text);
    }
    s.to_vec()
}

/// `Escaper::REGEX_CHARACTER_TO_ESCAPE`
fn needs_escape(c: char) -> bool {
    c <= '\u{1f}' || matches!(c, '\u{7f}' | '\u{85}' | '\u{a0}' | '\u{2028}' | '\u{2029}')
}

/// `Escaper::escapeWithDoubleQuotes`
fn double_quoted(text: &str) -> Vec<u8> {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\0' => out.push_str("\\0"),
            '\u{07}' => out.push_str("\\a"),
            '\u{08}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{0b}' => out.push_str("\\v"),
            '\u{0c}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '\u{1b}' => out.push_str("\\e"),
            '\u{85}' => out.push_str("\\N"),
            '\u{a0}' => out.push_str("\\_"),
            '\u{2028}' => out.push_str("\\L"),
            '\u{2029}' => out.push_str("\\P"),
            c if c <= '\u{1f}' || c == '\u{7f}' => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out.into_bytes()
}

/// `Escaper::escapeWithSingleQuotes`
fn single_quoted(text: &str) -> Vec<u8> {
    format!("'{}'", text.replace('\'', "''")).into_bytes()
}

/// Unicode space separators, and what else `\s` takes in with them.
fn space(c: char) -> bool {
    matches!(c, ' ' | '\u{a0}' | '\u{1680}' | '\u{180e}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}')
}

/// `Escaper::requiresSingleQuoting`
fn needs_single_quotes(text: &str) -> bool {
    const WORDS: &[&str] = &["null", "~", "true", "false", "y", "n", "yes", "no", "on", "off", ".inf", ".nan", "..."];
    if WORDS.contains(&text.to_ascii_lowercase().as_str()) {
        return true;
    }
    if text.chars().any(|c| space(c) || "'\":{}[],&*#?".contains(c)) {
        return true;
    }
    text.chars().next().is_some_and(|c| "-?|<>=!%@`".contains(c) || c == '\u{feff}')
}

/// Text that YAML would read as a number although PHP does not: `1_000`,
/// `0o17`, `0x1f`.
fn number_like(s: &[u8]) -> bool {
    let unsigned = match s.first() {
        Some(b'+' | b'-') => &s[1..],
        _ => s,
    };
    // ^[+-]?[0-9][0-9_]*(\.[0-9_]+)?$
    let decimal = |t: &[u8]| {
        let digits = |d: &[u8]| !d.is_empty() && d.iter().all(|b| b.is_ascii_digit() || *b == b'_');
        let (whole, fraction) = match t.iter().position(|b| *b == b'.') {
            Some(dot) => (&t[..dot], Some(&t[dot + 1..])),
            None => (t, None),
        };
        let fraction_ok = match fraction {
            Some(f) => digits(f),
            None => true,
        };
        whole.first().is_some_and(u8::is_ascii_digit) && digits(whole) && fraction_ok
    };
    // ^[+-]?0o[0-7_]+$
    let octal = |t: &[u8]| t.len() > 2 && t.starts_with(b"0o") && t[2..].iter().all(|b| (b'0'..=b'7').contains(b) || *b == b'_');
    // ^0x[0-9a-fA-F_]+$
    let hex = s.len() > 2 && s.starts_with(b"0x") && s[2..].iter().all(|b| b.is_ascii_hexdigit() || *b == b'_');
    decimal(unsigned) || octal(unsigned) || hex
}

/// `Inline::getTimestampRegex`: `2001-12-14`, `2001-12-14t21:59:43.10-05:00`, ...
fn timestamp_like(s: &[u8]) -> bool {
    let mut i = 0;
    let digits = |i: &mut usize, min: usize, max: usize| {
        let n = s[*i..].iter().take(max).take_while(|b| b.is_ascii_digit()).count();
        *i += n;
        n >= min
    };
    let eat = |i: &mut usize, b: u8| {
        let hit = s.get(*i) == Some(&b);
        *i += hit as usize;
        hit
    };
    let blanks = |i: &mut usize| {
        let n = s[*i..].iter().take_while(|b| matches!(b, b' ' | b'\t')).count();
        *i += n;
        n
    };
    if !(digits(&mut i, 4, 4) && eat(&mut i, b'-') && digits(&mut i, 1, 2) && eat(&mut i, b'-') && digits(&mut i, 1, 2)) {
        return false;
    }
    if i == s.len() {
        return true;
    }
    // the time: T, t or blanks, then h:mm:ss
    let separated = match s[i] {
        b'T' | b't' => {
            i += 1;
            true
        }
        _ => blanks(&mut i) > 0,
    };
    if !(separated && digits(&mut i, 1, 2) && eat(&mut i, b':') && digits(&mut i, 2, 2) && eat(&mut i, b':') && digits(&mut i, 2, 2)) {
        return false;
    }
    if eat(&mut i, b'.') {
        digits(&mut i, 0, usize::MAX);
    }
    if i == s.len() {
        return true;
    }
    // the zone: Z, or a signed offset
    blanks(&mut i);
    if eat(&mut i, b'Z') {
        return i == s.len();
    }
    if !(eat(&mut i, b'-') || eat(&mut i, b'+')) || !digits(&mut i, 1, 2) {
        return false;
    }
    if eat(&mut i, b':') && !digits(&mut i, 2, 2) {
        return false;
    }
    i == s.len()
}

fn base64(bytes: &[u8]) -> Vec<u8> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(TABLE[(n >> 18) as usize & 63]);
        out.push(TABLE[(n >> 12) as usize & 63]);
        out.push(if chunk.len() > 1 { TABLE[(n >> 6) as usize & 63] } else { b'=' });
        out.push(if chunk.len() > 2 { TABLE[n as usize & 63] } else { b'=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn y(json_text: &str, inline: i64) -> String {
        dump(&PVal::from_json(&json::parse(json_text).unwrap()), inline, INDENT)
    }

    #[test]
    fn the_record_in_the_documentation() {
        // what `cpcmd misc:i admin:collect` prints in the ApisCP documentation
        let record = r#"{"parameters":["Parameter #0 [ <optional> array or NULL $params = Array ]","Parameter #1 [ <optional> array or NULL $query = NULL ]","Parameter #2 [ <optional> array $sites = Array ]"],"min":0,"max":3,"return":"array","signature":"admin_collect([array $params,[array $query,[array $sites]]])"}"#;
        let want = "\
parameters:
  - 'Parameter #0 [ <optional> array or NULL $params = Array ]'
  - 'Parameter #1 [ <optional> array or NULL $query = NULL ]'
  - 'Parameter #2 [ <optional> array $sites = Array ]'
min: 0
max: 3
return: array
signature: 'admin_collect([array $params,[array $query,[array $sites]]])'
";
        assert_eq!(y(record, INLINE), want);
    }

    #[test]
    fn block_and_flow() {
        assert_eq!(y(r#"{"foo":"bar"}"#, 2), "foo: bar\n");
        assert_eq!(y(r#"{"1":"0.04","5":"0.01","15":"0.00"}"#, 2), "1: '0.04'\n5: '0.01'\n15: '0.00'\n");
        assert_eq!(y(r#"["a","b"]"#, 2), "- a\n- b\n");
        let nested = r#"{"a":{"b":{"c":[1,2]}},"l":[[1,2],{"k":"v"}],"e":[],"s":"x"}"#;
        assert_eq!(y(nested, 0), "{ a: { b: { c: [1, 2] } }, l: [[1, 2], { k: v }], e: {  }, s: x }");
        assert_eq!(y(nested, 1), "a: { b: { c: [1, 2] } }\nl: [[1, 2], { k: v }]\ne: {  }\ns: x\n");
        assert_eq!(y(nested, 2), "a:\n  b: { c: [1, 2] }\nl:\n  - [1, 2]\n  - { k: v }\ne: {  }\ns: x\n");
        assert_eq!(
            y(nested, 4),
            "a:\n  b:\n    c:\n      - 1\n      - 2\nl:\n  -\n    - 1\n    - 2\n  -\n    k: v\ne: {  }\ns: x\n"
        );
        // nothing to fold: scalars and empty arrays have no line of their own
        assert_eq!(y("[]", 2), "{  }");
        assert_eq!(y("{}", 2), "{  }");
        assert_eq!(y("\"admin\"", 2), "admin");
        assert_eq!(y("null", 2), "null");
        assert_eq!(y("true", 2), "true");
        assert_eq!(y("12", 2), "12");
        assert_eq!(y("1.5", 2), "1.5");
        assert_eq!(y("1e25", 2), "1.0E+25");
        // keys: a list that does not start at 0 is a map
        assert_eq!(y(r#"{"1":"a","2":"b"}"#, 2), "1: a\n2: b\n");
        assert_eq!(y(r#"{"0":"a","1":"b"}"#, 2), "- a\n- b\n");
        assert_eq!(y(r#"{"a b":1,"true":2,"":3,"01":4}"#, 2), "'a b': 1\n'true': 2\n'': 3\n'01': 4\n");
    }

    #[test]
    fn strings() {
        let s = |text: &str| String::from_utf8(scalar(text.as_bytes())).unwrap();
        for plain in ["bar", "/var/www/html", "user@example.com", "a-b", "a.b", "x=1", "h\u{e9}llo", "1.2.3", "v1", "a(b)", "$x", "a\\b", "a|b", "a~b", "tilde~"] {
            assert_eq!(s(plain), plain);
        }
        assert_eq!(s(""), "''");
        // would read back as something else
        for word in ["null", "Null", "~", "true", "FALSE", "y", "N", "yes", "no", "on", "Off", ".inf", ".NaN", "..."] {
            assert_eq!(s(word), format!("'{}'", word));
        }
        for number in ["12", "-7", "+3", "1.50", ".5", "5.", "1e3", "0", " 5", "5 ", "1_000", "0x1A", "0o17", "-0o17", "1_0.0_1"] {
            assert_eq!(s(number), format!("'{}'", number), "{}", number);
        }
        for date in ["2001-12-14", "2001-1-1", "2001-12-14t21:59:43.10-05:00", "2001-12-14 21:59:43.10 -5", "2001-12-14T21:59:43Z"] {
            assert_eq!(s(date), format!("'{}'", date), "{}", date);
        }
        for plain in ["2001-12", "2001-12-14x", "0x", "0o8", "1__a", "e5", "12:30"] {
            assert_eq!(s(plain).trim_matches('\''), plain.trim_matches('\''));
        }
        assert_eq!(s("2001-12"), "2001-12");
        assert_eq!(s("0o8"), "0o8");
        assert_eq!(s("--5"), "'--5'"); // a leading dash
        // a character that means something to YAML
        for special in ["a b", "a: b", "a:b", "{a}", "[a]", "a,b", "a&b", "*a", "a#b", "a?", "-a", "?a", "|a", ">a", "<a", "=a", "!a", "%a", "@a", "`a", "say \"hi\"", "a\u{3000}b"] {
            assert_eq!(s(special), format!("'{}'", special), "{}", special);
        }
        // quotes: doubled, unless escaping is shorter
        assert_eq!(s("it's \"x\""), "'it''s \"x\"'");
        assert_eq!(s("it's"), "\"it's\"");
        assert_eq!(s("''''"), "\"''''\"");
        // control characters and the like need escapes
        assert_eq!(s("multi\nline"), "\"multi\\nline\"");
        assert_eq!(s("tab\there \"q\" \\"), "\"tab\\there \\\"q\\\" \\\\\"");
        assert_eq!(s("\0\u{7}\u{8}\u{b}\u{c}\r\u{1b}\u{7f}"), "\"\\0\\a\\b\\v\\f\\r\\e\\x7f\"");
        assert_eq!(s("a\u{85}b\u{a0}c\u{2028}d\u{2029}"), "\"a\\Nb\\_c\\Ld\\P\"");
        // not text at all
        assert_eq!(s("a\u{1}b"), "!!binary YQFi");
        assert_eq!(String::from_utf8(scalar(b"\xff\xfe")).unwrap(), "!!binary //4=");
        assert_eq!(String::from_utf8(base64(b"any carnal pleas")).unwrap(), "YW55IGNhcm5hbCBwbGVhcw==");
    }
}
