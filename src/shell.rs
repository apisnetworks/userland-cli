//! Shell-line tokenizer and quoting.
//!
//! bash hands a completion function the raw line (`COMP_LINE`) and cursor
//! offset (`COMP_POINT`).  Its own word splitting breaks on every character
//! in `COMP_WORDBREAKS` -- which includes `:` and `=` -- so `admin:add` reaches
//! a completion function as three words.  Instead of stitching those back
//! together in bash, the broker tokenizes the line itself and then works out
//! which part of the current word readline is going to replace:
//!
//! * inside an unclosed quote readline replaces everything after the quote;
//! * otherwise it replaces everything after the last *unquoted* word-break
//!   character.
//!
//! `Cur::strip` is the length of the already-typed prefix that readline keeps
//! and that therefore has to be removed from every candidate.

pub const DEFAULT_WORDBREAKS: &str = " \t\n\"'@><=;|&(:";

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Cur {
    /// Unquoted text of the word under the cursor, up to the cursor.
    pub value: String,
    /// Byte length of the prefix of `value` that readline will NOT replace.
    pub strip: usize,
    /// Quote character still open at the cursor, if any.
    pub quote: Option<char>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Line {
    /// Completed words of the current simple command, before the cursor.
    pub words: Vec<String>,
    pub cur: Cur,
}

/// Tokenize `input` (the line up to the cursor).
pub fn parse(input: &str, wordbreaks: &str) -> Line {
    tokenize(input, wordbreaks).0
}

/// All words of the current simple command, including a trailing partial one.
pub fn words(input: &str) -> Vec<String> {
    let (mut line, in_word) = tokenize(input, "");
    if in_word {
        line.words.push(line.cur.value);
    }
    line.words
}

/// Returns the parsed line and whether the cursor sits inside a word (as
/// opposed to after whitespace); an empty quoted string `''` counts as a word.
fn tokenize(input: &str, wordbreaks: &str) -> (Line, bool) {
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut strip = 0usize;
    let mut quote: Option<char> = None;
    let mut quote_at = 0usize;
    let mut it = input.chars().peekable();

    while let Some(c) = it.next() {
        match quote {
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                } else {
                    cur.push(c);
                }
            }
            Some(_) => match c {
                '"' => quote = None,
                '\\' => match it.peek().copied() {
                    Some(n) if matches!(n, '$' | '`' | '"' | '\\' | '\n') => {
                        it.next();
                        if n != '\n' {
                            cur.push(n);
                        }
                    }
                    _ => cur.push('\\'),
                },
                _ => cur.push(c),
            },
            None => match c {
                ' ' | '\t' | '\n' => {
                    if in_word {
                        words.push(std::mem::take(&mut cur));
                        in_word = false;
                    }
                    strip = 0;
                }
                '\\' => {
                    if let Some(n) = it.next() {
                        if n != '\n' {
                            cur.push(n);
                        }
                        in_word = true;
                    }
                }
                '\'' | '"' => {
                    quote = Some(c);
                    quote_at = cur.len();
                    in_word = true;
                }
                // A new simple command starts here; forget what came before.
                ';' | '|' | '&' | '(' | ')' | '`' => {
                    words.clear();
                    cur.clear();
                    in_word = false;
                    strip = 0;
                }
                '<' | '>' => {
                    if in_word {
                        words.push(std::mem::take(&mut cur));
                        in_word = false;
                    }
                    strip = 0;
                }
                _ => {
                    cur.push(c);
                    in_word = true;
                    if wordbreaks.contains(c) {
                        strip = cur.len();
                    }
                }
            },
        }
    }

    let (strip, quote) = match quote {
        Some(q) => (quote_at, Some(q)),
        None => (strip, None),
    };
    (Line { words, cur: Cur { value: cur, strip, quote } }, in_word)
}

/// Quote `s` so that it is inserted literally.
///
/// `word_start` tells whether `s` begins the shell word (only then do `~`
/// and `#` need protecting).
pub fn escape(s: &str, quote: Option<char>, word_start: bool) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    match quote {
        Some('\'') => {
            for c in s.chars() {
                if c == '\'' {
                    out.push_str("'\\''");
                } else {
                    out.push(c);
                }
            }
        }
        Some(_) => {
            for c in s.chars() {
                if matches!(c, '"' | '$' | '`' | '\\') {
                    out.push('\\');
                }
                out.push(c);
            }
        }
        None => {
            for (i, c) in s.chars().enumerate() {
                let special = matches!(
                    c,
                    ' ' | '\t' | '\\' | '\'' | '"' | '$' | '`' | '&' | '|' | ';' | '<' | '>' | '('
                        | ')' | '*' | '?' | '[' | ']' | '{' | '}' | '!'
                ) || (i == 0 && word_start && matches!(c, '#' | '~'));
                if special {
                    out.push('\\');
                }
                out.push(c);
            }
        }
    }
    out
}

