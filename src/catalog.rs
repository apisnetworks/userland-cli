//! The API catalog: data model, interpretation of `cpcmd` introspection
//! output, and the flat on-disk index the completer scans on every TAB.
//!
//! ApisCP documents *what* `misc:list-commands` and `misc:command-info`
//! return ("name => [doc, parameters, min, max, return, signature]") but not
//! the exact JSON layout, so everything here is shape-tolerant: flat lists,
//! module-grouped maps, PHP arrays that serialised as objects with numeric
//! keys, underscore (`admin_add_site`) and colon (`admin:add-site`) spellings
//! are all accepted.
//!
//! One record is shown in the ApisCP documentation, for `admin:collect`:
//!
//! ```text
//! parameters:
//!   - 'Parameter #0 [ <optional> array or NULL $params = Array ]'
//!   - 'Parameter #1 [ <optional> array or NULL $query = NULL ]'
//!   - 'Parameter #2 [ <optional> array $sites = Array ]'
//! min: 0
//! max: 3
//! return: array
//! signature: 'admin_collect([array $params,[array $query,[array $sites]]])'
//! ```
//!
//! The parameters are PHP's own `ReflectionParameter` text, which carries
//! name, type, whether it is optional and its default; the signature nests
//! optional parameters in brackets and has no defaults.  Parameters in that
//! form are taken as they are; the signature is read only without them.

use crate::json::{self, Value};
use crate::literal;
use std::collections::{BTreeMap, BTreeSet};

pub const MAGIC: &str = "#cpcmd catalog v2";
const INFO_KEYS: &[&str] = &["signature", "doc", "parameters", "min", "max", "return"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Param {
    pub name: String,
    pub ty: String,
    pub optional: bool,
    pub variadic: bool,
    /// The default as the panel writes it, for display.
    pub default: String,
    /// The default as a value, when it is one that can be sent in the
    /// parameter's place (not a constant, not cut short).
    pub value: Option<Value>,
    pub doc: String,
}

impl Param {
    /// `string $name = default`, the way it reads in a PHP signature.
    pub fn render(&self) -> String {
        let mut s = String::new();
        if !self.ty.is_empty() {
            s.push_str(&self.ty);
            s.push(' ');
        }
        if self.variadic {
            s.push_str("...");
        }
        s.push('$');
        s.push_str(&self.name);
        if !self.default.is_empty() {
            s.push_str(" = ");
            s.push_str(&self.default);
        }
        s
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cmd {
    pub module: String,
    /// Canonical function name, underscores (`add_site`).
    pub func: String,
    pub has_info: bool,
    pub min: Option<u32>,
    pub max: Option<u32>,
    pub ret: String,
    /// First line of the documentation.
    pub doc: String,
    pub sig: String,
    pub params: Vec<Param>,
}

impl Cmd {
    pub fn named(module: &str, func: &str) -> Cmd {
        Cmd { module: module.to_string(), func: func.to_string(), ..Default::default() }
    }

    /// `module:function-name`, ApisCP's "clear form".
    pub fn display(&self) -> String {
        format!("{}:{}", self.module, self.func.replace('_', "-"))
    }
}

#[derive(Default)]
pub struct Catalog {
    pub generated: u64,
    pub info_complete: bool,
    pub context: String,
    pub cmds: BTreeMap<(String, String), Cmd>,
}

impl Catalog {
    pub fn add_name(&mut self, module: &str, func: &str) {
        self.cmds
            .entry((module.to_string(), func.to_string()))
            .or_insert_with(|| Cmd::named(module, func));
    }

    pub fn apply(&mut self, cmd: Cmd) {
        self.cmds.insert((cmd.module.clone(), cmd.func.clone()), cmd);
    }

    pub fn has(&self, module: &str, func: &str) -> bool {
        self.cmds.contains_key(&(module.to_string(), func.to_string()))
    }

    pub fn modules(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (m, _) in self.cmds.keys() {
            if out.last() != Some(m) {
                out.push(m.clone());
            }
        }
        out
    }

    pub fn with_info(&self) -> usize {
        self.cmds.values().filter(|c| c.has_info).count()
    }

    pub fn serialize(&self) -> String {
        let mut s = String::with_capacity(self.cmds.len() * 200 + 128);
        s.push_str(MAGIC);
        s.push('\n');
        s.push_str(&format!(
            "G\t{}\t{}\t{}\n",
            self.generated,
            self.info_complete as u8,
            clean(&self.context)
        ));
        let mut last: Option<&str> = None;
        for ((m, _), c) in &self.cmds {
            if last != Some(m.as_str()) {
                s.push_str("M\t");
                s.push_str(m);
                s.push('\n');
                last = Some(m.as_str());
            }
            let num = |n: Option<u32>| n.map(|v| v.to_string()).unwrap_or_else(|| "-".into());
            s.push_str(&format!(
                "C\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                c.module,
                c.func,
                c.has_info as u8,
                num(c.min),
                num(c.max),
                clean(&c.ret),
                clean(&c.doc),
                clean(&c.sig)
            ));
            for p in &c.params {
                let mut flags = String::new();
                if p.optional {
                    flags.push('o');
                }
                if p.variadic {
                    flags.push('v');
                }
                if flags.is_empty() {
                    flags.push('-');
                }
                s.push_str(&format!(
                    "P\t{}\t{}\t{}\t{}\t{}\t{}\n",
                    clean(&p.name),
                    clean(&p.ty),
                    flags,
                    clean(&p.default),
                    p.value.as_ref().map(json::encode).unwrap_or_default(),
                    clean(&p.doc)
                ));
            }
        }
        s
    }

    pub fn parse(text: &str) -> Option<Catalog> {
        let mut lines = text.lines();
        if lines.next()? != MAGIC {
            return None;
        }
        let mut cat = Catalog::default();
        let mut current: Option<Cmd> = None;
        for line in lines {
            match line.as_bytes().first() {
                Some(b'G') => {
                    let f: Vec<&str> = line.split('\t').collect();
                    cat.generated = f.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
                    cat.info_complete = f.get(2) == Some(&"1");
                    cat.context = f.get(3).unwrap_or(&"").to_string();
                }
                Some(b'C') => {
                    if let Some(c) = current.take() {
                        cat.apply(c);
                    }
                    current = parse_c(line);
                }
                Some(b'P') => {
                    if let (Some(c), Some(p)) = (current.as_mut(), parse_p(line)) {
                        c.params.push(p);
                    }
                }
                _ => {}
            }
        }
        if let Some(c) = current.take() {
            cat.apply(c);
        }
        Some(cat)
    }
}

fn parse_c(line: &str) -> Option<Cmd> {
    let f: Vec<&str> = line.splitn(9, '\t').collect();
    if f.len() < 9 {
        return None;
    }
    Some(Cmd {
        module: f[1].to_string(),
        func: f[2].to_string(),
        has_info: f[3] == "1",
        min: f[4].parse().ok(),
        max: f[5].parse().ok(),
        ret: f[6].to_string(),
        doc: f[7].to_string(),
        sig: f[8].to_string(),
        params: Vec::new(),
    })
}

fn parse_p(line: &str) -> Option<Param> {
    let f: Vec<&str> = line.splitn(7, '\t').collect();
    if f.len() < 7 {
        return None;
    }
    Some(Param {
        name: f[1].to_string(),
        ty: f[2].to_string(),
        optional: f[3].contains('o'),
        variadic: f[3].contains('v'),
        default: f[4].to_string(),
        value: json::parse(f[5]).ok(),
        doc: f[6].to_string(),
    })
}

// ---------------------------------------------------------------------------
// Scanning the serialized index without building a map (the per-TAB path).
// ---------------------------------------------------------------------------

pub fn valid_index(text: &str) -> bool {
    text.starts_with(MAGIC)
}

/// `(module, number of functions)` in index order.
pub fn scan_module_counts(text: &str) -> Vec<(&str, usize)> {
    let mut out: Vec<(&str, usize)> = Vec::new();
    for line in text.lines() {
        if let Some(m) = line.strip_prefix("M\t") {
            out.push((m, 0));
        } else if line.starts_with("C\t") {
            if let Some(last) = out.last_mut() {
                last.1 += 1;
            }
        }
    }
    out
}

fn module_block<'a>(text: &'a str, module: &str) -> Option<&'a str> {
    let needle = format!("\nM\t{}\n", module);
    let start = text.find(&needle)? + needle.len();
    let rest = &text[start..];
    if rest.starts_with("M\t") {
        return Some("");
    }
    let end = rest.find("\nM\t").map(|i| i + 1).unwrap_or(rest.len());
    Some(&rest[..end])
}

/// `(function, first doc line)` for every function of `module`.
pub fn scan_functions<'a>(text: &'a str, module: &str) -> Vec<(&'a str, &'a str)> {
    let mut out = Vec::new();
    if let Some(block) = module_block(text, module) {
        for line in block.lines() {
            if line.starts_with("C\t") {
                let mut f = line.splitn(9, '\t');
                let func = f.nth(2).unwrap_or("");
                let doc = f.nth(4).unwrap_or("");
                if !func.is_empty() {
                    out.push((func, doc));
                }
            }
        }
    }
    out
}

