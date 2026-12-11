//! Minimal dependency-free JSON reader and writer for panel replies and requests.
//!
//! Objects keep insertion order (PHP arrays are ordered and the order of
//! `parameters` matters to us).

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    /// Integers and floats are kept apart, as PHP's json_decode does: the
    /// difference shows in output (`1` vs `1.0E+25`) and in argument types.
    Int(i64),
    Float(f64),
    Str(String),
    Arr(Vec<Value>),
    Obj(Vec<(String, Value)>),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Strings, numbers and booleans rendered as text; `None` for the rest.
    pub fn scalar(&self) -> Option<String> {
        match self {
            Value::Str(s) => Some(s.clone()),
            Value::Int(n) => Some(n.to_string()),
            Value::Float(n) => Some(php_float(*n, Some(14), 'E')),
            Value::Bool(b) => Some(b.to_string()),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Int(n) => Some(*n),
            Value::Float(n) if n.fract() == 0.0 && n.abs() < 9e15 => Some(*n as i64),
            Value::Str(s) => s.trim().parse().ok(),
            _ => None,
        }
    }

    pub fn as_u32(&self) -> Option<u32> {
        self.as_i64().and_then(|n| u32::try_from(n).ok())
    }

    /// PHP's notion of an empty value (`empty()`).
    pub fn is_empty(&self) -> bool {
        match self {
            Value::Null => true,
            Value::Bool(b) => !b,
            Value::Int(n) => *n == 0,
            Value::Float(n) => *n == 0.0,
            Value::Str(s) => s.is_empty() || s == "0",
            Value::Arr(a) => a.is_empty(),
            Value::Obj(o) => o.is_empty(),
        }
    }
}

/// Format a float the way PHP does (`php_gcvt`): `precision` significant
/// digits, or the shortest string that round-trips when `None`; exponent
/// notation outside 1e-4 .. 1e(precision), written `1.0E+25`.
///
/// `Some(14)` with `'E'` is what `echo`/`print_r` produce, `None` with `'e'`
/// what `json_encode` produces.
pub fn php_float(x: f64, precision: Option<usize>, exp_char: char) -> String {
    if x.is_nan() {
        return "NAN".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "INF".into() } else { "-INF".into() };
    }
    let ndigit = precision.unwrap_or(17).max(1);
    // Scientific form gives the digits and the decimal exponent directly.
    let sci = match precision {
        Some(p) => format!("{:.*e}", p.max(1) - 1, x.abs()),
        None => format!("{:e}", x.abs()),
    };
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let mut digits: String = mantissa.chars().filter(|c| c.is_ascii_digit()).collect();
    while digits.len() > 1 && digits.ends_with('0') {
        digits.pop();
    }
    // value = 0.DIGITS * 10^decpt
    let mut decpt: i32 = exp.parse::<i32>().unwrap_or(0) + 1;
    if digits == "0" {
        decpt = 1;
    }
    let mut out = String::new();
    if x.is_sign_negative() {
        out.push('-');
    }
    let exponential = if decpt < 0 { decpt < -3 } else { decpt > ndigit as i32 };
    if exponential {
        let e = decpt - 1;
        out.push_str(&digits[..1]);
        out.push('.');
        out.push_str(if digits.len() > 1 { &digits[1..] } else { "0" });
        out.push(exp_char);
        out.push(if e < 0 { '-' } else { '+' });
        out.push_str(&e.abs().to_string());
    } else if decpt < 0 {
        out.push_str("0.");
        for _ in 0..(-decpt) {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        let d = decpt as usize;
        for i in 0..d {
            out.push(digits.as_bytes().get(i).map(|b| *b as char).unwrap_or('0'));
        }
        if digits.len() > d {
            if d == 0 {
                out.push('0');
            }
            out.push('.');
            out.push_str(&digits[d..]);
        }
    }
    out
}

/// Encode like PHP's `json_encode` with default flags: `/` and non-ASCII
/// escaped, floats without a forced fraction.  Byte-compatible output keeps
/// `--format=json` identical to Beacon's.
pub fn encode(v: &Value) -> String {
    let mut out = String::new();
    encode_into(v, &mut out);
    out
}

pub fn encode_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '/' => out.push_str("\\/"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if c.is_ascii() => out.push(c),
            c => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{:04x}", unit));
                }
            }
        }
    }
    out.push('"');
}

fn encode_into(v: &Value, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(n) => out.push_str(&n.to_string()),
        Value::Float(n) if n.is_finite() => out.push_str(&php_float(*n, None, 'e')),
        Value::Float(_) => out.push('0'), // json_encode's partial output for INF/NAN
        Value::Str(s) => encode_str(s, out),
        Value::Arr(items) => {
            out.push('[');
            for (i, it) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                encode_into(it, out);
            }
            out.push(']');
        }
        Value::Obj(pairs) => {
            out.push('{');
            for (i, (k, val)) in pairs.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                encode_str(k, out);
                out.push(':');
                encode_into(val, out);
            }
            out.push('}');
        }
    }
}