/// `NAME=value` environment assignment prefix?
pub fn is_assignment(word: &str) -> bool {
    match word.find('=') {
        Some(i) if i > 0 => {
            let name = &word[..i];
            let mut chars = name.chars();
            let first = chars.next().unwrap();
            (first.is_ascii_alphabetic() || first == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Line {
        parse(s, DEFAULT_WORDBREAKS)
    }

    #[test]
    fn plain_words() {
        let l = p("cpcmd -o json adm");
        assert_eq!(l.words, ["cpcmd", "-o", "json"]);
        assert_eq!(l.cur.value, "adm");
        assert_eq!(l.cur.strip, 0);
        assert_eq!(l.cur.quote, None);
    }

    #[test]
    fn trailing_space_starts_empty_word() {
        let l = p("cpcmd admin:add-site ");
        assert_eq!(l.words, ["cpcmd", "admin:add-site"]);
        assert_eq!(l.cur.value, "");
        assert_eq!(l.cur.strip, 0);
    }

    #[test]
    fn colon_and_equals_break_words_for_readline() {
        let l = p("cpcmd admin:ad");
        assert_eq!(l.cur.value, "admin:ad");
        assert_eq!(l.cur.strip, "admin:".len());
        let l = p("cpcmd --output=js");
        assert_eq!(l.cur.value, "--output=js");
        assert_eq!(l.cur.strip, "--output=".len());
    }

    #[test]
    fn colon_removed_from_wordbreaks() {
        let l = parse("cpcmd admin:ad", " \t\n\"'@><=;|&(");
        assert_eq!(l.cur.strip, 0);
    }

    #[test]
    fn open_quotes() {
        let l = p("cpcmd 'admin:ad");
        assert_eq!(l.cur.value, "admin:ad");
        assert_eq!(l.cur.strip, 0);
        assert_eq!(l.cur.quote, Some('\''));
        let l = p("cpcmd file:stat \"/var/www/my dir/f");
        assert_eq!(l.words, ["cpcmd", "file:stat"]);
        assert_eq!(l.cur.value, "/var/www/my dir/f");
        assert_eq!(l.cur.quote, Some('"'));
        let l = p("cpcmd --output='js");
        assert_eq!(l.cur.value, "--output=js");
        assert_eq!(l.cur.strip, "--output=".len());
    }

    #[test]
    fn closed_quotes_hide_wordbreaks() {
        let l = p("cpcmd 'admin:add-site'");
        assert_eq!(l.cur.value, "admin:add-site");
        assert_eq!(l.cur.strip, 0);
        assert_eq!(l.cur.quote, None);
        let l = p("cpcmd a '[k:v]' b");
        assert_eq!(l.words, ["cpcmd", "a", "[k:v]"]);
        assert_eq!(l.cur.value, "b");
    }

    #[test]
    fn backslash_escapes() {
        let l = p("cpcmd file:stat /var/my\\ dir/f");
        assert_eq!(l.cur.value, "/var/my dir/f");
        assert_eq!(l.cur.strip, 0);
        let l = p("cpcmd a\\:b");
        assert_eq!(l.cur.value, "a:b");
        assert_eq!(l.cur.strip, 0);
    }

    #[test]
    fn command_separators_reset() {
        let l = p("echo hi; DEBUG=1 cpcmd -o x mis");
        assert_eq!(l.words, ["DEBUG=1", "cpcmd", "-o", "x"]);
        assert_eq!(l.cur.value, "mis");
        let l = p("echo $(cpcmd adm");
        assert_eq!(l.words, ["cpcmd"]);
    }

    #[test]
    fn all_words() {
        assert_eq!(words("cpcmd -o json x"), ["cpcmd", "-o", "json", "x"]);
        assert_eq!(words("cpcmd -o json "), ["cpcmd", "-o", "json"]);
        assert_eq!(words("cpcmd ''"), ["cpcmd", ""]);
    }

    #[test]
    fn escaping() {
        assert_eq!(escape("my file", None, true), "my\\ file");
        assert_eq!(escape("~x#y", None, true), "\\~x#y");
        assert_eq!(escape("~x", None, false), "~x");
        assert_eq!(escape("a'b", Some('\''), true), "a'\\''b");
        assert_eq!(escape("a$b\"c", Some('"'), true), "a\\$b\\\"c");
        assert_eq!(escape("a:b=c@d", None, true), "a:b=c@d");
    }

    #[test]
    fn assignments() {
        assert!(is_assignment("DEBUG=1"));
        assert!(is_assignment("_X9=a=b"));
        assert!(!is_assignment("--output=json"));
        assert!(!is_assignment("=x"));
        assert!(!is_assignment("9A=1"));
    }
}