pub fn scan_lookup(text: &str, module: &str, func: &str) -> Option<Cmd> {
    let block = module_block(text, module)?;
    let prefix = format!("C\t{}\t{}\t", module, func);
    let mut lines = block.lines().skip_while(|l| !l.starts_with(&prefix));
    let mut cmd = parse_c(lines.next()?)?;
    for line in lines {
        if !line.starts_with("P\t") {
            break;
        }
        if let Some(p) = parse_p(line) {
            cmd.params.push(p);
        }
    }
    Some(cmd)
}

// ---------------------------------------------------------------------------
// Names
// ---------------------------------------------------------------------------

fn is_numeric_key(k: &str) -> bool {
    !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit())
}

pub fn is_ident_module(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && !s.bytes().all(|b| b.is_ascii_digit())
}

pub fn is_ident_func(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 96
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !s.as_bytes()[0].is_ascii_digit()
}

/// Split `admin:add-site` or `admin_add_site` into `("admin", "add_site")`.
pub fn split_command(s: &str) -> Option<(String, String)> {
    let s = s.trim();
    let (m, f) = match s.find(':') {
        Some(i) => (&s[..i], &s[i + 1..]),
        None => {
            let i = s.find('_')?;
            (&s[..i], &s[i + 1..])
        }
    };
    let m = m.to_ascii_lowercase();
    let f = f.replace('-', "_");
    if is_ident_module(&m) && is_ident_func(&f) {
        Some((m, f))
    } else {
        None
    }
}

fn is_info(v: &Value) -> bool {
    match v {
        Value::Obj(pairs) => {
            let n = pairs.iter().filter(|(k, _)| INFO_KEYS.contains(&k.as_str())).count();
            n >= 2 || matches!(v.get("signature"), Some(Value::Str(_)))
        }
        _ => false,
    }
}

/// When every entry of a module group carries the module prefix, the entries
/// are full command names; otherwise they are bare function names.
fn strip_module_prefix(module: &str, names: Vec<String>) -> Vec<String> {
    let underscore = format!("{}_", module);
    let colon = format!("{}:", module);
    if !names.is_empty()
        && names.iter().all(|n| n.starts_with(&underscore) || n.starts_with(&colon))
    {
        names.into_iter().map(|n| n[underscore.len()..].to_string()).collect()
    } else {
        names
    }
}

