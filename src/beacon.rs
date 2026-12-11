//! Beacon's command-line conventions: how `exec` arguments become values and
//! how results are printed.
//!
//! Ported from apisnetworks/beacon (`Commands/EvalCommand.php::parseArgs`,
//! `Formatter/{Php,Json,Bash}.php`).  The aim is identical behaviour, quirks
//! included, so a script written for `beacon exec` gets the same request and
//! the same bytes back; `tests/parity.sh` compares this module with the PHP
//! original input by input.

use crate::json::{self, Value};
use std::collections::VecDeque;

/// Recursion bound for `[[[[...`; PHP has none and would exhaust its stack.
const MAX_DEPTH: usize = 256;

// ---------------------------------------------------------------------------
// Values as PHP sees them
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum PKey {
    Int(i64),
    Str(Vec<u8>),
}

/// An ordered PHP array with PHP's rules for appending.
#[derive(Clone, Debug, Default)]
pub struct PArr {
    pub items: Vec<(PKey, PVal)>,
    next_free: Option<i64>,
}

/// As `===` on PHP arrays: same keys, values and order.
impl PartialEq for PArr {
    fn eq(&self, other: &PArr) -> bool {
        self.items == other.items
    }
}

impl PArr {
    pub(crate) fn set(&mut self, key: PKey, val: PVal) {
        if let PKey::Int(k) = key {
            if !self.next_free.is_some_and(|n| k < n) {
                self.next_free = Some(k.saturating_add(1));
            }
        }
        match self.items.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = val,
            None => self.items.push((key, val)),
        }
    }

    pub(crate) fn push(&mut self, val: PVal) {
        let k = self.next_free.unwrap_or(0);
        self.next_free = Some(k.saturating_add(1));
        self.items.push((PKey::Int(k), val));
    }

    /// PHP's `array_is_list`: keys are exactly 0..n-1 in order.
    pub(crate) fn is_list(&self) -> bool {
        self.items.iter().enumerate().all(|(i, (k, _))| *k == PKey::Int(i as i64))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PVal {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(Vec<u8>),
    Arr(PArr),
    /// The placeholder the parser stores under a key until its value is
    /// known.  It survives only for keys PHP considers false (`0`, `''`),
    /// and encodes as `{}` like the `SplStack` it stands for.
    Stack,
}

/// PHP string conversion, as used by `.=` and `echo`.
pub(crate) fn to_bytes(v: &PVal) -> Vec<u8> {
    match v {
        PVal::Null | PVal::Bool(false) | PVal::Stack => Vec::new(),
        PVal::Bool(true) => b"1".to_vec(),
        PVal::Int(n) => n.to_string().into_bytes(),
        PVal::Float(x) => json::php_float(*x, Some(14), 'E').into_bytes(),
        PVal::Str(s) => s.clone(),
        PVal::Arr(_) => b"Array".to_vec(),
    }
}

/// The parser's `$key`: an int or a (left-trimmed) string.
#[derive(Clone, Debug, PartialEq)]
enum KeyVal {
    Int(i64),
    Str(Vec<u8>),
}

impl KeyVal {
    /// PHP truthiness: `0`, `''` and `'0'` are false.
    fn truthy(&self) -> bool {
        match self {
            KeyVal::Int(n) => *n != 0,
            KeyVal::Str(s) => !(s.is_empty() || s == b"0"),
        }
    }

    /// Array-key normalisation: a canonical decimal string is an int key.
    fn to_key(&self) -> PKey {
        match self {
            KeyVal::Int(n) => PKey::Int(*n),
            KeyVal::Str(s) => {
                let canonical = std::str::from_utf8(s)
                    .ok()
                    .and_then(|t| t.parse::<i64>().ok().filter(|n| n.to_string() == t));
                match canonical {
                    Some(n) => PKey::Int(n),
                    None => PKey::Str(s.clone()),
                }
            }
        }
    }
}

/// The array key PHP makes of a string: `'5'` is the integer 5.
pub(crate) fn string_key(s: &[u8]) -> PKey {
    KeyVal::Str(s.to_vec()).to_key()
}

// ---------------------------------------------------------------------------
// Argument parser
// ---------------------------------------------------------------------------

enum El {
    Bytes(Vec<u8>),
    Val(PVal),
}

/// PHP 8 `is_numeric`: optional surrounding whitespace and sign, digits
/// with an optional point, optional exponent.
pub(crate) fn is_numeric(s: &[u8]) -> bool {
    let ws = |b: &u8| matches!(*b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
    let start = s.iter().position(|b| !ws(b)).unwrap_or(s.len());
    let end = s.iter().rposition(|b| !ws(b)).map(|i| i + 1).unwrap_or(start);
    let t = &s[start..end];
    let mut i = 0;
    if matches!(t.first(), Some(b'+') | Some(b'-')) {
        i += 1;
    }
    let digits = |i: &mut usize| {
        let from = *i;
        while *i < t.len() && t[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - from
    };
    let int_digits = digits(&mut i);
    let mut frac_digits = 0;
    if t.get(i) == Some(&b'.') {
        i += 1;
        frac_digits = digits(&mut i);
    }
    if int_digits + frac_digits == 0 {
        return false;
    }
    if matches!(t.get(i), Some(b'e') | Some(b'E')) {
        let mut j = i + 1;
        if matches!(t.get(j), Some(b'+') | Some(b'-')) {
            j += 1;
        }
        if digits(&mut j) == 0 {
            return false; // "1e" is not numeric
        }
        i = j;
    }
    i == t.len()
}

/// What `merge()` makes of the collected text.
fn classify(s: Vec<u8>) -> PVal {
    if let (Some(&first), Some(&last)) = (s.first(), s.last()) {
        if (first == b'\'' || first == b'"') && last == first {
            // quoted: a string literal, whatever it looks like
            return PVal::Str(if s.len() >= 2 { s[1..s.len() - 1].to_vec() } else { Vec::new() });
        }
    }
    if s == b"null" || s == b"None" {
        return PVal::Null;
    }
    if is_numeric(&s) {
        let text = String::from_utf8_lossy(&s);
        let text = text.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}'));
        if s.contains(&b'.') {
            return PVal::Float(text.parse::<f64>().unwrap_or(0.0));
        }
        // (int)"...": exact when it fits, otherwise via float, saturating.
        return PVal::Int(match text.parse::<i64>() {
            Ok(n) => n,
            Err(_) => text.parse::<f64>().unwrap_or(0.0) as i64,
        });
    }
    let lower = s.to_ascii_lowercase();
    if lower == b"false" {
        return PVal::Bool(false);
    }
    if lower == b"true" {
        return PVal::Bool(true);
    }
    PVal::Str(s)
}

/// Collapse a stack of pieces into one value.  An array among the pieces
/// wins outright and whatever surrounds it is dropped.
fn merge(stack: &mut VecDeque<El>) -> PVal {
    if stack.is_empty() {
        return PVal::Str(Vec::new());
    }
    let mut s = Vec::new();
    while let Some(el) = stack.pop_front() {
        match el {
            El::Val(PVal::Arr(a)) => return PVal::Arr(a),
            El::Val(v) => s.extend(to_bytes(&v)),
            El::Bytes(b) => s.extend(b),
        }
    }
    classify(s)
}

/// PHP's internal array pointer over the argument's bytes; shared by the
/// recursive calls, which is how a nested `[...]` consumes its input.
struct Cursor<'a> {
    b: &'a [u8],
    pos: usize,
}

impl Cursor<'_> {
    fn cur(&self) -> Option<u8> {
        self.b.get(self.pos).copied()
    }
    fn next(&mut self) {
        if self.pos < self.b.len() {
            self.pos += 1;
        }
    }
}

