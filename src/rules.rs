//! Argument-completion rules: which value source applies to which parameter.
//!
//! One rule per line, three whitespace-separated columns:
//!
//! ```text
//! <command globs>   <argument selectors>   <sources>
//! ```
//!
//! * command globs: comma-separated, `*` and `?` wildcards, matched against
//!   `module:function-name` (underscores and hyphens are interchangeable);
//! * argument selectors: comma-separated parameter names (globs, without the
//!   `$`) or `#N` for the N-th argument;
//! * sources: one or more of the names below, joined with ` + `.
//!
//! The first matching rule wins; user rules are consulted before the
//! built-in ones.

use crate::config::Config;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Extract {
    /// Keys of a keyed map, values of a list.
    Auto,
    Keys,
    Values,
}

impl Extract {
    pub fn as_str(self) -> &'static str {
        match self {
            Extract::Auto => "auto",
            Extract::Keys => "keys",
            Extract::Values => "values",
        }
    }

    pub fn from_name(s: &str) -> Option<Extract> {
        match s {
            "auto" => Some(Extract::Auto),
            "keys" => Some(Extract::Keys),
            "values" => Some(Extract::Values),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Source {
    /// Files and directories.
    Paths,
    /// Directories only.
    Dirs,
    /// Scope names (`cpcmd scope:list`).
    Scopes,
    /// API command names.
    Commands,
    /// A fixed word list.
    Words(Vec<String>),
    /// The cached result of a read-only API call.
    Api { argv: Vec<String>, extract: Extract },
    /// Complete nothing (and skip the type-based fallback).
    Nothing,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Sel {
    Pos(usize),
    Name(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub cmds: Vec<String>,
    pub sels: Vec<Sel>,
    pub sources: Vec<Source>,
}

/// Shipped defaults.  Every API call named here appears in the ApisCP
/// documentation; anything less certain lives in `rules.example`.
pub const BUILTIN: &str = "\
# command(s)                                                         argument                   source(s)
scope:get,scope:set,scope:info,config:get,config:set,config:info      #1                         scopes
misc:list-commands,misc:command-info,misc:l,misc:i                    #1                         commands
mysql:*                                                               db,database,dbname         api:mysql:list-databases
mysql:*                                                               user,username              api:mysql:list-users|keys
file:*                                                                #1,path,file,src,dest,dst,*path,*file  paths
*                                                                     docroot,dir,directory,*dir dirs
";

/// `*` matches any run of characters, `?` exactly one.
pub fn glob(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn parse_source(s: &str) -> Result<Source, String> {
    let s = s.trim();
    match s {
        "paths" => return Ok(Source::Paths),
        "dirs" => return Ok(Source::Dirs),
        "scopes" => return Ok(Source::Scopes),
        "commands" => return Ok(Source::Commands),
        "none" => return Ok(Source::Nothing),
        _ => {}
    }
    if let Some(list) = s.strip_prefix("words:") {
        let words: Vec<String> =
            list.split(',').map(|w| w.trim().to_string()).filter(|w| !w.is_empty()).collect();
        return if words.is_empty() { Err("empty words: list".into()) } else { Ok(Source::Words(words)) };
    }
    if let Some(call) = s.strip_prefix("api:") {
        let (call, extract) = match call.rfind('|') {
            Some(i) => match Extract::from_name(call[i + 1..].trim()) {
                Some(e) => (&call[..i], e),
                None => (call, Extract::Auto),
            },
            None => (call, Extract::Auto),
        };
        let argv: Vec<String> = call.split_whitespace().map(String::from).collect();
        if argv.is_empty() || !argv[0].contains(':') {
            return Err(format!("api: needs module:function, got {:?}", call));
        }
        return Ok(Source::Api { argv, extract });
    }
    Err(format!("unknown source {:?}", s))
}

/// Parse rule text; malformed lines are reported, not fatal.
pub fn parse(text: &str) -> (Vec<Rule>, Vec<String>) {
    let mut rules = Vec::new();
    let mut errors = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut cols = line.splitn(2, char::is_whitespace);
        let cmds = cols.next().unwrap_or("");
        let rest = cols.next().unwrap_or("").trim_start();
        let mut cols = rest.splitn(2, char::is_whitespace);
        let sels = cols.next().unwrap_or("");
        let sources = cols.next().unwrap_or("").trim();
        if sels.is_empty() || sources.is_empty() {
            errors.push(format!("line {}: expected three columns", n + 1));
            continue;
        }
        let cmds: Vec<String> =
            cmds.split(',').filter(|c| !c.is_empty()).map(|c| c.replace('_', "-")).collect();
        let mut parsed_sels = Vec::new();
        let mut bad = false;
        for s in sels.split(',').filter(|s| !s.is_empty()) {
            if let Some(num) = s.strip_prefix('#') {
                match num.parse::<usize>() {
                    Ok(v) if v > 0 => parsed_sels.push(Sel::Pos(v)),
                    _ => {
                        errors.push(format!("line {}: bad position {:?}", n + 1, s));
                        bad = true;
                    }
                }
            } else {
                parsed_sels.push(Sel::Name(s.trim_start_matches('$').to_ascii_lowercase()));
            }
        }
        let mut parsed_sources = Vec::new();
        for s in sources.split(" + ") {
            match parse_source(s) {
                Ok(src) => parsed_sources.push(src),
                Err(e) => {
                    errors.push(format!("line {}: {}", n + 1, e));
                    bad = true;
                }
            }
        }
        if !bad && !cmds.is_empty() && !parsed_sels.is_empty() {
            rules.push(Rule { cmds, sels: parsed_sels, sources: parsed_sources });
        }
    }
    (rules, errors)
}

/// A rules file is trusted only if its owner is root or the current user and
/// nobody else can write to it: rules can name API calls that run on TAB.
fn trusted(path: &Path, euid: u32) -> bool {
    match std::fs::metadata(path) {
        Ok(md) => md.is_file() && (md.uid() == 0 || md.uid() == euid) && md.mode() & 0o022 == 0,
        Err(_) => false,
    }
}

pub fn user_files(cfg: &Config) -> Vec<PathBuf> {
    if let Some(p) = &cfg.rules {
        return vec![p.clone()];
    }
    let mut v = Vec::new();
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        v.push(PathBuf::from(x).join("cpcmd/rules"));
    } else if let Some(h) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        v.push(PathBuf::from(h).join(".config/cpcmd/rules"));
    }
    v.push(PathBuf::from("/etc/cpcmd/rules"));
    v
}

/// Rules from one user file, or `None` if it is absent or not trusted.
pub fn load_file(cfg: &Config, file: &Path) -> Option<Vec<Rule>> {
    if !trusted(file, cfg.euid) {
        return None;
    }
    std::fs::read_to_string(file).ok().map(|text| parse(&text).0)
}

/// User rules (if any, and trusted) followed by the built-ins.
pub fn load(cfg: &Config) -> Vec<Rule> {
    let mut rules = Vec::new();
    for file in user_files(cfg) {
        rules.extend(load_file(cfg, &file).unwrap_or_default());
    }
    rules.extend(parse(BUILTIN).0);
    rules
}

/// First rule matching `command` (`module:function-name`), the 1-based
/// argument position and the lower-cased parameter name (may be empty).
pub fn find<'a>(rules: &'a [Rule], command: &str, pos: usize, pname: &str) -> Option<&'a Rule> {
    let command = command.replace('_', "-");
    rules.iter().find(|r| {
        r.cmds.iter().any(|c| glob(c, &command))
            && r.sels.iter().any(|s| match s {
                Sel::Pos(p) => *p == pos,
                Sel::Name(n) => !pname.is_empty() && glob(n, pname),
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globbing() {
        assert!(glob("*", "anything"));
        assert!(glob("mysql:*", "mysql:list-users"));
        assert!(!glob("mysql:*", "pgsql:list-users"));
        assert!(glob("*path", "logpath"));
        assert!(glob("a?c*e", "abcde"));
        assert!(!glob("a?c", "ac"));
        assert!(glob("*:get-*", "scope:get-x"));
    }

    #[test]
    fn builtin_parses_cleanly() {
        let (rules, errors) = parse(BUILTIN);
        assert!(errors.is_empty(), "{:?}", errors);
        assert_eq!(rules.len(), 6);
    }

    #[test]
    fn matching_and_precedence() {
        let (rules, _) = parse(BUILTIN);
        let r = find(&rules, "scope:set", 1, "name").unwrap();
        assert_eq!(r.sources, [Source::Scopes]);
        assert!(find(&rules, "scope:set", 2, "val").is_none());
        // mysql's $user is a database user, not a site user
        let r = find(&rules, "mysql:add_user", 1, "user").unwrap();
        assert!(matches!(&r.sources[0], Source::Api { argv, extract: Extract::Keys } if argv[0] == "mysql:list-users"));
        // nothing here knows the account's users or domains: no rule
        assert!(find(&rules, "user:delete", 1, "user").is_none());
        assert!(find(&rules, "wordpress:install", 1, "hostname").is_none());
        let r = find(&rules, "file:stat", 1, "file").unwrap();
        assert_eq!(r.sources, [Source::Paths]);
        // first argument of file:* even when the signature is unknown
        assert_eq!(find(&rules, "file:chown", 1, "").unwrap().sources, [Source::Paths]);
        assert_eq!(find(&rules, "file:copy", 2, "dest").unwrap().sources, [Source::Paths]);
        // a web app's $path is a URL path below the hostname, not a file
        assert!(find(&rules, "wordpress:install", 2, "path").is_none());
        let r = find(&rules, "aliases:add-domain", 2, "docroot").unwrap();
        assert_eq!(r.sources, [Source::Dirs]);
        assert!(find(&rules, "web:x", 1, "").is_none());
    }

    #[test]
    fn sources_and_errors() {
        let (rules, errors) = parse(
            "pgsql:*  db  api:pgsql:list-databases + words:template1\n\
             x:y  #2  api:common:get-service-value aliases aliases|values\n\
             bad line\n\
             a:b  #0  none\n\
             a:b  n  bogus\n\
             a:b  n  domains\n",
        );
        assert_eq!(rules.len(), 2);
        assert_eq!(errors.len(), 4);
        // the sources that read the host's account directories are gone
        assert_eq!(errors[3], "line 6: unknown source \"domains\"");
        assert_eq!(rules[0].sources.len(), 2);
        assert_eq!(
            rules[1].sources[0],
            Source::Api {
                argv: vec!["common:get-service-value".into(), "aliases".into(), "aliases".into()],
                extract: Extract::Values
            }
        );
        assert_eq!(rules[1].sels, [Sel::Pos(2)]);
    }
}
