//! Colour for the messages `cpcmd` prints: one per class of message.
//!
//! | class              |                 | SGR    |
//! |--------------------|-----------------|--------|
//! | FATAL, EXCEPTION   | bright bold red | `1;91` |
//! | ERROR              | red             | `31`   |
//! | WARNING            | yellow          | `33`   |
//! | INFO               | blue            | `34`   |
//! | SUCCESS            | green           | `32`   |
//! | REPORT, DEPRECATED | faint blue      | `2;34` |
//! | DEBUG              | faint           | `2`    |
//!
//! The label takes the colour and the text stays as the terminal has it,
//! except for DEBUG, where the whole line is faint.  REPORT and DEPRECATED
//! are INFO's blue made fainter.

/// `--color=WHEN`
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum When {
    /// When stderr is a terminal that takes colour.
    #[default]
    Auto,
    Yes,
    No,
}

impl When {
    pub const NAMES: &'static [&'static str] = &["auto", "yes", "no"];

    pub fn from_name(s: &str) -> Option<When> {
        match s.to_ascii_lowercase().as_str() {
            "auto" => Some(When::Auto),
            "yes" | "always" => Some(When::Yes),
            "no" | "never" => Some(When::No),
            _ => None,
        }
    }

    /// Whether to colour, given what the messages are written to.  `auto`
    /// wants a terminal, and yields to `NO_COLOR` and to `TERM=dumb`.
    pub fn enabled(self, terminal: bool, no_color: Option<&str>, term: Option<&str>) -> bool {
        match self {
            When::Yes => true,
            When::No => false,
            When::Auto => terminal && no_color.is_none_or_empty() && term != Some("dumb"),
        }
    }

    /// `enabled`, for this process's stderr and environment.
    pub fn for_stderr(self) -> bool {
        use std::io::IsTerminal;
        let var = |name: &str| std::env::var(name).ok();
        self.enabled(std::io::stderr().is_terminal(), var("NO_COLOR").as_deref(), var("TERM").as_deref())
    }
}

trait NoneOrEmpty {
    fn is_none_or_empty(&self) -> bool;
}

impl NoneOrEmpty for Option<&str> {
    fn is_none_or_empty(&self) -> bool {
        match self {
            Some(s) => s.is_empty(),
            None => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Class {
    Fatal,
    Error,
    Warning,
    Info,
    Success,
    Debug,
    /// REPORT and DEPRECATED: less than INFO.
    Minor,
}

const RESET: &str = "\x1b[0m";

impl Class {
    pub fn from_label(label: &str) -> Option<Class> {
        match label {
            "FATAL" | "EXCEPTION" => Some(Class::Fatal),
            "ERROR" => Some(Class::Error),
            "WARNING" => Some(Class::Warning),
            "INFO" => Some(Class::Info),
            "SUCCESS" => Some(Class::Success),
            "DEBUG" => Some(Class::Debug),
            "REPORT" | "DEPRECATED" => Some(Class::Minor),
            _ => None,
        }
    }

    /// The escape sequence that starts this class's colour.
    fn start(self) -> &'static str {
        match self {
            Class::Fatal => "\x1b[1;91m",
            Class::Error => "\x1b[31m",
            Class::Warning => "\x1b[33m",
            Class::Info => "\x1b[34m",
            Class::Success => "\x1b[32m",
            Class::Debug => "\x1b[2m",
            Class::Minor => "\x1b[2;34m",
        }
    }

    /// DEBUG recedes as a whole; the others mark their label.
    fn whole_line(self) -> bool {
        self == Class::Debug
    }
}

/// `head` is the label with its colon, `rest` what follows on the line.
fn painted(class: Class, head: &[u8], rest: &[u8]) -> Vec<u8> {
    let start = class.start().as_bytes();
    match class.whole_line() {
        true => [start, head, rest, RESET.as_bytes()].concat(),
        false => [start, head, RESET.as_bytes(), rest].concat(),
    }
}

/// One message: `LABEL: text`, coloured if `on`.
pub fn message(label: &str, text: &str, on: bool) -> String {
    let head = format!("{}:", label);
    let rest = format!(" {}", text);
    match Class::from_label(label).filter(|_| on) {
        Some(class) => String::from_utf8_lossy(&painted(class, head.as_bytes(), rest.as_bytes())).into_owned(),
        None => head + &rest,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn when() {
        assert_eq!(When::from_name("auto"), Some(When::Auto));
        assert_eq!(When::from_name("YES"), Some(When::Yes));
        assert_eq!(When::from_name("no"), Some(When::No));
        assert_eq!(When::from_name("always"), Some(When::Yes));
        assert_eq!(When::from_name("never"), Some(When::No));
        assert_eq!(When::from_name("maybe"), None);
        assert_eq!(When::default(), When::Auto);
        for name in When::NAMES {
            assert!(When::from_name(name).is_some());
        }

        // auto: a terminal, unless told otherwise
        assert!(When::Auto.enabled(true, None, Some("xterm-256color")));
        assert!(When::Auto.enabled(true, Some(""), None));
        assert!(!When::Auto.enabled(false, None, Some("xterm")));
        assert!(!When::Auto.enabled(true, Some("1"), Some("xterm")));
        assert!(!When::Auto.enabled(true, None, Some("dumb")));
        // yes and no mean it
        assert!(When::Yes.enabled(false, Some("1"), Some("dumb")));
        assert!(!When::No.enabled(true, None, Some("xterm")));
    }

    #[test]
    fn each_class() {
        assert_eq!(message("ERROR", "it broke", true), "\x1b[31mERROR:\x1b[0m it broke");
        assert_eq!(message("FATAL", "it burned", true), "\x1b[1;91mFATAL:\x1b[0m it burned");
        assert_eq!(message("WARNING", "careful", true), "\x1b[33mWARNING:\x1b[0m careful");
        assert_eq!(message("INFO", "fyi", true), "\x1b[34mINFO:\x1b[0m fyi");
        assert_eq!(message("SUCCESS", "done", true), "\x1b[32mSUCCESS:\x1b[0m done");
        // the whole line recedes
        assert_eq!(message("DEBUG", "3 ms", true), "\x1b[2mDEBUG: 3 ms\x1b[0m");
        // an exception is as bad as it gets
        assert_eq!(message("EXCEPTION", "boom", true), "\x1b[1;91mEXCEPTION:\x1b[0m boom");
        // fainter than INFO, in its colour
        assert_eq!(message("REPORT", "filed", true), "\x1b[2;34mREPORT:\x1b[0m filed");
        assert_eq!(message("DEPRECATED", "old call", true), "\x1b[2;34mDEPRECATED:\x1b[0m old call");
        // not a class
        assert_eq!(message("NOTE", "x", true), "NOTE: x");
        // off is off
        for label in ["ERROR", "FATAL", "EXCEPTION", "WARNING", "INFO", "SUCCESS", "DEBUG", "DEPRECATED", "REPORT"] {
            assert_eq!(message(label, "text", false), format!("{}: text", label));
        }
    }
}