const MAX_DEPTH: usize = 128;

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }

    fn lit(&mut self, word: &str, v: Value) -> Result<Value, String> {
        if self.b[self.i..].starts_with(word.as_bytes()) {
            self.i += word.len();
            Ok(v)
        } else {
            Err(format!("unexpected token at byte {}", self.i))
        }
    }

    fn value(&mut self) -> Result<Value, String> {
        self.ws();
        let c = *self.b.get(self.i).ok_or("unexpected end of input")?;
        match c {
            b'n' => self.lit("null", Value::Null),
            b't' => self.lit("true", Value::Bool(true)),
            b'f' => self.lit("false", Value::Bool(false)),
            b'"' => self.string().map(Value::Str),
            b'[' => self.array(),
            b'{' => self.object(),
            b'-' | b'0'..=b'9' => self.number(),
            _ => Err(format!("unexpected byte {:?} at {}", c as char, self.i)),
        }
    }

    fn number(&mut self) -> Result<Value, String> {
        let start = self.i;
        while self.i < self.b.len()
            && matches!(self.b[self.i], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
        {
            self.i += 1;
        }
        let text = std::str::from_utf8(&self.b[start..self.i]).unwrap_or("");
        if !text.contains(['.', 'e', 'E']) {
            if let Ok(n) = text.parse::<i64>() {
                return Ok(Value::Int(n));
            }
        }
        // Fractions, exponents, and integers too large for 64 bits.
        text.parse::<f64>().map(Value::Float).map_err(|_| format!("bad number at byte {}", start))
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let end = self.i + 4;
        let s = self.b.get(self.i..end).ok_or("truncated \\u escape")?;
        let s = std::str::from_utf8(s).map_err(|_| "bad \\u escape")?;
        let n = u32::from_str_radix(s, 16).map_err(|_| "bad \\u escape")?;
        self.i = end;
        Ok(n)
    }

    fn string(&mut self) -> Result<String, String> {
        self.i += 1; // opening quote
        let mut out: Vec<u8> = Vec::new();
        loop {
            let c = *self.b.get(self.i).ok_or("unterminated string")?;
            self.i += 1;
            match c {
                b'"' => break,
                b'\\' => {
                    let e = *self.b.get(self.i).ok_or("unterminated escape")?;
                    self.i += 1;
                    match e {
                        b'n' => out.push(b'\n'),
                        b't' => out.push(b'\t'),
                        b'r' => out.push(b'\r'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'u' => {
                            let mut cp = self.hex4()?;
                            if (0xD800..0xDC00).contains(&cp)
                                && self.b.get(self.i) == Some(&b'\\')
                                && self.b.get(self.i + 1) == Some(&b'u')
                            {
                                self.i += 2;
                                let lo = self.hex4()?;
                                if (0xDC00..0xE000).contains(&lo) {
                                    cp = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                                } else {
                                    cp = 0xFFFD;
                                }
                            }
                            let ch = char::from_u32(cp).unwrap_or('\u{FFFD}');
                            let mut buf = [0u8; 4];
                            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        other => out.push(other), // covers \" \\ \/
                    }
                }
                _ => out.push(c),
            }
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    fn enter(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err("nesting too deep".into());
        }
        Ok(())
    }

    fn array(&mut self) -> Result<Value, String> {
        self.enter()?;
        self.i += 1;
        let mut items = Vec::new();
        self.ws();
        if self.b.get(self.i) == Some(&b']') {
            self.i += 1;
            self.depth -= 1;
            return Ok(Value::Arr(items));
        }
        loop {
            items.push(self.value()?);
            self.ws();
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    break;
                }
                _ => return Err(format!("expected , or ] at byte {}", self.i)),
            }
        }
        self.depth -= 1;
        Ok(Value::Arr(items))
    }

    fn object(&mut self) -> Result<Value, String> {
        self.enter()?;
        self.i += 1;
        let mut pairs = Vec::new();
        self.ws();
        if self.b.get(self.i) == Some(&b'}') {
            self.i += 1;
            self.depth -= 1;
            return Ok(Value::Obj(pairs));
        }
        loop {
            self.ws();
            if self.b.get(self.i) != Some(&b'"') {
                return Err(format!("expected object key at byte {}", self.i));
            }
            let key = self.string()?;
            self.ws();
            if self.b.get(self.i) != Some(&b':') {
                return Err(format!("expected : at byte {}", self.i));
            }
            self.i += 1;
            let v = self.value()?;
            pairs.push((key, v));
            self.ws();
            match self.b.get(self.i) {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    break;
                }
                _ => return Err(format!("expected , or }} at byte {}", self.i)),
            }
        }
        self.depth -= 1;
        Ok(Value::Obj(pairs))
    }
}

/// Strict parse of a complete document.
pub fn parse(s: &str) -> Result<Value, String> {
    let mut p = Parser { b: s.as_bytes(), i: 0, depth: 0 };
    let v = p.value()?;
    p.ws();
    if p.i != p.b.len() {
        return Err(format!("trailing data at byte {}", p.i));
    }
    Ok(v)
}