fn parse(c: &mut Cursor, inlist: u32, depth: usize) -> PVal {
    let mut cmdargs = PArr::default();
    let mut stack: VecDeque<El> = VecDeque::new();
    let mut key: Option<KeyVal> = None;
    let mut inquotes: Option<u8> = None;
    let mut value_expected = false;
    let mut last: Vec<u8> = Vec::new();

    while let Some(ch) = c.cur() {
        let mut arg = vec![ch];
        // false: the character was consumed by its case (PHP's `continue 2`)
        let mut push = true;

        if let Some(q) = inquotes {
            // Quoted text is kept verbatim; a backslash does not protect the
            // closing quote (the original's check for one can never hold).
            stack.push_back(El::Bytes(arg.clone()));
            if q == ch {
                inquotes = None;
            }
            push = false;
        } else {
            match ch {
                b'"' | b'\'' => {
                    stack.push_back(El::Bytes(arg.clone()));
                    inquotes = Some(ch);
                    push = false;
                }
                b' ' => {
                    // spaces only survive at the top level
                    if value_expected || inlist > 0 {
                        push = false;
                    }
                }
                b'[' => {
                    // opens a list only at the start or after ' ', ',' or ':'
                    let literal = !last.is_empty() && !b" ,:".contains(&last[0]);
                    if !literal && depth < MAX_DEPTH {
                        c.next();
                        let v = parse(c, inlist + 1, depth + 1);
                        stack.push_back(El::Val(v));
                        push = false;
                    }
                }
                b']' if inlist > 0 => {
                    if stack.is_empty() {
                        // also what `[a,]` yields: earlier items are dropped
                        return PVal::Arr(PArr::default());
                    }
                    let merged = merge(&mut stack);
                    match key.as_ref().filter(|k| k.truthy()) {
                        Some(k) => cmdargs.set(k.to_key(), merged),
                        None => cmdargs.push(merged),
                    }
                    // the caller steps over the ']'
                    return PVal::Arr(cmdargs);
                }
                b'\\' => {
                    c.next();
                    stack.push_back(match c.cur() {
                        Some(n) => El::Bytes(vec![n]),
                        None => El::Val(PVal::Bool(false)),
                    });
                    push = false;
                }
                b':' if inlist > 0 => {
                    // Look ahead: a second ':' before the next ',' or bracket
                    // means this is text ("12:30:00", "http://..."), not a key.
                    let n = c.b.len();
                    let mut i = c.pos + 1;
                    let mut subquotes: Option<u8> = None;
                    let mut literal = false;
                    'peek: while i < n {
                        let ci = c.b[i];
                        if ci == b',' || ((ci == b']' || ci == b'[') && c.b[i - 1] != b'\\') {
                            break;
                        }
                        if ci == b'"' || ci == b'\'' {
                            subquotes = if subquotes == Some(ci) { None } else { Some(ci) };
                        }
                        if ci == b':' && subquotes.is_none() {
                            // swallow everything up to the closing bracket
                            loop {
                                c.next();
                                match c.cur() {
                                    None => break,
                                    Some(b']') => {
                                        c.pos -= 1;
                                        literal = true;
                                        break 'peek;
                                    }
                                    Some(x) => arg.push(x),
                                }
                            }
                        }
                        i += 1;
                    }
                    if !literal {
                        let k = match merge(&mut stack) {
                            PVal::Int(n) => KeyVal::Int(n),
                            other => {
                                let b = to_bytes(&other);
                                let skip = b
                                    .iter()
                                    .position(|c| !matches!(*c, b' ' | b'\n' | b'\r' | b'\t' | 0x0b | 0))
                                    .unwrap_or(b.len());
                                KeyVal::Str(b[skip..].to_vec())
                            }
                        };
                        stack = VecDeque::new();
                        value_expected = true;
                        cmdargs.set(k.to_key(), PVal::Stack);
                        key = Some(k);
                        push = false;
                    }
                }
                b',' if inlist > 0 => {
                    let merged = merge(&mut stack);
                    if key.as_ref().is_some_and(|k| k.truthy()) {
                        let k = key.take().expect("checked above");
                        cmdargs.set(k.to_key(), merged);
                        value_expected = false;
                    } else {
                        cmdargs.push(merged);
                    }
                    stack = VecDeque::new();
                    push = false;
                }
                _ => {}
            }
        }

        if push {
            stack.push_back(El::Bytes(arg.clone()));
        }
        last = arg;
        c.next();
    }
    merge(&mut stack)
}

