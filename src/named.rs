//! Named arguments: `--name=value` after the command.
//!
//! ```text
//! cpcmd file:copy /var/www/html /var/www/backup true true false 1
//! cpcmd file:copy --source=/var/www/html --dest=/var/www/backup --depth=1
//! ```
//!
//! The API is positional, so names are resolved here against the command's
//! signature.  A named value goes to its parameter's position; positional
//! values fill positions from the left, wherever they stand on the line; a
//! parameter left out in front of one that is given is sent with its
//! declared default.

use crate::backend::Arg;
use crate::catalog::{Cmd, Param};

/// One word after the command.
#[derive(Debug, PartialEq)]
pub enum Word<'a> {
    Positional(&'a [u8]),
    Named { name: &'a str, value: &'a [u8] },
}

/// Split `--name=value`.  The name is an identifier, in which `-` may be
/// written for `_`; anything else (`--`, `--flag`, `-x=1`, `--5=x`) is not a
/// named argument.
pub fn split_named(word: &[u8]) -> Option<(&str, &[u8])> {
    let rest = word.strip_prefix(b"--")?;
    let eq = rest.iter().position(|b| *b == b'=')?;
    let name = &rest[..eq];
    let first = *name.first()?;
    let ident = (first.is_ascii_alphabetic() || first == b'_')
        && name.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-');
    if !ident {
        return None;
    }
    Some((std::str::from_utf8(name).ok()?, &rest[eq + 1..]))
}

/// Classify the words after the command.  The first bare `--` is dropped
/// and makes everything after it positional.
pub fn words<S: AsRef<[u8]>>(args: &[S]) -> Vec<Word<'_>> {
    let mut out = Vec::with_capacity(args.len());
    let mut literal = false;
    for a in args {
        let a = a.as_ref();
        if literal {
            out.push(Word::Positional(a));
        } else if a == b"--" {
            literal = true;
        } else if let Some((name, value)) = split_named(a) {
            out.push(Word::Named { name, value });
        } else {
            out.push(Word::Positional(a));
        }
    }
    out
}

pub fn any_named(words: &[Word]) -> bool {
    words.iter().any(|w| matches!(w, Word::Named { .. }))
}

/// What the words typed so far supply, for the completer.
#[derive(Debug, Default, PartialEq)]
pub struct Seen {
    /// Number of positional values.
    pub positional: usize,
    /// Names given, as typed.
    pub named: Vec<String>,
    /// A bare `--` was typed: no more names.
    pub literal: bool,
}

pub fn seen<S: AsRef<[u8]>>(args: &[S]) -> Seen {
    let mut s = Seen { literal: args.iter().any(|a| a.as_ref() == b"--"), ..Default::default() };
    for w in words(args) {
        match w {
            Word::Positional(_) => s.positional += 1,
            Word::Named { name, .. } => s.named.push(name.to_string()),
        }
    }
    s
}

/// Parameters that take one value each; a variadic one, always last, takes
/// whatever positional values remain.
pub fn fixed(cmd: &Cmd) -> &[Param] {
    let n = cmd.params.iter().position(|p| p.variadic).unwrap_or(cmd.params.len());
    &cmd.params[..n]
}

/// Index of the parameter `name` refers to: exact, with `-` for `_`, then
/// regardless of case if that leaves no doubt.
pub fn find_param(cmd: &Cmd, name: &str) -> Option<usize> {
    let want = name.replace('-', "_");
    if let Some(i) = cmd.params.iter().position(|p| p.name == want) {
        return Some(i);
    }
    let mut loose = cmd.params.iter().enumerate().filter(|(_, p)| p.name.eq_ignore_ascii_case(&want));
    match (loose.next(), loose.next()) {
        (Some((i, _)), None) => Some(i),
        _ => None,
    }
}

/// Edit distance in which swapping two neighbouring letters counts once.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let change = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + change);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