/// Parse a document that may be surrounded by noise (PHP notices, debug
/// banners).  Tries the whole text first, then every line that starts with
/// `{` or `[`, accepting the first container that parses.
pub fn parse_lenient(s: &str) -> Option<Value> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(v) = parse(t) {
        return Some(v);
    }
    let mut offset = 0usize;
    let mut tries = 0;
    for line in s.split_inclusive('\n') {
        let lead = line.len() - line.trim_start().len();
        let first = line.as_bytes().get(lead).copied();
        if matches!(first, Some(b'{') | Some(b'[')) {
            let mut p = Parser { b: s.as_bytes(), i: offset + lead, depth: 0 };
            if let Ok(v) = p.value() {
                return Some(v);
            }
            tries += 1;
            if tries > 64 {
                break;
            }
        }
        offset += line.len();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalars_and_containers() {
        let v = parse(r#"{"a":[1,2.5,"x",true,null],"b":{"c":"d"}}"#).unwrap();
        assert_eq!(v.get("b").unwrap().get("c").unwrap().as_str(), Some("d"));
        match v.get("a").unwrap() {
            Value::Arr(a) => {
                assert_eq!(a.len(), 5);
                assert_eq!(a[0].scalar().as_deref(), Some("1"));
                assert_eq!(a[1].scalar().as_deref(), Some("2.5"));
            }
            _ => panic!(),
        }
    }

    #[test]
    fn escapes() {
        let v = parse(r#""a\n\"b\" é 😀 \/""#).unwrap();
        assert_eq!(v.as_str(), Some("a\n\"b\" é 😀 /"));
    }

    #[test]
    fn order_is_kept() {
        let v = parse(r#"{"z":1,"a":2,"m":3}"#).unwrap();
        match v {
            Value::Obj(p) => {
                let keys: Vec<&str> = p.iter().map(|(k, _)| k.as_str()).collect();
                assert_eq!(keys, ["z", "a", "m"]);
            }
            _ => panic!(),
        }
    }

    #[test]
    fn lenient_skips_noise() {
        let s = "PHP Notice: something\nDEBUG : x\n[\"a_b\", \"c_d\"]\ntrailer\n";
        assert_eq!(
            parse_lenient(s),
            Some(Value::Arr(vec![Value::Str("a_b".into()), Value::Str("c_d".into())]))
        );
        assert_eq!(parse_lenient("ERROR: nope"), None);
    }

    #[test]
    fn numbers_keep_their_kind() {
        assert_eq!(parse("25").unwrap(), Value::Int(25));
        assert_eq!(parse("-3").unwrap(), Value::Int(-3));
        assert_eq!(parse("1.0").unwrap(), Value::Float(1.0));
        assert_eq!(parse("1e3").unwrap(), Value::Float(1000.0));
        assert_eq!(parse("99999999999999999999").unwrap(), Value::Float(1e20));
        assert_eq!(parse("\"7\"").unwrap().as_u32(), Some(7));
        assert_eq!(Value::Int(-1).as_u32(), None);
    }

    #[test]
    fn php_float_formatting() {
        // echo / print_r
        let p = |x: f64| php_float(x, Some(14), 'E');
        assert_eq!(p(1.0), "1");
        assert_eq!(p(0.1 + 0.2), "0.3");
        assert_eq!(p(1.5), "1.5");
        assert_eq!(p(-2.25), "-2.25");
        assert_eq!(p(1e13), "10000000000000");
        assert_eq!(p(1e14), "1.0E+14");
        assert_eq!(p(1e25), "1.0E+25");
        assert_eq!(p(0.0001), "0.0001");
        assert_eq!(p(0.00001), "1.0E-5");
        assert_eq!(p(123456789012345678.0), "1.2345678901235E+17");
        assert_eq!(p(0.0), "0");
        assert_eq!(p(-0.0), "-0");
        // json_encode
        let j = |x: f64| php_float(x, None, 'e');
        assert_eq!(j(1.0), "1");
        assert_eq!(j(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(j(1e15), "1000000000000000");
        assert_eq!(j(1e17), "1.0e+17");
        assert_eq!(j(1e25), "1.0e+25");
        assert_eq!(j(0.00001), "1.0e-5");
        assert_eq!(j(0.5), "0.5");
    }

    #[test]
    fn encodes_like_php() {
        let v = parse(r#"{"a":[1,2.5,"x/y",true,null],"é":"q\"\n","1":{}}"#).unwrap();
        assert_eq!(encode(&v), r#"{"a":[1,2.5,"x\/y",true,null],"\u00e9":"q\"\n","1":{}}"#);
        assert_eq!(encode(&Value::Str("😀\u{1}".into())), r#""\ud83d\ude00\u0001""#);
        assert_eq!(encode(&Value::Arr(vec![])), "[]");
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse("{\"a\":}").is_err());
        assert!(parse("[1,2").is_err());
        assert!(parse("[1] x").is_err());
    }
}