/// Parse one command-line argument the way `beacon exec` does:
/// `null`, `true`, `12`, `1.5`, `'[a,b]'`, `'[k:v,n:[1,2]]'`, `"'literal'"`.
pub fn parse_arg(arg: &[u8]) -> PVal {
    parse(&mut Cursor { b: arg, pos: 0 }, 0, 0)
}

impl PVal {
    /// The JSON the PHP client would send for this value (`json_encode`).
    pub fn to_json(&self) -> Result<Value, String> {
        let text = |b: &[u8]| {
            String::from_utf8(b.to_vec()).map_err(|_| "Malformed UTF-8 characters, possibly incorrectly encoded".to_string())
        };
        Ok(match self {
            PVal::Null => Value::Null,
            PVal::Bool(b) => Value::Bool(*b),
            PVal::Int(n) => Value::Int(*n),
            PVal::Float(x) if x.is_finite() => Value::Float(*x),
            PVal::Float(_) => return Err("Inf and NaN cannot be JSON encoded".into()),
            PVal::Str(s) => Value::Str(text(s)?),
            PVal::Stack => Value::Obj(Vec::new()),
            PVal::Arr(a) if a.is_list() => {
                Value::Arr(a.items.iter().map(|(_, v)| v.to_json()).collect::<Result<_, _>>()?)
            }
            PVal::Arr(a) => {
                let mut pairs = Vec::with_capacity(a.items.len());
                for (k, v) in &a.items {
                    let key = match k {
                        PKey::Int(n) => n.to_string(),
                        PKey::Str(s) => text(s)?,
                    };
                    pairs.push((key, v.to_json()?));
                }
                Value::Obj(pairs)
            }
        })
    }
}

/// Command-line argument straight to request JSON.
pub fn arg_to_json(arg: &[u8]) -> Result<Value, String> {
    parse_arg(arg).to_json()
}

impl PVal {
    /// A decoded JSON value as the PHP array `json_decode(.., true)` gives.
    pub fn from_json(v: &Value) -> PVal {
        match v {
            Value::Null => PVal::Null,
            Value::Bool(b) => PVal::Bool(*b),
            Value::Int(n) => PVal::Int(*n),
            Value::Float(x) => PVal::Float(*x),
            Value::Str(s) => PVal::Str(s.as_bytes().to_vec()),
            Value::Arr(items) => {
                let mut a = PArr::default();
                for it in items {
                    a.push(PVal::from_json(it));
                }
                PVal::Arr(a)
            }
            Value::Obj(pairs) => {
                let mut a = PArr::default();
                for (k, x) in pairs {
                    a.set(KeyVal::Str(k.as_bytes().to_vec()).to_key(), PVal::from_json(x));
                }
                PVal::Arr(a)
            }
        }
    }