fn group(module: &str, val: &Value, out: &mut BTreeSet<(String, String)>) {
    let names: Vec<String> = match val {
        Value::Arr(items) => items.iter().filter_map(|i| i.as_str().map(String::from)).collect(),
        Value::Obj(pairs) => {
            if pairs.iter().all(|(k, _)| is_numeric_key(k)) {
                pairs.iter().filter_map(|(_, v)| v.as_str().map(String::from)).collect()
            } else {
                pairs.iter().map(|(k, _)| k.clone()).collect()
            }
        }
        _ => Vec::new(),
    };
    for f in strip_module_prefix(module, names) {
        let f = f.trim().replace('-', "_");
        if is_ident_func(&f) {
            out.insert((module.to_string(), f));
        }
    }
}

fn collect(v: &Value, out: &mut BTreeSet<(String, String)>, depth: usize) {
    if depth > 4 {
        return;
    }
    match v {
        Value::Str(s) => {
            out.extend(split_command(s));
        }
        Value::Arr(items) => {
            for it in items {
                collect(it, out, depth + 1);
            }
        }
        Value::Obj(pairs) => {
            for (k, val) in pairs {
                match val {
                    Value::Str(s) => {
                        if is_numeric_key(k) {
                            out.extend(split_command(s));
                        } else if let Some(c) = split_command(k) {
                            out.insert(c); // name => description
                        } else {
                            out.extend(split_command(s));
                        }
                    }
                    Value::Arr(_) | Value::Obj(_) => {
                        if is_info(val) {
                            out.extend(split_command(k));
                        } else if is_ident_module(k) {
                            group(k, val, out);
                        } else if let Some(c) = split_command(k) {
                            out.insert(c);
                        } else {
                            collect(val, out, depth + 1);
                        }
                    }
                    _ => {
                        out.extend(split_command(k));
                    }
                }
            }
        }
        _ => {}
    }
}

/// Interpret the JSON returned by `misc:list-commands`.
pub fn parse_command_list(v: &Value) -> Vec<(String, String)> {
    let mut out = BTreeSet::new();
    collect(v, &mut out, 0);
    out.into_iter().collect()
}

/// Fallback for non-JSON output: one command per line, YAML-style lists,
/// or `module:` headings followed by indented function names.
pub fn parse_command_lines(text: &str) -> Vec<(String, String)> {
    let mut out = BTreeSet::new();
    let mut module: Option<String> = None;
    let mut pending: Vec<String> = Vec::new();
    let flush = |module: &mut Option<String>,
                 pending: &mut Vec<String>,
                 out: &mut BTreeSet<(String, String)>| {
        if let Some(m) = module.take() {
            let names = std::mem::take(pending);
            for f in strip_module_prefix(&m, names) {
                let f = f.replace('-', "_");
                if is_ident_func(&f) {
                    out.insert((m.clone(), f));
                }
            }
        }
        pending.clear();
    };
    for raw in text.lines() {
        let indented = raw.starts_with(' ') || raw.starts_with('\t');
        let t = raw.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        let is_item = t.starts_with("- ");
        let item = t
            .strip_prefix("- ")
            .unwrap_or(t)
            .trim()
            .trim_matches(|c| c == '"' || c == '\'' || c == ',');
        if !is_item && !indented && item.ends_with(':') && is_ident_module(&item[..item.len() - 1]) {
            flush(&mut module, &mut pending, &mut out);
            module = Some(item[..item.len() - 1].to_string());
            continue;
        }
        if module.is_some() && (indented || is_item) {
            pending.push(item.to_string());
            continue;
        }
        flush(&mut module, &mut pending, &mut out);
        out.extend(split_command(item));
    }
    flush(&mut module, &mut pending, &mut out);
    out.into_iter().collect()
}

// ---------------------------------------------------------------------------
// Command info
// ---------------------------------------------------------------------------

/// Collapse whitespace/control characters so a field fits on one index line.
pub fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if c.is_whitespace() || c.is_control() {
            space = true;
        } else {
            if space && !out.is_empty() {
                out.push(' ');
            }
            space = false;
            out.push(c);
        }
    }
    out
}

/// First meaningful line of a (possibly raw docblock) description.
pub fn first_line(doc: &str) -> String {
    for line in doc.lines() {
        let l = line
            .trim()
            .trim_start_matches("/**")
            .trim_end_matches("*/")
            .trim_start_matches('*')
            .trim();
        if l.is_empty() || l == "/" {
            continue;
        }
        if l.starts_with('@') {
            break;
        }
        let mut s = clean(l);
        if s.chars().count() > 160 {
            s = s.chars().take(157).collect::<String>() + "...";
        }
        return s;
    }
    String::new()
}

fn text_of(v: Option<&Value>) -> String {
    match v {
        Some(Value::Str(s)) => s.clone(),
        Some(Value::Arr(a)) => {
            a.iter().filter_map(|x| x.scalar()).collect::<Vec<_>>().join("\n")
        }
        Some(other) => other.scalar().unwrap_or_default(),
        None => String::new(),
    }
}

fn ident_prefix(s: &str) -> String {
    s.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect()
}

/// One parameter of a signature: `type $name`, `type &$name`, `type ...$name`.
fn declared(text: &str, optional: bool) -> Option<Param> {
    let dollar = text.find('$')?;
    let mut before = text[..dollar].trim();
    let mut variadic = false;
    if let Some(s) = before.strip_suffix("...") {
        variadic = true;
        before = s.trim();
    }
    before = before.trim_end_matches('&').trim();
    let name = ident_prefix(&text[dollar + 1..]);
    if name.is_empty() {
        return None;
    }
    Some(Param { name, ty: clean(before), optional: optional || variadic, variadic, ..Default::default() })
}

