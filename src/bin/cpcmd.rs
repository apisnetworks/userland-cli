//! cpcmd: run one ApisCP API command and print the result.
//!
//!     cpcmd common:whoami
//!     cpcmd -o json common:get-load
//!     cpcmd file:copy --source=/var/www/html --dest=/var/www/backup --depth=1
//!
//! Options come first, then the command, then its arguments by position or
//! as `--name=value`.  The request goes to the panel over its local socket,
//! which answers as the calling user.

use panel_userland_cli::backend::{self, Arg};
use panel_userland_cli::config::Config;
use panel_userland_cli::output::{self, Format};
use panel_userland_cli::{beacon, catalog, color, finish, json, named, out, panel, program, refresh, yaml, VERSION};
use std::ffi::OsString;
use std::io::{IsTerminal, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

const HELP: &str = "\
cpcmd - run an ApisCP API command

Usage:
  cpcmd [options] COMMAND [ARGS...]

  COMMAND               module:function-name (module_function_name also works)
  ARGS                  the command's parameters, by position or by name

Arguments by position, in the order of the signature:
  cpcmd file:copy /var/www/html /var/www/backup true true false 1

Arguments by name, in any order, as --NAME=VALUE:
  cpcmd file:copy --source=/var/www/html --dest=/var/www/backup --depth=1

  The two can be mixed: positional values fill the parameters from the left
  and names place the rest.  A parameter left out in front of one that is
  given is sent with its default.  Names are the parameter names of the
  signature (\"-\" may be typed for \"_\"); TAB after \"--\" lists them, as does
  \"cpcmd-autocomplete info COMMAND\".  Only --NAME=VALUE is a named argument:
  --flag, -x and the like are positional values as they stand.  A bare \"--\",
  before or after the command, ends options and names altogether.

Values:
  null, true, false, 12, 1.5, text, '[a,b]', '[key:value]', \"'kept as text'\"

Options (before COMMAND):
  -o, --output FORMAT   yaml, json, php or bash
      --format=FORMAT   the same
      --dry-run         print the positional command line that the
                        arguments resolve to, and run nothing
      --color=WHEN      colour the labels of the panel's messages: auto
                        (default: when stderr is a terminal), yes or no
      --socket=PATH     panel socket [default: /.socket/panel.sock]
  -h, --help            show this text
  -V, --version         show the version

Output:
  Without -o, an array is printed as YAML and anything simpler as plain text
  (true is 1; false and null print nothing).  -o yaml prints YAML throughout.
  YAML_INLINE sets the depth at which nested arrays fold into one line
  (default 2).

The request goes to the panel over its socket, and the panel answers as the
user who runs this program.

The command's result goes to stdout and nothing else does.  The panel's
messages go to stderr in the order it sent them, each under the label of
its class, coloured when stderr is a terminal:

  SUCCESS             green
  INFO                blue
  WARNING             yellow
  ERROR               red
  FATAL, EXCEPTION    bright bold red
  REPORT, DEPRECATED  faint blue
  DEBUG               faint, the whole line

A failed call exits 1.  --color=auto also yields to NO_COLOR and TERM=dumb.

Environment:
  YAML_INLINE    depth of YAML block style (2)
  CPCMD_SOCKET   panel socket
  CPCMD_TIMEOUT  seconds to wait for the panel (300)
";

fn main() -> ExitCode {
    // Arguments may hold arbitrary bytes and are parsed as such.
    let mut raw: Vec<OsString> = std::env::args_os().collect();
    let prog = program(&raw, "cpcmd");
    if !raw.is_empty() {
        raw.remove(0);
    }
    let first = raw.first().map(|a| a.to_string_lossy().into_owned());
    let result = match first.as_deref() {
        None => {
            eprint!("{}", HELP);
            return ExitCode::from(2);
        }
        // hooks for the parser and formatter tests
        Some("__parse-args") => cmd_parse_args(raw.get(1).is_some_and(|a| a == "--typed")),
        Some("__collapse") => cmd_collapse(),
        Some("__format") => cmd_format(&raw.get(1).map(|a| a.to_string_lossy().into_owned()).unwrap_or_default()),
        Some(_) => run(Config::from_env(), &raw),
    };
    finish(&prog, result)
}

/// What the words in front of the command ask for.
#[derive(Default)]
struct Options {
    /// `-o` / `--output`
    output: Option<String>,
    /// `--format`
    format: Option<String>,
    socket: Option<PathBuf>,
    dry_run: bool,
    color: color::When,
    help: bool,
    version: bool,
    /// A bare `--` came before the command: what follows is taken as it
    /// stands, with no names among the arguments.
    literal: bool,
    /// Index of the first word that is not an option: the command.
    rest: usize,
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn parse_options(raw: &[OsString]) -> Result<Options, String> {
    let mut o = Options::default();
    let mut i = 0;
    while i < raw.len() {
        let word = raw[i].as_bytes();
        if word == b"--" {
            o.literal = true;
            i += 1;
            break;
        }
        if word.len() < 2 || word[0] != b'-' {
            break;
        }
        i += 1;
        // The value of an option: attached, or the next word.
        let mut value = |attached: Option<&[u8]>, name: &str| -> Result<Vec<u8>, String> {
            if let Some(v) = attached {
                return Ok(v.to_vec());
            }
            let v = raw.get(i).map(|v| v.as_bytes().to_vec());
            i += 1;
            v.ok_or_else(|| format!("option {} requires a value", name))
        };
        let unknown = |shown: &str| format!("unknown option {} (cpcmd --help lists them)", shown);

        if let Some(long) = word.strip_prefix(b"--") {
            let (name, attached) = match long.iter().position(|b| *b == b'=') {
                Some(eq) => (&long[..eq], Some(&long[eq + 1..])),
                None => (long, None),
            };
            let shown = format!("--{}", text(name));
            match name {
                b"output" => o.output = Some(text(&value(attached, &shown)?)),
                b"format" => o.format = Some(text(&value(attached, &shown)?)),
                b"socket" => o.socket = Some(PathBuf::from(OsString::from_vec(value(attached, &shown)?))),
                b"dry-run" => o.dry_run = true,
                // the value is attached or absent: "--color" alone is yes
                b"color" => {
                    o.color = match attached {
                        None => color::When::Yes,
                        Some(v) => color::When::from_name(&text(v))
                            .ok_or_else(|| format!("--color takes {}, not {:?}", color::When::NAMES.join(", "), text(v)))?,
                    }
                }
                b"help" => o.help = true,
                b"version" => o.version = true,
                _ => return Err(unknown(&shown)),
            }
            continue;
        }

        // Short options, possibly clustered (-hV) or with the value attached (-ojson).
        let body = &word[1..];
        for (at, c) in body.iter().enumerate() {
            let shown = format!("-{}", *c as char);
            match c {
                b'o' => {
                    let attached = Some(&body[at + 1..]).filter(|rest| !rest.is_empty());
                    o.output = Some(text(&value(attached, &shown)?));
                    break;
                }
                b'h' => o.help = true,
                b'V' => o.version = true,
                _ => return Err(unknown(&shown)),
            }
        }
    }
    o.rest = i;
    Ok(o)
}

/// Quote a word for a shell command line.
fn shell_word(word: &[u8]) -> String {
    let safe = |b: &u8| b.is_ascii_alphanumeric() || b"_-./:=@%+,".contains(b);
    let s = String::from_utf8_lossy(word);
    if !word.is_empty() && word.iter().all(safe) {
        return s.into_owned();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn run(mut cfg: Config, raw: &[OsString]) -> Result<(), String> {
    let mut o = parse_options(raw)?;
    if o.version {
        return out(&format!("cpcmd {}\n", VERSION));
    }
    if o.help {
        return out(HELP);
    }
    let format = match (&o.format, &o.output) {
        (Some(_), Some(_)) => return Err("--format and -o are the same option; give one".into()),
        (Some(f), None) | (None, Some(f)) => {
            Format::from_name(f).ok_or_else(|| format!("unknown output format {} (it is one of {})", f, Format::NAMES.join(", ")))?
        }
        (None, None) => Format::Panel,
    };
    let (command, vars) = raw[o.rest..].split_first().ok_or("which command? (cpcmd --help)")?;
    if let Some(socket) = o.socket.take() {
        cfg.socket = socket;
    }
    // Names to positions.
    let service = command.to_string_lossy().into_owned();
    let typed: Vec<&[u8]> = vars.iter().map(|v| v.as_bytes()).collect();
    let words = match o.literal {
        true => typed.iter().map(|v| named::Word::Positional(v)).collect(),
        false => named::words(&typed),
    };
    let args: Vec<Arg> = if named::any_named(&words) {
        let (module, func) = catalog::split_command(&service)
            .ok_or_else(|| format!("{}: not a module:function command name", service))?;
        let cmd = refresh::command_signature(&cfg, &module, &func)?;
        named::bind(&cmd, &words)?
    } else {
        words
            .iter()
            .map(|w| match w {
                named::Word::Positional(v) => Arg::Cli(v.to_vec()),
                named::Word::Named { .. } => unreachable!("no named words"),
            })
            .collect()
    };

    if o.dry_run {
        let mut line = vec!["cpcmd".to_string(), shell_word(panel::command_name(&service).as_bytes())];
        for word in backend::cli_words(&args)? {
            line.push(shell_word(word.as_bytes()));
        }
        return out(&format!("{}\n", line.join(" ")));
    }

    let colored = o.color.for_stderr();
    let method = panel::method_name(&service);
    let values = args.iter().map(Arg::to_json).collect::<Result<Vec<_>, _>>()?;
    match panel::call(&cfg.socket, &method, &values, Duration::from_secs(cfg.exec_timeout)) {
        Ok(reply) => {
            print_messages(&reply.messages, colored);
            print_value(&reply.value, format)
        }
        Err(panel::CallError::Failed { error, messages }) => {
            print_messages(&messages, colored);
            if !messages.iter().any(panel::Message::is_error) {
                // failed without saying why
                for line in error.lines() {
                    eprintln!("{}", color::message("ERROR", line, colored));
                }
            }
            Err(String::new())
        }
        Err(e) => Err(e.text().to_string()),
    }
}

/// The panel's messages in the order it sent them, each under the label of
/// its class.  An error carries its label on every line.
fn print_messages(messages: &[panel::Message], colored: bool) {
    for m in messages {
        let label = m.label().unwrap_or("ERROR");
        if !m.is_error() {
            eprintln!("{}", color::message(label, &m.text, colored));
            continue;
        }
        let mut lines = m.text.lines().peekable();
        if lines.peek().is_none() {
            eprintln!("{}", color::message(label, "", colored));
        }
        for line in lines {
            eprintln!("{}", color::message(label, line, colored));
        }
    }
}

fn print_value(value: &json::Value, format: Format) -> Result<(), String> {
    let mut text = output::render(value, format, output::inline_depth());
    // Beacon's formats have no final newline; add one for a person at a terminal.
    if !format.ends_lines() && !text.is_empty() && !text.ends_with('\n') && std::io::stdout().is_terminal() {
        text.push('\n');
    }
    out(&text)
}

/// Test hook: NUL-separated arguments on stdin, one line of JSON each: the
/// request encoding, or with `--typed` one that keeps floats apart from ints.
fn cmd_parse_args(typed: bool) -> Result<(), String> {
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input).map_err(|e| e.to_string())?;
    let mut s = String::new();
    let mut records: Vec<&[u8]> = input.split(|b| *b == 0).collect();
    if records.last().is_some_and(|r| r.is_empty()) {
        records.pop(); // terminator after the last record
    }
    for arg in records {
        let value = beacon::parse_arg(arg);
        match value.to_json() {
            Ok(_) if typed => s.push_str(&value.to_typed_json()),
            Ok(v) => s.push_str(&json::encode(&v)),
            Err(e) => s.push_str(&format!("ERR {}", e)),
        }
        s.push('\n');
    }
    out(&s)
}

/// Test hook: one JSON value per input line, written as a command-line
/// argument by `collapse` and NUL-terminated.
fn cmd_collapse() -> Result<(), String> {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    for line in input.lines().filter(|l| !l.is_empty()) {
        let v = json::parse(line).map_err(|e| format!("{}: {}", line, e))?;
        bytes.extend(beacon::collapse(&beacon::PVal::from_json(&v)));
        bytes.push(0);
    }
    let _ = std::io::stdout().lock().write_all(&bytes);
    Ok(())
}

/// Test hook: one JSON value per input line, rendered and NUL-terminated.
/// `yaml:N` is the YAML writer alone, folding at depth N.
fn cmd_format(name: &str) -> Result<(), String> {
    let inline: Option<i64> = name.strip_prefix("yaml:").and_then(|n| n.parse().ok());
    let format = match inline {
        Some(_) => None,
        None => Some(beacon::Format::from_name(name).ok_or("__format: php, json, bash or yaml:N")?),
    };
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).map_err(|e| e.to_string())?;
    let mut s = String::new();
    for line in input.lines().filter(|l| !l.is_empty()) {
        let v = json::parse(line).map_err(|e| format!("{}: {}", line, e))?;
        match (format, inline) {
            (Some(format), _) => s.push_str(&beacon::render(&v, format)),
            (None, depth) => s.push_str(&yaml::dump(&beacon::PVal::from_json(&v), depth.unwrap_or(yaml::INLINE), yaml::INDENT)),
        }
        s.push('\0');
    }
    out(&s)
}