    /// JSON that keeps every type apart: a float always carries a fraction
    /// or an exponent (`7.0`), which PHP's `json_decode` reads back as a
    /// float.  For handing parsed values to a PHP test, not for requests.
    pub fn to_typed_json(&self) -> String {
        fn go(v: &PVal, out: &mut String) {
            let text = |b: &[u8], out: &mut String| json::encode_str(&String::from_utf8_lossy(b), out);
            match v {
                PVal::Null => out.push_str("null"),
                PVal::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
                PVal::Int(n) => out.push_str(&n.to_string()),
                PVal::Float(x) => {
                    let f = json::php_float(*x, None, 'e');
                    out.push_str(&f);
                    if !f.contains(['.', 'e', 'N', 'I']) {
                        out.push_str(".0");
                    }
                }
                PVal::Str(s) => text(s, out),
                PVal::Stack => out.push_str("{}"),
                PVal::Arr(a) => {
                    let list = a.is_list();
                    out.push(if list { '[' } else { '{' });
                    for (i, (k, x)) in a.items.iter().enumerate() {
                        if i > 0 {
                            out.push(',');
                        }
                        if !list {
                            match k {
                                PKey::Int(n) => json::encode_str(&n.to_string(), out),
                                PKey::Str(s) => text(s, out),
                            }
                            out.push(':');
                        }
                        go(x, out);
                    }
                    out.push(if list { ']' } else { '}' });
                }
            }
        }
        let mut out = String::new();
        go(self, &mut out);
        out
    }
}

// ---------------------------------------------------------------------------
// The reverse direction
// ---------------------------------------------------------------------------

/// Write a value as one command-line argument: a port of the panel's
/// `Opcenter\CliParser::collapse()`.
///
/// `['foo' => 'bar', ['baz' => 'qex'], true]` gives `[foo:bar,[baz:qex],true]`.
///
/// As in the original, text is written as it stands, with nothing quoted or
/// escaped, integer keys are not written, and null is `None`.  It is
/// therefore the parser's inverse for plain values only: `a,b`, `null` or
/// `a b` inside a list read back as something else.
pub fn collapse(v: &PVal) -> Vec<u8> {
    match v {
        PVal::Arr(a) => {
            let mut s = Vec::new();
            for (key, item) in &a.items {
                if let PKey::Str(k) = key {
                    s.extend_from_slice(k);
                    s.push(b':');
                }
                s.extend(collapse(item));
                s.push(b',');
            }
            // rtrim($str, ','): every trailing comma goes, so empty strings
            // at the end of a list go with them
            while s.last() == Some(&b',') {
                s.pop();
            }
            let mut out = Vec::with_capacity(s.len() + 2);
            out.push(b'[');
            out.extend(s);
            out.push(b']');
            out
        }
        PVal::Bool(true) => b"true".to_vec(),
        PVal::Bool(false) => b"false".to_vec(),
        PVal::Null => b"None".to_vec(),
        // (string)$args
        other => to_bytes(other),
    }
}