/// The panel's own signature form: optional parameters nested in brackets,
/// no defaults: `admin_collect([array $params,[array $query,[array $sites]]])`.
fn parse_bracket_signature(args: &str) -> Vec<Param> {
    let mut params = Vec::new();
    let mut depth = 0usize;
    let mut part = String::new();
    let mut part_depth = 0usize;
    let mut flush = |part: &mut String, depth: usize| {
        params.extend(declared(part, depth > 0));
        part.clear();
    };
    for c in args.chars() {
        match c {
            '[' => depth += 1,
            ']' => {
                flush(&mut part, part_depth);
                depth = depth.saturating_sub(1);
            }
            ',' => flush(&mut part, part_depth),
            _ => {
                if c == '$' {
                    part_depth = depth;
                }
                part.push(c);
            }
        }
    }
    flush(&mut part, part_depth);
    params
}

/// Parse a signature.  Two forms are read: PHP source,
/// `name(string $a, ?int $b = null, ...$rest): bool`, and the panel's
/// bracket form, `name(string $a,[int $b,[$c]])`.
/// Returns the parameters and the declared return type.
pub fn parse_signature(sig: &str) -> (Vec<Param>, String) {
    let b = sig.as_bytes();
    let open = match sig.find('(') {
        Some(i) => i,
        None => return (Vec::new(), String::new()),
    };
    if let Some(close) = sig.rfind(')').filter(|c| *c > open) {
        let args = &sig[open + 1..close];
        if args.contains('[') && !args.contains('=') {
            let ret = sig[close + 1..].trim().strip_prefix(':').map(clean).unwrap_or_default();
            return (parse_bracket_signature(args), ret);
        }
    }
    let mut parts: Vec<&str> = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut start = open + 1;
    let mut close = b.len();
    let mut i = open;
    while i < b.len() {
        let c = b[i];
        if let Some(q) = quote {
            if c == b'\\' {
                i += 1;
            } else if c == q {
                quote = None;
            }
        } else {
            match c {
                b'\'' | b'"' => quote = Some(c),
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        close = i;
                        break;
                    }
                }
                b',' if depth == 1 => {
                    parts.push(&sig[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    if start <= close {
        parts.push(&sig[start..close]);
    }

    let mut params = Vec::new();
    for part in parts {
        let part = part.trim();
        let dollar = match part.find('$') {
            Some(d) => d,
            None => continue,
        };
        let mut before = part[..dollar].trim();
        let mut variadic = false;
        if let Some(s) = before.strip_suffix("...") {
            variadic = true;
            before = s.trim();
        }
        before = before.trim_end_matches('&').trim();
        let name = ident_prefix(&part[dollar + 1..]);
        if name.is_empty() {
            continue;
        }
        let rest = part[dollar + 1 + name.len()..].trim();
        let written = rest.strip_prefix('=').map(str::trim);
        let default = written.map(clean).unwrap_or_default();
        params.push(Param {
            name,
            ty: clean(before),
            optional: variadic || !default.is_empty(),
            variadic,
            value: written.and_then(literal::source_default),
            default,
            doc: String::new(),
        });
    }

    let ret = sig
        .get(close + 1..)
        .map(|t| t.trim())
        .and_then(|t| t.strip_prefix(':'))
        .map(clean)
        .unwrap_or_default();
    (params, ret)
}

/// What PHP's `ReflectionParameter` prints, with its position:
/// `Parameter #1 [ <optional> ?array $query = NULL ]`.
fn param_from_reflection(text: &str) -> Option<(usize, Param)> {
    let rest = text.trim().strip_prefix("Parameter #")?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let index: usize = rest[..digits].parse().ok()?;
    let rest = rest[digits..].trim_start().strip_prefix('[')?.trim_start();
    let (optional, rest) = match rest.strip_prefix("<optional>") {
        Some(r) => (true, r),
        None => (false, rest.strip_prefix("<required>")?),
    };
    let body = rest.trim().strip_suffix(']')?.trim_end();
    let dollar = body.find('$')?;
    let mut param = declared(&body[..dollar + 1 + ident_prefix(&body[dollar + 1..]).len()], optional)?;
    // PHP 7 spells a nullable type out
    if let Some(ty) = param.ty.strip_suffix(" or NULL") {
        param.ty = format!("?{}", ty.trim());
    }
    let after = body[dollar + 1 + param.name.len()..].trim_start();
    if let Some(default) = after.strip_prefix('=') {
        param.default = clean(default);
        param.value = literal::reflected_default(default);
    }
    Some((index, param))
}

/// The parameter list, if `v` holds it in `ReflectionParameter` form.
fn reflected_params(v: &Value) -> Option<Vec<Param>> {
    let items: Vec<&Value> = match v {
        Value::Arr(items) => items.iter().collect(),
        Value::Obj(pairs) if pairs.iter().all(|(k, _)| is_numeric_key(k)) => pairs.iter().map(|(_, v)| v).collect(),
        _ => return None,
    };
    let mut found = items
        .into_iter()
        .map(|item| item.as_str().and_then(param_from_reflection))
        .collect::<Option<Vec<_>>>()?;
    found.sort_by_key(|(index, _)| *index);
    Some(found.into_iter().map(|(_, p)| p).collect()).filter(|p: &Vec<Param>| !p.is_empty())
}

fn param_from_item(v: &Value) -> Option<Param> {
    match v {
        Value::Str(s) => {
            let s = clean(s);
            if let Some(i) = s.find('$') {
                let name = ident_prefix(&s[i + 1..]);
                if name.is_empty() {
                    return None;
                }
                let doc = s[i + 1 + name.len()..].trim().to_string();
                Some(Param { ty: s[..i].trim().to_string(), name, doc, ..Default::default() })
            } else {
                let mut it = s.splitn(2, ' ');
                let name = it.next().unwrap_or("").to_string();
                if !is_ident_func(&name) {
                    return None;
                }
                let doc = it.next().unwrap_or("").to_string();
                Some(Param { name, doc, ..Default::default() })
            }
        }
        Value::Obj(_) => {
            let name = ["name", "var", "param"]
                .iter()
                .find_map(|k| v.get(k).and_then(Value::as_str))?
                .trim_start_matches('$')
                .to_string();
            Some(param_from_obj(name, v))
        }
        _ => None,
    }
}

fn param_from_obj(name: String, v: &Value) -> Param {
    let doc = ["doc", "description", "desc", "comment"]
        .iter()
        .map(|k| text_of(v.get(k)))
        .find(|s| !s.is_empty())
        .unwrap_or_default();
    Param {
        name,
        ty: clean(&text_of(v.get("type"))),
        doc: clean(&doc),
        default: clean(&text_of(v.get("default"))),
        ..Default::default()
    }
}

fn param_entries(v: &Value) -> Vec<Param> {
    let mut out = Vec::new();
    match v {
        Value::Obj(pairs) => {
            for (k, val) in pairs {
                if is_numeric_key(k) {
                    out.extend(param_from_item(val));
                    continue;
                }
                let name = k.trim().trim_start_matches(['&', '.', '$']).to_string();
                if name.is_empty() {
                    continue;
                }
                out.push(match val {
                    Value::Obj(_) => param_from_obj(name, val),
                    other => Param { name, doc: clean(&text_of(Some(other))), ..Default::default() },
                });
            }
        }
        Value::Arr(items) => {
            for it in items {
                out.extend(param_from_item(it));
            }
        }
        _ => {}
    }
    out
}

/// `@param type $name description` from a raw docblock.
fn docblock_param(doc: &str, name: &str) -> String {
    let needle = format!("${}", name);
    for line in doc.lines() {
        if let Some(at) = line.find("@param") {
            let rest = &line[at..];
            if let Some(i) = rest.find(&needle) {
                let after = &rest[i + needle.len()..];
                if after.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
                    continue; // matched a longer name
                }
                return clean(after);
            }
        }
    }
    String::new()
}

pub fn build_cmd(module: &str, func: &str, info: &Value) -> Cmd {
    let sig = clean(&text_of(info.get("signature")));
    let doc_full = text_of(info.get("doc"));
    let (mut params, sig_ret) = parse_signature(&sig);
    let min = info.get("min").and_then(Value::as_u32);
    let max = info.get("max").and_then(Value::as_u32);
    let reflected = info.get("parameters").and_then(reflected_params);
    let entries = match reflected {
        Some(_) => Vec::new(),
        None => info.get("parameters").map(param_entries).unwrap_or_default(),
    };

    if let Some(reflected) = reflected {
        // PHP's own account of the parameters: nothing to add from the signature
        params = reflected;
    } else if params.is_empty() {
        params = entries;
    } else {
        for p in &mut params {
            if let Some(e) = entries.iter().find(|e| e.name == p.name) {
                if p.doc.is_empty() {
                    p.doc = e.doc.clone();
                }
                if p.ty.is_empty() {
                    p.ty = e.ty.clone();
                }
            }
        }
    }
    for p in &mut params {
        if p.doc.is_empty() {
            p.doc = docblock_param(&doc_full, &p.name);
        }
    }
    if let Some(min) = min {
        for (i, p) in params.iter_mut().enumerate() {
            if i as u32 >= min {
                p.optional = true;
            }
        }
    }
    let ret = {
        let r = clean(&text_of(info.get("return")));
        if r.is_empty() {
            sig_ret
        } else {
            r
        }
    };
    Cmd {
        module: module.to_string(),
        func: func.to_string(),
        has_info: true,
        min,
        max,
        ret,
        doc: first_line(&doc_full),
        sig,
        params,
    }
}

fn name_from_info(info: &Value) -> Option<(String, String)> {
    for key in ["name", "command"] {
        if let Some(c) = info.get(key).and_then(Value::as_str).and_then(split_command) {
            return Some(c);
        }
    }
    let sig = info.get("signature").and_then(Value::as_str)?;
    let head = sig.split('(').next()?.trim();
    split_command(head.rsplit(' ').next()?)
}

fn resolve_name(
    key: &str,
    info: &Value,
    module: Option<&str>,
    known: &dyn Fn(&str, &str) -> bool,
) -> Option<(String, String)> {
    let key = key.trim();
    let named = match module {
        Some(m) if !key.contains(':') => {
            let whole = key.replace('-', "_");
            let stripped = whole.strip_prefix(&format!("{}_", m)).map(str::to_string);
            if is_ident_func(&whole) && known(m, &whole) {
                Some((m.to_string(), whole))
            } else if let Some(s) = stripped.filter(|s| is_ident_func(s)) {
                Some((m.to_string(), s))
            } else if is_ident_func(&whole) {
                Some((m.to_string(), whole))
            } else {
                None
            }
        }
        _ => split_command(key),
    };
    named.or_else(|| name_from_info(info))
}

fn walk(
    v: &Value,
    module: Option<&str>,
    known: &dyn Fn(&str, &str) -> bool,
    out: &mut Vec<Cmd>,
    depth: usize,
) {
    if depth > 4 {
        return;
    }
    match v {
        Value::Obj(pairs) => {
            for (k, val) in pairs {
                if is_info(val) {
                    if let Some((m, f)) = resolve_name(k, val, module, known) {
                        out.push(build_cmd(&m, &f, val));
                    }
                } else if matches!(val, Value::Obj(_) | Value::Arr(_)) {
                    let sub = if module.is_none() && is_ident_module(k) { Some(k.as_str()) } else { module };
                    walk(val, sub, known, out, depth + 1);
                }
            }
        }
        Value::Arr(items) => {
            for it in items {
                if is_info(it) {
                    if let Some((m, f)) = name_from_info(it) {
                        out.push(build_cmd(&m, &f, it));
                    }
                } else {
                    walk(it, module, known, out, depth + 1);
                }
            }
        }
        _ => {}
    }
}

/// Interpret the JSON returned by `misc:command-info`.
///
/// `hint` names the command when the reply is the documented "single" form
/// (a bare info record with no name attached).  `known` reports whether a
/// `(module, function)` pair is already in the catalog and settles the
/// `admin_add_site` vs `add_site` ambiguity inside module groups.
pub fn parse_command_info(
    v: &Value,
    hint: Option<(&str, &str)>,
    known: &dyn Fn(&str, &str) -> bool,
) -> Vec<Cmd> {
    let mut out = Vec::new();
    if is_info(v) {
        let name = hint.map(|(m, f)| (m.to_string(), f.to_string())).or_else(|| name_from_info(v));
        if let Some((m, f)) = name {
            out.push(build_cmd(&m, &f, v));
        }
        return out;
    }
    walk(v, None, known, &mut out, 0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    fn names(s: &str) -> Vec<String> {
        parse_command_list(&json::parse(s).unwrap())
            .into_iter()
            .map(|(m, f)| format!("{}:{}", m, f))
            .collect()
    }

    #[test]
    fn split() {
        assert_eq!(split_command("admin:add-site"), Some(("admin".into(), "add_site".into())));
        assert_eq!(split_command("admin_add_site"), Some(("admin".into(), "add_site".into())));
        assert_eq!(split_command("misc:l"), Some(("misc".into(), "l".into())));
        assert_eq!(split_command("nounderscore"), None);
        assert_eq!(split_command("bad name:x"), None);
    }

    #[test]
    fn list_shapes() {
        let want = ["admin:add_site", "admin:get_domains", "misc:cp_version"];
        assert_eq!(names(r#"["admin_add_site","admin_get_domains","misc_cp_version"]"#), want);
        assert_eq!(names(r#"["admin:add-site","admin:get-domains","misc:cp-version"]"#), want);
        assert_eq!(names(r#"{"0":"admin_add_site","4":"admin_get_domains","9":"misc_cp_version"}"#), want);
        assert_eq!(names(r#"{"admin":["add_site","get_domains"],"misc":["cp_version"]}"#), want);
        assert_eq!(
            names(r#"{"admin":["admin_add_site","admin_get_domains"],"misc":["misc_cp_version"]}"#),
            want
        );
        assert_eq!(names(r#"{"admin":{"add_site":"x","get_domains":"y"},"misc":{"3":"cp_version"}}"#), want);
        assert_eq!(
            names(r#"{"admin_add_site":{"doc":"a","signature":"f()"},"admin_get_domains":true,"misc_cp_version":"v"}"#),
            want
        );
    }

    #[test]
    fn grouped_bare_name_that_starts_with_module() {
        // `user:user_exists` style: not every entry has the prefix, so none is stripped.
        assert_eq!(
            names(r#"{"user":["user_exists","add"]}"#),
            ["user:add", "user:user_exists"]
        );
    }

    #[test]
    fn line_fallback() {
        let flat = parse_command_lines("- admin_add_site\n- 'misc:cp-version'\n");
        assert_eq!(flat, [("admin".into(), "add_site".into()), ("misc".into(), "cp_version".into())]);
        let grouped = parse_command_lines("admin:\n  - add_site\n  - get_domains\nmisc:\n  - cp_version\n");
        assert_eq!(grouped.len(), 3);
        assert_eq!(grouped[0], ("admin".into(), "add_site".into()));
    }

    #[test]
    fn signature() {
        let (p, ret) = parse_signature(
            "admin_add_site(string $domain, ?string $admin = null, array $opts = ['a' => [1, 2], 'b' => ','], bool &$flag = false, ...$rest): bool",
        );
        assert_eq!(ret, "bool");
        assert_eq!(p.len(), 5);
        assert_eq!((p[0].name.as_str(), p[0].ty.as_str(), p[0].optional), ("domain", "string", false));
        assert_eq!((p[1].ty.as_str(), p[1].default.as_str(), p[1].optional), ("?string", "null", true));
        assert_eq!(p[2].default, "['a' => [1, 2], 'b' => ',']");
        assert_eq!(p[1].value, Some(Value::Null));
        assert_eq!(p[2].value.as_ref().map(json::encode).as_deref(), Some(r#"{"a":[1,2],"b":","}"#));
        assert_eq!(p[3].value, Some(Value::Bool(false)));
        assert_eq!((p[0].value.clone(), p[4].value.clone()), (None, None));
        assert_eq!((p[3].name.as_str(), p[3].ty.as_str()), ("flag", "bool"));
        assert!(p[4].variadic && p[4].optional && p[4].name == "rest");
        assert_eq!(p[1].render(), "?string $admin = null");
        assert_eq!(p[4].render(), "...$rest");
        assert_eq!(parse_signature("f()").0.len(), 0);
        assert_eq!(parse_signature("no parens").0.len(), 0);
    }

    #[test]
    fn the_record_in_the_documentation() {
        // `cpcmd misc:i admin:collect`, as printed in the ApisCP documentation (PHP 7)
        let v = json::parse(
            r#"{"doc":"/**\n * Collect account info\n *\n * \"active\" is a special $query param that picks active/inactive (true/false) sites\n *\n * @param array|null $params null cherry-picks all services, [] uses default service list\n * @param array|null $query  pull sites that possess these service values\n * @param array      $sites  restrict selection to sites\n * @return array\n */",
               "parameters":["Parameter #0 [ <optional> array or NULL $params = Array ]","Parameter #1 [ <optional> array or NULL $query = NULL ]","Parameter #2 [ <optional> array $sites = Array ]"],
               "min":0,"max":3,"return":"array","signature":"admin_collect([array $params,[array $query,[array $sites]]])"}"#,
        )
        .unwrap();
        let c = &parse_command_info(&v, Some(("admin", "collect")), &|_, _| false)[0];
        assert_eq!(c.doc, "Collect account info");
        assert_eq!((c.min, c.max, c.ret.as_str()), (Some(0), Some(3), "array"));
        let shown: Vec<String> = c.params.iter().map(Param::render).collect();
        assert_eq!(shown, ["?array $params = Array", "?array $query = NULL", "array $sites = Array"]);
        assert!(c.params.iter().all(|p| p.optional && !p.variadic));
        // PHP 7 does not say what is in an array default; NULL is a value
        assert_eq!(c.params[0].value, None);
        assert_eq!(c.params[1].value, Some(Value::Null));
        assert_eq!(c.params[0].doc, "null cherry-picks all services, [] uses default service list");
        assert_eq!(c.params[2].doc, "restrict selection to sites");
    }

    #[test]
    fn reflected_parameters_from_php_8() {
        // PHP 8.3's ReflectionParameter text for the declarations named in the comments
        let p = |s: &str| param_from_reflection(s).unwrap();
        let (i, a) = p("Parameter #0 [ <required> string $hostname ]");
        assert_eq!((i, a.render().as_str(), a.optional, &a.value), (0, "string $hostname", false, &None));
        let (i, a) = p("Parameter #1 [ <optional> string $path = '' ]");
        assert_eq!((i, a.render().as_str(), a.optional), (1, "string $path = ''", true));
        assert_eq!(a.value, Some(Value::Str(String::new())));
        let (_, a) = p("Parameter #2 [ <optional> array $opts = [] ]");
        assert_eq!((a.render().as_str(), &a.value), ("array $opts = []", &Some(Value::Arr(Vec::new()))));
        let (_, a) = p("Parameter #2 [ <optional> bool $force = true ]");
        assert_eq!(a.value, Some(Value::Bool(true)));
        let (_, a) = p("Parameter #5 [ <optional> int $depth = 0 ]");
        assert_eq!(a.value, Some(Value::Int(0)));
        let (_, a) = p("Parameter #1 [ <optional> ?array $query = NULL ]");
        assert_eq!((a.ty.as_str(), &a.value), ("?array", &Some(Value::Null)));
        let (_, a) = p("Parameter #0 [ <required> $a ]");
        assert_eq!((a.name.as_str(), a.ty.as_str(), a.optional), ("a", "", false));
        let (_, a) = p("Parameter #12 [ <optional> $arr = ['x' => [1, 2], 'y' => NULL, 5 => true] ]");
        assert_eq!(a.value.as_ref().map(json::encode).as_deref(), Some(r#"{"x":[1,2],"y":null,"5":true}"#));
        let (_, a) = p("Parameter #14 [ <optional> $const = self::KEEP ]");
        assert_eq!((a.default.as_str(), &a.value, a.optional), ("self::KEEP", &None, true));
        let (_, a) = p("Parameter #20 [ <optional> array|string $names = 'x' ]");
        assert_eq!((a.ty.as_str(), &a.value), ("array|string", &Some(Value::Str("x".into()))));
        let (_, a) = p("Parameter #22 [ <optional> &$ref = NULL ]");
        assert_eq!((a.name.as_str(), a.ty.as_str()), ("ref", ""));
        let (_, a) = p("Parameter #23 [ <optional> ...$rest ]");
        assert!(a.variadic && a.optional && a.name == "rest" && a.default.is_empty());
        let (_, a) = p("Parameter #1 [ <optional> string ...$more ]");
        assert!(a.variadic && a.ty == "string");
        let (_, a) = p("Parameter #0 [ <required> array &$out ]");
        assert_eq!((a.name.as_str(), a.ty.as_str()), ("out", "array"));
        // a default with spaces is kept exactly
        let (_, a) = p("Parameter #3 [ <optional> string $sep = 'a  b' ]");
        assert_eq!(a.value, Some(Value::Str("a  b".into())));

        for not in ["string $a", "Parameter #x [ <required> $a ]", "Parameter #0 [ <maybe> $a ]", "Parameter #0 [ <required> a ]", "primary domain"] {
            assert!(param_from_reflection(not).is_none(), "{}", not);
        }
    }

    #[test]
    fn reflected_parameters_decide() {
        // names, order and defaults come from the parameters, not from the signature
        let v = json::parse(
            r#"{"file_copy":{"doc":"/**\n * Copy\n * @param string $dest where to\n */","parameters":{"1":"Parameter #1 [ <required> string $dest ]","0":"Parameter #0 [ <required> string $source ]","2":"Parameter #2 [ <optional> bool $force = true ]"},"min":2,"max":3,"return":"bool","signature":"file_copy(string $source,string $dest,[bool $force])"}}"#,
        )
        .unwrap();
        let c = &parse_command_info(&v, None, &|_, _| false)[0];
        let shown: Vec<String> = c.params.iter().map(Param::render).collect();
        assert_eq!(shown, ["string $source", "string $dest", "bool $force = true"]);
        assert_eq!(c.params[2].value, Some(Value::Bool(true)));
        assert_eq!(c.params[1].doc, "where to");
    }

    #[test]
    fn bracket_signature() {
        let (p, ret) = parse_signature("admin_collect([array $params,[array $query,[array $sites]]])");
        assert_eq!(ret, "");
        let shown: Vec<(String, bool)> = p.iter().map(|p| (p.render(), p.optional)).collect();
        assert_eq!(
            shown,
            [("array $params".to_string(), true), ("array $query".to_string(), true), ("array $sites".to_string(), true)]
        );
        let (p, _) = parse_signature("wordpress_install(string $hostname,[string $path,[array $opts]])");
        let shown: Vec<(String, bool)> = p.iter().map(|p| (p.render(), p.optional)).collect();
        assert_eq!(
            shown,
            [("string $hostname".to_string(), false), ("string $path".to_string(), true), ("array $opts".to_string(), true)]
        );
        let (p, _) = parse_signature("scope_set(string $name,[...$val])");
        assert!(p.len() == 2 && p[1].variadic && p[1].name == "val");
        assert!(p.iter().all(|p| p.value.is_none()));
        // without parameters to go by, the signature gives names and order only
        let v = json::parse(r#"{"min":1,"max":3,"signature":"wordpress_install(string $hostname,[string $path,[array $opts]])"}"#).unwrap();
        let c = build_cmd("wordpress", "install", &v);
        assert_eq!(c.params.len(), 3);
        assert!(!c.params[0].optional && c.params[1].optional && c.params[1].value.is_none());
    }

    #[test]
    fn info_multi_keyed() {
        let v = json::parse(
            r#"{"admin_add_site":{"doc":"Add a site\n\n@param string $domain primary domain","parameters":{"domain":"primary domain","opts":"options"},"min":1,"max":2,"return":"bool","signature":"admin_add_site(string $domain, array $opts = [])"}}"#,
        )
        .unwrap();
        let cmds = parse_command_info(&v, None, &|_, _| false);
        assert_eq!(cmds.len(), 1);
        let c = &cmds[0];
        assert_eq!((c.module.as_str(), c.func.as_str()), ("admin", "add_site"));
        assert_eq!(c.doc, "Add a site");
        assert_eq!((c.min, c.max), (Some(1), Some(2)));
        assert_eq!(c.params.len(), 2);
        assert_eq!(c.params[0].doc, "primary domain");
        assert!(c.params[1].optional);
        assert_eq!(c.ret, "bool");
    }

    #[test]
    fn info_single_needs_hint() {
        let v = json::parse(r#"{"doc":"Version","parameters":[],"min":0,"max":1,"return":"string","signature":"(bool $full = false): string"}"#).unwrap();
        assert!(parse_command_info(&v, None, &|_, _| false).is_empty());
        let cmds = parse_command_info(&v, Some(("misc", "cp_version")), &|_, _| false);
        assert_eq!(cmds[0].display(), "misc:cp-version");
        assert_eq!(cmds[0].params[0].ty, "bool");
    }

    #[test]
    fn info_grouped_and_docblock_params() {
        let v = json::parse(
            r#"{"file":{"stat":{"doc":"/**\n * Stat a file\n *\n * @param string $file path to stat\n * @return array\n */","parameters":["string $file"],"min":1,"max":1,"signature":"stat(string $file): array"}}}"#,
        )
        .unwrap();
        let cmds = parse_command_info(&v, None, &|_, _| false);
        assert_eq!(cmds[0].display(), "file:stat");
        assert_eq!(cmds[0].doc, "Stat a file");
        assert_eq!(cmds[0].params[0].doc, "path to stat");
        assert_eq!(cmds[0].ret, "array");
    }

    #[test]
    fn info_without_signature_uses_parameters_and_min() {
        let v = json::parse(r#"{"web_x":{"doc":"d","parameters":{"$a":"first","$b":"second"},"min":1,"max":2,"return":"bool"}}"#).unwrap();
        let c = &parse_command_info(&v, None, &|_, _| false)[0];
        assert_eq!(c.params.len(), 2);
        assert_eq!(c.params[0].name, "a");
        assert!(!c.params[0].optional && c.params[1].optional);
    }

    #[test]
    fn roundtrip_and_scan() {
        let mut cat = Catalog { generated: 42, info_complete: true, context: "admin".into(), ..Default::default() };
        cat.add_name("admin", "get_domains");
        cat.add_name("misc", "cp_version");
        let v = json::parse(r#"{"doc":"Add\ta site","signature":"admin_add_site(string $domain, array $opts = []): bool","min":1,"max":2}"#).unwrap();
        cat.apply(build_cmd("admin", "add_site", &v));
        let text = cat.serialize();
        assert!(valid_index(&text));

        let back = Catalog::parse(&text).unwrap();
        assert_eq!(back.generated, 42);
        assert!(back.info_complete);
        assert_eq!(back.cmds.len(), 3);
        assert_eq!(back.cmds[&("admin".to_string(), "add_site".to_string())].params.len(), 2);

        assert_eq!(scan_module_counts(&text), [("admin", 2), ("misc", 1)]);
        let fns = scan_functions(&text, "admin");
        assert_eq!(fns, [("add_site", "Add a site"), ("get_domains", "")]);
        assert!(scan_functions(&text, "adm").is_empty());
        let c = scan_lookup(&text, "admin", "add_site").unwrap();
        assert_eq!(c.params[1].default, "[]");
        assert_eq!(c.params[1].value, Some(Value::Arr(Vec::new())));
        assert_eq!(c.params[0].value, None);
        assert!(scan_lookup(&text, "admin", "add").is_none());
        assert!(scan_lookup(&text, "misc", "cp_version").unwrap().params.is_empty());
    }
}