fn unknown(cmd: &Cmd, name: &str) -> String {
    let label = cmd.display();
    let names: Vec<&str> = fixed(cmd).iter().map(|p| p.name.as_str()).collect();
    if names.is_empty() {
        return format!("{} has no parameter named \"{}\": it takes no named arguments", label, name);
    }
    let want = name.replace('-', "_").to_ascii_lowercase();
    let close = names
        .iter()
        .map(|n| (distance(&want, &n.to_ascii_lowercase()), *n))
        .filter(|(d, n)| *d <= 2 && *d < n.len())
        .min_by_key(|(d, _)| *d);
    let hint = close.map(|(_, n)| format!(" (did you mean --{}?)", n)).unwrap_or_default();
    let all: Vec<String> = names.iter().map(|n| format!("--{}", n)).collect();
    format!("{} has no parameter named \"{}\"{}; it takes {}", label, name, hint, all.join(", "))
}

/// Turn the words after the command into the positional argument list.
pub fn bind(cmd: &Cmd, words: &[Word]) -> Result<Vec<Arg>, String> {
    let label = cmd.display();
    if !cmd.has_info {
        return Err(format!("named arguments need the signature of {}, which the panel did not supply", label));
    }
    let params = fixed(cmd);
    let mut slots: Vec<Option<Arg>> = vec![None; params.len()];
    let mut by_name = vec![false; params.len()];
    let mut extra: Vec<Arg> = Vec::new();
    let mut positional = 0usize;
    let twice = |i: usize| {
        format!("{}: ${} is given twice, as argument {} and as --{}", label, params[i].name, i + 1, params[i].name)
    };
    for w in words {
        match w {
            Word::Positional(value) => {
                match slots.get_mut(positional) {
                    Some(slot) if slot.is_some() => return Err(twice(positional)),
                    Some(slot) => *slot = Some(Arg::Cli(value.to_vec())),
                    None => extra.push(Arg::Cli(value.to_vec())),
                }
                positional += 1;
            }
            Word::Named { name, value } => {
                let i = find_param(cmd, name).ok_or_else(|| unknown(cmd, name))?;
                if i >= params.len() {
                    return Err(format!(
                        "{}: ${} takes the remaining positional arguments and cannot be given by name",
                        label, cmd.params[i].name
                    ));
                }
                if by_name[i] {
                    return Err(format!("{}: --{} is given twice", label, params[i].name));
                }
                if slots[i].is_some() {
                    return Err(twice(i));
                }
                slots[i] = Some(Arg::Cli(value.to_vec()));
                by_name[i] = true;
            }
        }
    }

    // Everything up to the last value given has to be sent.
    let last = if extra.is_empty() { slots.iter().rposition(Option::is_some).map_or(0, |i| i + 1) } else { params.len() };
    let mut out = Vec::with_capacity(last + extra.len());
    for (i, (slot, p)) in slots.into_iter().zip(params).enumerate() {
        match slot {
            Some(arg) => out.push(arg),
            None if !p.optional => {
                return Err(format!(
                    "{}: missing required argument ${} (argument {} or --{}=...)",
                    label,
                    p.name,
                    i + 1,
                    p.name
                ));
            }
            None if i >= last => {}
            None => {
                let value = p.value.clone().ok_or_else(|| {
                    let why = match p.default.is_empty() {
                        true => "the panel's signature does not show its default".to_string(),
                        false => format!("its default ({}) is not a plain value", p.default),
                    };
                    format!("{}: ${} cannot be left out here: {}; give --{}=... as well", label, p.name, why, p.name)
                })?;
                out.push(Arg::Value(value));
            }
        }
    }
    out.extend(extra);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::beacon;
    use crate::catalog;
    use crate::json;

    fn cmd(name: &str, signature: &str) -> Cmd {
        let (module, func) = catalog::split_command(name).unwrap();
        let (params, ret) = catalog::parse_signature(&format!("f({})", signature));
        Cmd { module, func, has_info: true, ret, params, ..Default::default() }
    }

    /// The positional command line `line` resolves to, one word per element.
    fn resolve(c: &Cmd, line: &[&str]) -> Result<Vec<String>, String> {
        let args = bind(c, &words(line))?;
        Ok(args.iter().map(|a| String::from_utf8(a.to_cli().unwrap()).unwrap()).collect())
    }

    fn file_copy() -> Cmd {
        cmd(
            "file:copy",
            "string $source, string $dest, bool $force = true, bool $recursive = true, bool $prune = false, int $depth = 0",
        )
    }

    #[test]
    fn recognises_named_words() {
        assert_eq!(split_named(b"--depth=1"), Some(("depth", &b"1"[..])));
        assert_eq!(split_named(b"--opts=[empty:1]"), Some(("opts", &b"[empty:1]"[..])));
        assert_eq!(split_named(b"--path="), Some(("path", &b""[..])));
        assert_eq!(split_named(b"--a=b=c"), Some(("a", &b"b=c"[..])));
        assert_eq!(split_named(b"--dry-run=1"), Some(("dry-run", &b"1"[..])));
        for not in ["--", "--force", "-d=1", "--=x", "--5=x", "--a b=1", "a--b=1", "---x=1", "--é=1", ""] {
            assert_eq!(split_named(not.as_bytes()), None, "{}", not);
        }
    }

    #[test]
    fn double_dash_ends_names() {
        let line = ["a", "--x=1", "--", "--y=2", "--"];
        assert_eq!(
            words(&line),
            [
                Word::Positional(b"a"),
                Word::Named { name: "x", value: b"1" },
                Word::Positional(b"--y=2"),
                Word::Positional(b"--"),
            ]
        );
        assert_eq!(seen(&line), Seen { positional: 3, named: vec!["x".into()], literal: true });
        assert_eq!(seen(&["--x=1", "b"]), Seen { positional: 1, named: vec!["x".into()], literal: false });
    }

    #[test]
    fn the_examples() {
        // cpcmd wordpress:install domain.com '' '[empty:1]'
        let wp = cmd("wordpress:install", "string $domain, string $path = '', array $opts = []");
        assert_eq!(resolve(&wp, &["--opts=[empty:1]", "--domain=domain.com"]).unwrap(), ["domain.com", "", "[empty:1]"]);

        // cpcmd admin:kill-site site12
        let kill = cmd("admin:kill-site", "string $site");
        assert_eq!(resolve(&kill, &["--site=site12"]).unwrap(), ["site12"]);

        // cpcmd file:copy /var/www/html /var/www/backup true true false 1
        assert_eq!(
            resolve(&file_copy(), &["--source=/var/www/html", "--dest=/var/www/backup", "--depth=1"]).unwrap(),
            ["/var/www/html", "/var/www/backup", "true", "true", "false", "1"]
        );
    }

    #[test]
    fn mixing_positions_and_names() {
        let c = file_copy();
        let want = ["/a", "/b", "true", "false"];
        assert_eq!(resolve(&c, &["/a", "/b", "--recursive=false"]).unwrap(), want);
        assert_eq!(resolve(&c, &["--recursive=false", "/a", "/b"]).unwrap(), want);
        assert_eq!(resolve(&c, &["/a", "--recursive=false", "/b"]).unwrap(), want);
        assert_eq!(resolve(&c, &["--dest=/b", "/a", "--recursive=false"]).unwrap(), want);
        // nothing is sent past the last value given
        assert_eq!(resolve(&c, &["--dest=/b", "--source=/a"]).unwrap(), ["/a", "/b"]);
        assert_eq!(resolve(&c, &["/a", "/b"]).unwrap(), ["/a", "/b"]);
    }

    #[test]
    fn names_are_forgiving_about_spelling_only() {
        let c = cmd("x:y", "string $mSrvcType, bool $dry_run = false, int $n = 1");
        assert_eq!(resolve(&c, &["--msrvctype=a", "--dry-run=true"]).unwrap(), ["a", "true"]);
        assert_eq!(resolve(&c, &["--mSrvcType=a", "--dry_run=true"]).unwrap(), ["a", "true"]);
        // no abbreviations
        assert!(resolve(&c, &["--mSrvc=a"]).is_err());
        // case decides when it has to
        let c = cmd("x:y", "$a, $A = 1");
        assert_eq!(resolve(&c, &["--A=2", "--a=1"]).unwrap(), ["1", "2"]);
    }

    #[test]
    fn what_is_refused() {
        let c = file_copy();
        let err = |line: &[&str]| resolve(&c, line).unwrap_err();
        assert_eq!(
            err(&["--source=/a", "--dest=/b", "--depht=1"]),
            "file:copy has no parameter named \"depht\" (did you mean --depth?); \
             it takes --source, --dest, --force, --recursive, --prune, --depth"
        );
        assert_eq!(err(&["--depth=1", "--source=/a", "--depth=2"]), "file:copy: --depth is given twice");
        assert_eq!(err(&["/a", "--source=/b"]), "file:copy: $source is given twice, as argument 1 and as --source");
        assert_eq!(err(&["--source=/b", "/a"]), "file:copy: $source is given twice, as argument 1 and as --source");
        assert_eq!(
            err(&["--depth=1", "--source=/a"]),
            "file:copy: missing required argument $dest (argument 2 or --dest=...)"
        );
        assert_eq!(err(&["--force=false"]), "file:copy: missing required argument $source (argument 1 or --source=...)");
        assert!(resolve(&cmd("common:whoami", ""), &["--x=1"]).unwrap_err().contains("takes no named arguments"));

        let mut bare = file_copy();
        bare.has_info = false;
        assert!(resolve(&bare, &["--source=/a"]).unwrap_err().contains("need the signature"));
    }

    #[test]
    fn defaults_that_cannot_be_sent() {
        let c = cmd("x:y", "$a, $mode = self::MODE_FAST, $b = 2, $c = null");
        assert_eq!(
            resolve(&c, &["--a=1", "--b=3"]).unwrap_err(),
            "x:y: $mode cannot be left out here: its default (self::MODE_FAST) is not a plain value; give --mode=... as well"
        );
        // fine as long as it is not skipped over
        assert_eq!(resolve(&c, &["--a=1"]).unwrap(), ["1"]);
        assert_eq!(resolve(&c, &["--a=1", "--mode=x", "--c=4"]).unwrap(), ["1", "x", "2", "4"]);

        // optional according to `min`, but no default to be seen
        let mut c = cmd("x:y", "$a, $b, $c");
        c.params[1].optional = true;
        c.params[2].optional = true;
        assert!(resolve(&c, &["--a=1", "--c=3"]).unwrap_err().contains("does not show its default"));
    }

    #[test]
    fn variadic_parameters() {
        let c = cmd("scope:set", "string $name, $flag = false, ...$val");
        assert_eq!(resolve(&c, &["--name=cp.debug"]).unwrap(), ["cp.debug"]);
        // extra values need everything before them
        assert_eq!(resolve(&c, &["a", "true", "x", "y"]).unwrap(), ["a", "true", "x", "y"]);
        assert_eq!(resolve(&c, &["--flag=true", "a"]).unwrap(), ["a", "true"]);
        assert!(resolve(&c, &["--val=1", "a"]).unwrap_err().contains("cannot be given by name"));
        // more values than parameters are passed on for the panel to judge
        let c = cmd("x:y", "$a, $b = 1");
        assert_eq!(resolve(&c, &["--b=2", "p", "q", "r"]).unwrap_err(), "x:y: $b is given twice, as argument 2 and as --b");
        assert_eq!(resolve(&c, &["--a=2", "--", "--b=3"]).unwrap_err(), "x:y: $a is given twice, as argument 1 and as --a");
    }

    #[test]
    fn literal_after_double_dash() {
        let c = cmd("x:y", "$a, $b = 1");
        assert_eq!(resolve(&c, &["--b=2", "--", "--a=3"]).unwrap(), ["--a=3", "2"]);
    }

    #[test]
    fn defaults_are_sent_as_values() {
        let c = cmd(
            "x:y",
            "$a = '', $b = [], $c = null, $d = 10, $e = 1.5, $f = 'max', $g = '12', $h = 'true', $i = ['k' => [1, 2]], $z = 0",
        );
        let args = bind(&c, &words(&["--z=1"])).unwrap();
        let sent: Vec<String> = args.iter().map(|a| json::encode(&a.to_json().unwrap())).collect();
        assert_eq!(sent, ["\"\"", "[]", "null", "10", "1.5", "\"max\"", "\"12\"", "\"true\"", "{\"k\":[1,2]}", "1"]);
        // and as command-line words, for --dry-run: text that would
        // read back as something else is quoted
        let cli: Vec<String> = args.iter().map(|a| String::from_utf8(a.to_cli().unwrap()).unwrap()).collect();
        assert_eq!(cli, ["", "[]", "None", "10", "1.5", "max", "'12'", "'true'", "[k:[1,2]]", "1"]);
        for (word, arg) in cli.iter().zip(&args) {
            assert_eq!(beacon::arg_to_json(word.as_bytes()).unwrap(), arg.to_json().unwrap(), "{}", word);
        }
    }
}