/// Write a value as a command-line argument that reads back as the same
/// value, or `None` when the grammar has no spelling for it.
///
/// `collapse` is tried first; text it would change the meaning of (`12`,
/// `true`, `a,b` as strings) is put in quotes.  A float without a fraction
/// may come back as an integer, which the API accepts in its place.
pub fn to_cli(v: &PVal) -> Option<Vec<u8>> {
    let same = |text: &[u8]| {
        let back = parse_arg(text);
        back == *v || matches!((&back, v), (PVal::Int(n), PVal::Float(x)) if *n as f64 == *x)
    };
    let plain = collapse(v);
    if same(&plain) {
        return Some(plain);
    }
    if let PVal::Str(s) = v {
        for quote in *b"'\"" {
            if s.contains(&quote) || s.contains(&b'\\') {
                continue;
            }
            let mut quoted = Vec::with_capacity(s.len() + 2);
            quoted.push(quote);
            quoted.extend_from_slice(s);
            quoted.push(quote);
            if same(&quoted) {
                return Some(quoted);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Output formats
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Php,
    Json,
    Bash,
}

impl Format {
    pub fn from_name(s: &str) -> Option<Format> {
        match s.to_ascii_lowercase().as_str() {
            "php" => Some(Format::Php),
            "json" => Some(Format::Json),
            "bash" => Some(Format::Bash),
            _ => None,
        }
    }
}

fn is_scalar(v: &Value) -> bool {
    matches!(v, Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Str(_))
}

/// PHP `print`/string conversion of a decoded JSON scalar.
fn print(v: &Value) -> String {
    match v {
        Value::Bool(true) => "1".into(),
        Value::Int(n) => n.to_string(),
        Value::Float(x) => json::php_float(*x, Some(14), 'E'),
        Value::Str(s) => s.clone(),
        _ => String::new(),
    }
}

/// Key/value pairs of a list or object, as the PHP array it decodes to.
fn entries(v: &Value) -> Vec<(String, &Value)> {
    match v {
        Value::Arr(items) => items.iter().enumerate().map(|(i, x)| (i.to_string(), x)).collect(),
        Value::Obj(pairs) => {
            // json_decode(..., true): a repeated key keeps its first position and last value
            let mut out: Vec<(String, &Value)> = Vec::with_capacity(pairs.len());
            for (k, x) in pairs {
                match out.iter_mut().find(|(ok, _)| ok == k) {
                    Some(slot) => slot.1 = x,
                    None => out.push((k.clone(), x)),
                }
            }
            out
        }
        _ => Vec::new(),
    }
}

fn print_r(v: &Value, indent: usize, out: &mut String) {
    if !matches!(v, Value::Arr(_) | Value::Obj(_)) {
        out.push_str(&print(v));
        return;
    }
    let pad = " ".repeat(indent);
    out.push_str("Array\n");
    out.push_str(&pad);
    out.push_str("(\n");
    for (k, x) in entries(v) {
        out.push_str(&pad);
        out.push_str("    [");
        out.push_str(&k);
        out.push_str("] => ");
        print_r(x, indent + 8, out);
        out.push('\n');
    }
    out.push_str(&pad);
    out.push_str(")\n");
}

/// PHP `escapeshellarg`.
fn shell_arg(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        if c == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(c);
        }
    }
    out.push('\'');
    out
}

/// A decoded reply as PHP holds it: every JSON object is an array, and an
/// array whose keys run 0..n-1 is a list again when re-encoded (so `{}`
/// prints as `[]`, which is what Beacon shows).
fn php_array(v: &Value) -> Value {
    match v {
        Value::Arr(items) => Value::Arr(items.iter().map(php_array).collect()),
        Value::Obj(_) => {
            let pairs = entries(v);
            if pairs.iter().enumerate().all(|(i, (k, _))| *k == i.to_string()) {
                Value::Arr(pairs.iter().map(|(_, x)| php_array(x)).collect())
            } else {
                Value::Obj(pairs.into_iter().map(|(k, x)| (k, php_array(x))).collect())
            }
        }
        other => other.clone(),
    }
}

fn bash(v: &Value, out: &mut String) {
    if matches!(v, Value::Null) {
        // Beacon's formatter fails on null (a TypeError under PHP 8, after
        // printing "("); an empty array is the usable reading.
        out.push_str("()");
        return;
    }
    if !matches!(v, Value::Arr(_) | Value::Obj(_)) {
        out.push_str(&print(v));
        return;
    }
    out.push('(');
    // As in Beacon: a nested array is written out on the spot, ahead of the
    // scalar pairs, and leaves an empty slot among them.
    let mut pairs = Vec::new();
    for (k, x) in entries(v) {
        if matches!(x, Value::Arr(_) | Value::Obj(_)) {
            bash(x, out);
            pairs.push(String::new());
        } else {
            pairs.push(format!("[{}]={}", shell_arg(&k), shell_arg(&print(x))));
        }
    }
    out.push_str(&pairs.join(" "));
    out.push(')');
}

/// Render a result exactly as Beacon's formatter of that name prints it.
pub fn render(v: &Value, format: Format) -> String {
    let mut out = String::new();
    match format {
        Format::Json => out = json::encode(&php_array(v)),
        Format::Php if is_scalar(v) => out = print(v),
        Format::Php => print_r(v, 0, &mut out),
        Format::Bash => bash(v, &mut out),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parse and encode, as the request would carry it.
    fn j(arg: &str) -> String {
        json::encode(&arg_to_json(arg.as_bytes()).unwrap())
    }

    #[test]
    fn scalars() {
        assert_eq!(j("hello"), r#""hello""#);
        assert_eq!(j("hello world"), r#""hello world""#);
        assert_eq!(j(""), r#""""#);
        assert_eq!(j("12"), "12");
        assert_eq!(j("-7"), "-7");
        assert_eq!(j("1.50"), "1.5");
        assert_eq!(j("1e3"), "1000");
        assert_eq!(j("99999999999999999999"), "9223372036854775807");
        assert_eq!(j("0x1A"), r#""0x1A""#);
        assert_eq!(j("null"), "null");
        assert_eq!(j("None"), "null");
        assert_eq!(j("NULL"), r#""NULL""#);
        assert_eq!(j("true"), "true");
        assert_eq!(j("FALSE"), "false");
        assert_eq!(j("/var/www/html"), r#""\/var\/www\/html""#);
        assert_eq!(j("a:b"), r#""a:b""#);
        assert_eq!(j("a,b"), r#""a,b""#);
    }

    #[test]
    fn quoting_makes_literals() {
        assert_eq!(j("'null'"), r#""null""#);
        assert_eq!(j("\"12\""), r#""12""#);
        assert_eq!(j("'[a,b]'"), r#""[a,b]""#);
        assert_eq!(j("''"), r#""""#);
        assert_eq!(j("'"), r#""""#);
        assert_eq!(j("a\\[b"), r#""a[b""#);
    }

    #[test]
    fn lists_and_hashes() {
        assert_eq!(j("[/tmp/a, /tmp/b]"), r#"["\/tmp\/a","\/tmp\/b"]"#);
        assert_eq!(j("[imap:1,smtp:1]"), r#"{"imap":1,"smtp":1}"#);
        assert_eq!(j("[]"), "[]");
        assert_eq!(j("[a]"), r#"["a"]"#);
        assert_eq!(j("[1,2,3]"), "[1,2,3]");
        assert_eq!(j("[a:[b:c],d:[1,2]]"), r#"{"a":{"b":"c"},"d":[1,2]}"#);
        assert_eq!(j("[[1,2],[3]]"), "[[1,2],[3]]");
        assert_eq!(j("[ssl:true,email:null,n:'5']"), r#"{"ssl":true,"email":null,"n":"5"}"#);
        assert_eq!(j("[5:a,b]"), r#"{"5":"a","6":"b"}"#);
        assert_eq!(j("[a b, c d]"), r#"["ab","cd"]"#);
        assert_eq!(j("['a b', \"c,d\"]"), r#"["a b","c,d"]"#);
        assert_eq!(j("[a\\,b,c]"), r#"["a,b","c"]"#);
    }

    #[test]
    fn colons_that_are_not_keys() {
        assert_eq!(j("[12:30:00]"), r#"["12:30:00"]"#);
        assert_eq!(j("[url:'http://x/y']"), r#"{"url":"http:\/\/x\/y"}"#);
        assert_eq!(j("[a:b:c,d]"), r#"["a:b:c,d"]"#);
    }

    #[test]
    fn quirks_kept_from_the_original() {
        // text around a list is dropped, a trailing comma empties it
        assert_eq!(j("x [a]"), r#"["a"]"#);
        assert_eq!(j("[a] tail"), r#"["a"]"#);
        assert_eq!(j("[a,]"), "[]");
        assert_eq!(j("[a:]"), "[]");
        // '[' in the middle of a word is just a character
        assert_eq!(j("foo[bar]"), r#""foo[bar]""#);
        // a key PHP considers false leaves its placeholder behind
        assert_eq!(j("[0:a]"), r#"[{},"a"]"#);
        assert_eq!(j("[:a]"), r#"{"":{},"0":"a"}"#);
        // unterminated list: the collected text comes back as a scalar
        assert_eq!(j("[a"), r#""a""#);
        assert_eq!(j("[5"), "5");
    }

    #[test]
    fn encoding_errors() {
        assert!(arg_to_json(b"\xff\xfe").is_err());
        assert!(arg_to_json(b"1.0e999").is_err());
        assert!(arg_to_json("h\u{e9}llo".as_bytes()).is_ok());
    }

    /// The panel's `ArgumentParsingTest` (written for `Opcenter\CliParser`),
    /// case for case.  PHP's `assertSame` is type-strict and so is comparing
    /// `PVal`s: `12345` is not `"12345"`, `7.5` is a float.
    /// `tests/cliparser.sh` runs the PHP file itself against this parser.
    mod panel_suite {
        use super::super::*;

        fn parsed(arg: &str) -> PVal {
            parse_arg(arg.as_bytes())
        }

        /// A PHP value, written as the JSON it encodes to.
        fn php(json: &str) -> PVal {
            PVal::from_json(&json::parse(json).unwrap())
        }

        /// `assertSame($args, parseArgs(collapse($args)))`, with the text
        /// the panel's collapse() gives for `$args`.
        fn round_trip(args: PVal, collapsed: &str) {
            let text = collapse(&args);
            assert_eq!(String::from_utf8_lossy(&text), collapsed);
            assert_eq!(parse_arg(&text), args);
        }

        #[test]
        fn test_parser() {
            // ['foo' => 'bar', ['baz' => 'qex'], true]
            let args = php(r#"{"foo":"bar","0":{"baz":"qex"},"1":true}"#);
            round_trip(args, "[foo:bar,[baz:qex],true]");
        }

        #[test]
        fn test_ipv6() {
            let args = php(r#"["fe80::9b96:244b:985b:b934"]"#);
            // quoted, the address reads the same
            assert_eq!(parsed("[\"fe80::9b96:244b:985b:b934\"]"), args);
            round_trip(args, "[fe80::9b96:244b:985b:b934]");
        }

        #[test]
        fn test_non_wellformed_array() {
            assert_eq!(parsed("foo]bar"), php(r#""foo]bar""#));
        }

        #[test]
        fn test_lookahead_nested_array() {
            assert_eq!(parsed("[test:[bar:12345]]"), php(r#"{"test":{"bar":12345}}"#));
        }

        #[test]
        fn test_escaped_colons() {
            assert_eq!(parsed(r#"[bind:"* -::*",port:6780]"#), php(r#"{"bind":"* -::*","port":6780}"#));
        }

        #[test]
        fn test_ipv6_reparse() {
            assert_eq!(parsed(r#"["2604:a880:4:1d0::731:3000"]"#), php(r#"["2604:a880:4:1d0::731:3000"]"#));
        }

        #[test]
        fn test_handle_special() {
            assert_eq!(parsed("false"), PVal::Bool(false));
            assert_eq!(parsed("\"false\""), php(r#""false""#));
            assert_eq!(parsed("null"), PVal::Null);
            assert_eq!(parsed("\"null\""), php(r#""null""#));
        }

        #[test]
        fn test_float() {
            assert_eq!(parsed("7.5"), PVal::Float(7.5));
            assert_eq!(parsed("7-5"), php(r#""7-5""#));
        }

        #[test]
        fn test_colon() {
            assert_eq!(parsed("test:12345"), php(r#""test:12345""#));
        }

        #[test]
        fn test_spaced_array() {
            assert_eq!(parsed("[test: 12345]"), php(r#"{"test":12345}"#));
            assert_eq!(parsed("\"foo bar\""), php(r#""foo bar""#));
        }

        #[test]
        fn test_spaced_string() {
            assert_eq!(parsed("foo bar"), php(r#""foo bar""#));
        }

        #[test]
        fn test_commas() {
            assert_eq!(parsed("\"foo,bar,baz\""), php(r#""foo,bar,baz""#));
            assert_eq!(parsed("foo,bar,baz"), php(r#""foo,bar,baz""#));
            assert_eq!(parsed("[1,2,3]"), php("[1,2,3]"));
            assert_eq!(parsed(r#"["1","2,3",4]"#), php(r#"["1","2,3",4]"#));
        }

        #[test]
        fn test_whitespace_list() {
            assert_eq!(parsed("[12, 34, foo]"), php(r#"[12,34,"foo"]"#));
        }

        #[test]
        fn test_non_demarcated_arrays() {
            assert_eq!(parsed("6H31[]zGqWw8Ng"), php(r#""6H31[]zGqWw8Ng""#));
        }
    }

    fn from(json: &str) -> PVal {
        PVal::from_json(&json::parse(json).unwrap())
    }

    fn collapsed(json: &str) -> String {
        String::from_utf8(collapse(&from(json))).unwrap()
    }

    /// Expected text is what the panel's PHP `collapse()` returned for each
    /// value; `tests/cliparser.sh` repeats the comparison on a few thousand.
    #[test]
    fn collapse_matches_the_panel() {
        for (value, text) in [
            (r#"{"foo":"bar","0":{"baz":"qex"},"1":true}"#, "[foo:bar,[baz:qex],true]"),
            (r#"["fe80::9b96:244b:985b:b934"]"#, "[fe80::9b96:244b:985b:b934]"),
            ("[]", "[]"),
            ("[[]]", "[[]]"),
            (r#"{"k":[]}"#, "[k:[]]"),
            // null is None, floats print as PHP prints them
            ("[1,2.5,7.0,null,false]", "[1,2.5,7,None,false]"),
            // nothing is quoted
            (r#"["a b","null","a,b"]"#, "[a b,null,a,b]"),
            // integer keys are never written
            (r#"{"5":"a","6":"b"}"#, "[a,b]"),
            (r#"{"":"x"}"#, "[:x]"),
            // every trailing comma is trimmed
            (r#"["a",""]"#, "[a]"),
            (r#"["a,"]"#, "[a]"),
            (r#"["",""]"#, "[]"),
            // not only arrays
            (r#""foo bar""#, "foo bar"),
            ("null", "None"),
            ("true", "true"),
            ("7.5", "7.5"),
            ("1e25", "1.0E+25"),
            ("0.30000000000000004", "0.3"),
            ("-0.0", "-0"),
        ] {
            assert_eq!(collapsed(value), text, "{}", value);
        }
    }

    /// Where collapse and the parser do not undo each other: recorded so a
    /// change in either shows up.
    #[test]
    fn collapse_is_the_inverse_for_plain_values_only() {
        let reparsed = |json: &str| parse_arg(&collapse(&from(json)));
        assert_eq!(reparsed(r#"["a b"]"#), from(r#"["ab"]"#));
        assert_eq!(reparsed(r#"["null"]"#), from("[null]"));
        assert_eq!(reparsed(r#"["a,b"]"#), from(r#"["a","b"]"#));
        assert_eq!(reparsed(r#"["a:b"]"#), from(r#"{"a":"b"}"#));
        assert_eq!(reparsed(r#"{"5":"a","6":"b"}"#), from(r#"["a","b"]"#));
        assert_eq!(reparsed("[7.0]"), from("[7]"));
        assert_eq!(reparsed(r#"["a",""]"#), from(r#"["a"]"#));
        // an address reads back whole only when nothing follows it
        assert_eq!(reparsed(r#"["fe80::1","x"]"#), from(r#"["fe80::1,x"]"#));
    }

    /// `parseArgs(collapse($v)) === $v` for values made of plain words,
    /// numbers, booleans and null, nested any way.
    #[test]
    fn collapse_round_trips_plain_values() {
        let keys = ["a", "key", "k1", "x.y", "UPPER", "under_score", "dash-ed", "siteinfo.domain"];
        let words = ["a", "bar", "example.com", "/var/www/html", "user@example.com", "a-b", "x_y", "6H31zGqWw8Ng", "\u{e9}t\u{e9}"];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |n: usize| {
            // xorshift: deterministic, no dependency
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        fn value(next: &mut dyn FnMut(usize) -> usize, keys: &[&str], words: &[&str], depth: usize) -> PVal {
            if depth >= 4 || next(3) == 0 {
                return match next(6) {
                    0 => PVal::Null,
                    1 => PVal::Bool(next(2) == 0),
                    2 => PVal::Int([0, 1, -1, 42, 6780, i64::MAX, i64::MIN][next(7)]),
                    3 => PVal::Float([7.5, -0.5, 123.25, 0.001, 1e-5, 2.5e20][next(6)]),
                    _ => PVal::Str(words[next(words.len())].as_bytes().to_vec()),
                };
            }
            let mut a = PArr::default();
            let keyed = next(2) == 0;
            for _ in 0..next(5) {
                let v = value(next, keys, words, depth + 1);
                if keyed && next(4) != 0 {
                    a.set(PKey::Str(keys[next(keys.len())].as_bytes().to_vec()), v);
                } else {
                    a.push(v);
                }
            }
            PVal::Arr(a)
        }
        let mut arrays = 0;
        for _ in 0..20_000 {
            let v = value(&mut next, &keys, &words, 0);
            arrays += matches!(v, PVal::Arr(_)) as usize;
            let text = collapse(&v);
            assert_eq!(parse_arg(&text), v, "{}", String::from_utf8_lossy(&text));
        }
        assert!(arrays > 10_000);
    }

    fn v(s: &str) -> Value {
        json::parse(s).unwrap()
    }

    #[test]
    fn php_format() {
        assert_eq!(render(&v(r#""25 days 10 mins""#), Format::Php), "25 days 10 mins");
        assert_eq!(render(&v("true"), Format::Php), "1");
        assert_eq!(render(&v("false"), Format::Php), "");
        assert_eq!(render(&v("null"), Format::Php), "");
        assert_eq!(render(&v("1.0"), Format::Php), "1");
        assert_eq!(
            render(&v(r#"{"1":"0.04","5":"0.01","15":"0.00"}"#), Format::Php),
            "Array\n(\n    [1] => 0.04\n    [5] => 0.01\n    [15] => 0.00\n)\n"
        );
        assert_eq!(
            render(&v(r#"{"a":[1,true,null],"b":"x"}"#), Format::Php),
            "Array\n(\n    [a] => Array\n        (\n            [0] => 1\n            [1] => 1\n            [2] => \n        )\n\n    [b] => x\n)\n"
        );
        assert_eq!(render(&v("[]"), Format::Php), "Array\n(\n)\n");
    }

    #[test]
    fn json_format() {
        assert_eq!(render(&v(r#"{"1":"0.00","5":"0.00"}"#), Format::Json), r#"{"1":"0.00","5":"0.00"}"#);
        // json_encode drops a zero fraction
        assert_eq!(render(&v(r#"["a/b",1.0,2.5]"#), Format::Json), r#"["a\/b",1,2.5]"#);
        // objects pass through PHP arrays: empty and 0..n-1 keyed ones become lists
        assert_eq!(render(&v(r#"{"a":{},"b":{"0":"x","1":"y"},"c":{"1":"x","0":"y"}}"#), Format::Json), r#"{"a":[],"b":["x","y"],"c":{"1":"x","0":"y"}}"#);
        assert_eq!(render(&v("{}"), Format::Json), "[]");
    }

    #[test]
    fn bash_format() {
        assert_eq!(
            render(&v(r#"{"1":"0.04","5":"0.01","15":"0.00"}"#), Format::Bash),
            "(['1']='0.04' ['5']='0.01' ['15']='0.00')"
        );
        assert_eq!(render(&v(r#"["it's",true,false,null,3]"#), Format::Bash), "(['0']='it'\\''s' ['1']='1' ['2']='' ['3']='' ['4']='3')");
        assert_eq!(render(&v(r#""plain""#), Format::Bash), "plain");
        // nested arrays come out first, as in Beacon
        assert_eq!(render(&v(r#"{"a":1,"b":{"x":2},"c":3}"#), Format::Bash), "((['x']='2')['a']='1'  ['c']='3')");
        assert_eq!(render(&v("[]"), Format::Bash), "()");
        assert_eq!(render(&v("null"), Format::Bash), "()");
    }
}
