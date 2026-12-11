//! What `cpcmd` prints for a result.
//!
//! By default it prints what the panel's own `cpcmd` is documented to: YAML
//! for an array, the bare text for anything simpler.  `-o yaml` is YAML
//! throughout; `php`, `json` and `bash` are Beacon's formats.

use crate::beacon::{self, PVal};
use crate::json::Value;
use crate::yaml;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    /// YAML for arrays, plain text for scalars: the default.
    Panel,
    Yaml,
    Php,
    Json,
    Bash,
}

impl Format {
    /// The formats that can be asked for by name.
    pub const NAMES: &'static [&'static str] = &["yaml", "json", "php", "bash"];

    pub fn from_name(s: &str) -> Option<Format> {
        match s.to_ascii_lowercase().as_str() {
            "yaml" => Some(Format::Yaml),
            "php" => Some(Format::Php),
            "json" => Some(Format::Json),
            "bash" => Some(Format::Bash),
            _ => None,
        }
    }

    /// Beacon's formats end where their text ends; the others end their
    /// last line.
    pub fn ends_lines(self) -> bool {
        matches!(self, Format::Panel | Format::Yaml)
    }
}

/// Depth at which nested arrays are folded into one line: `YAML_INLINE`, as
/// for the panel's `cpcmd`.
pub fn inline_depth() -> i64 {
    std::env::var("YAML_INLINE").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(yaml::INLINE)
}

fn line(mut text: String) -> String {
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

pub fn render(value: &Value, format: Format, inline: i64) -> String {
    match format {
        Format::Php => beacon::render(value, beacon::Format::Php),
        Format::Json => beacon::render(value, beacon::Format::Json),
        Format::Bash => beacon::render(value, beacon::Format::Bash),
        Format::Yaml => line(yaml::dump(&PVal::from_json(value), inline, yaml::INDENT)),
        Format::Panel => match value {
            Value::Arr(_) | Value::Obj(_) => line(yaml::dump(&PVal::from_json(value), inline, yaml::INDENT)),
            // as PHP's echo writes it: true is 1; false and null are nothing
            scalar => line(String::from_utf8_lossy(&beacon::to_bytes(&PVal::from_json(scalar))).into_owned()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json;

    fn r(text: &str, format: Format) -> String {
        render(&json::parse(text).unwrap(), format, yaml::INLINE)
    }

    #[test]
    fn default_output() {
        assert_eq!(r("\"admin\"", Format::Panel), "admin\n");
        assert_eq!(r("\"25 days 10 mins\"", Format::Panel), "25 days 10 mins\n");
        assert_eq!(r("42", Format::Panel), "42\n");
        // the benchmark figure in the ApisCP documentation, as echo prints it
        assert_eq!(r("0.0051169395446777344", Format::Panel), "0.0051169395446777\n");
        assert_eq!(r("true", Format::Panel), "1\n");
        assert_eq!(r("false", Format::Panel), "");
        assert_eq!(r("null", Format::Panel), "");
        assert_eq!(r("\"\"", Format::Panel), "");
        assert_eq!(r("{\"foo\":\"bar\"}", Format::Panel), "foo: bar\n");
        assert_eq!(r("[\"a\",\"b\"]", Format::Panel), "- a\n- b\n");
        assert_eq!(r("[]", Format::Panel), "{  }\n");
    }

    #[test]
    fn yaml_throughout() {
        assert_eq!(r("\"admin\"", Format::Yaml), "admin\n");
        assert_eq!(r("\"25 days 10 mins\"", Format::Yaml), "'25 days 10 mins'\n");
        assert_eq!(r("true", Format::Yaml), "true\n");
        assert_eq!(r("null", Format::Yaml), "null\n");
        assert_eq!(r("\"12\"", Format::Yaml), "'12'\n");
        assert_eq!(r("{\"foo\":\"bar\"}", Format::Yaml), "foo: bar\n");
    }

    #[test]
    fn names() {
        for name in Format::NAMES {
            assert!(Format::from_name(name).is_some());
        }
        assert_eq!(Format::from_name("YAML"), Some(Format::Yaml));
        assert_eq!(Format::from_name("cli"), None);
        assert!(Format::Yaml.ends_lines() && !Format::Json.ends_lines());
    }
}
