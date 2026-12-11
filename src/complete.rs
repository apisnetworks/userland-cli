//! The TAB path: understand the command line, produce candidates.
//!
//! Nothing here contacts the panel.  Catalog and value lists come from the
//! cache; when one is missing or stale a detached refresh is started and
//! whatever is already on disk is used.

use crate::cache::Cache;
use crate::catalog::{self, Cmd, Param};
use crate::config::Config;
use crate::named::{self, Seen};
use crate::refresh;
use crate::rules::{self, Extract, Rule, Source};
use crate::shell::{self, Cur};
use crate::sources;

pub struct Request<'a> {
    /// The command name bash completed for (`$1` of the completion function).
    pub prog: &'a str,
    /// The line up to the cursor.
    pub line: &'a str,
    /// readline's COMP_TYPE: 9 TAB, 63 listing, 37 menu-complete, 42 insert-all.
    pub comp_type: u32,
    pub wordbreaks: &'a str,
    pub columns: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cand {
    /// Complete, unquoted value of the word.
    pub text: String,
    pub desc: String,
    /// Do not append a space after this candidate (more input follows).
    pub nospace: bool,
}

impl Cand {
    fn new(text: impl Into<String>) -> Cand {
        Cand { text: text.into(), desc: String::new(), nospace: false }
    }
    fn desc(mut self, d: impl Into<String>) -> Cand {
        self.desc = d.into();
        self
    }
    fn open(mut self) -> Cand {
        self.nospace = true;
        self
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Rendered {
    pub nospace: bool,
    pub hints: Vec<String>,
    /// Candidate lines exactly as bash should put them in COMPREPLY.
    pub lines: Vec<String>,
}

impl Rendered {
    /// Wire format: `<hint count> <flags>`, the hints, then the candidates.
    pub fn serialize(&self) -> String {
        let mut s = format!("{} {}\n", self.hints.len(), if self.nospace { "n" } else { "-" });
        for line in self.hints.iter().chain(self.lines.iter()) {
            s.push_str(line);
            s.push('\n');
        }
        s
    }
}

// ---------------------------------------------------------------------------
// Command-line model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum Opt {
    Output,
    Socket,
    Color,
}

/// Options offered on `-<TAB>` in front of the command.
const OPTIONS: &[(&str, &str, bool)] = &[
    ("-o", "output format", false),
    ("--output=", "output format: yaml, json, php or bash", true),
    ("--format=", "output format: yaml, json, php or bash", true),
    ("--dry-run", "print the positional command line, run nothing", false),
    ("--color=", "colour message labels: auto, yes or no", true),
    ("--socket=", "panel socket to use", true),
    ("--help", "show usage", false),
    ("--version", "show the version", false),
];

/// `beacon exec --format`
const BEACON_FORMATS: &[&str] = &["php", "json", "bash"];

/// Long options that carry a value, accepted when parsing what was typed.
const LONG_VALUE_OPTS: &[(&str, Opt)] = &[("--output", Opt::Output), ("--format", Opt::Output), ("--socket", Opt::Socket)];

#[derive(Debug, Default, PartialEq)]
struct Parsed {
    command: Option<String>,
    args: Vec<String>,
    /// An option whose value is the next word.
    pending: Option<Opt>,
    opts_done: bool,
}

fn basename(s: &str) -> &str {
    s.rsplit('/').next().unwrap_or(s)
}

/// Index of the first word after the program name.
fn program_end(words: &[String], prog: &str) -> usize {
    let want = basename(prog);
    if !want.is_empty() {
        if let Some(i) = words.iter().position(|w| basename(w) == want) {
            return i + 1;
        }
    }
    let skip = words.iter().take_while(|w| shell::is_assignment(w)).count();
    (skip + 1).min(words.len())
}

fn parse_words(words: &[String]) -> Parsed {
    let mut p = Parsed::default();
    for w in words {
        if p.pending.take().is_some() {
            continue; // this word is the option's value
        }
        if p.command.is_some() {
            p.args.push(w.clone());
            continue;
        }
        if !p.opts_done && w.len() > 1 && w.starts_with('-') {
            if w == "--" {
                p.opts_done = true;
            } else if let Some(long) = w.strip_prefix("--") {
                let (name, value) = match long.find('=') {
                    Some(i) => (&w[..i + 2], Some(&long[i + 1..])),
                    None => (w.as_str(), None),
                };
                if let Some((_, opt)) = LONG_VALUE_OPTS.iter().find(|(n, _)| *n == name) {
                    if value.is_none() {
                        p.pending = Some(*opt);
                    }
                }
            } else if let Some(at) = w[1..].find('o') {
                // -o FORMAT waits for the next word; attached (-ojson) it does not
                if at + 2 == w.len() {
                    p.pending = Some(Opt::Output);
                }
            }
            continue;
        }
        p.command = Some(w.clone());
    }
    p
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

/// How command names are written on the line being completed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Style {
    /// `module:function-name` (cpcmd)
    Colon,
    /// `module_function_name` (Beacon)
    Underscore,
}

/// Beacon's `exec` and `show`, with their aliases.
const EXEC_NAMES: &[&str] = &["exec", "e", "eval"];
const SHOW_NAMES: &[&str] = &["show", "i", "implementation"];

const BEACON_COMMANDS: &[(&str, &str)] = &[
    ("exec", "Explicitly call a command"),
    ("show", "View command implementation"),
    ("help", "Display help for a command"),
    ("list", "List commands"),
];

const OWN_COMMANDS: &[(&str, &str)] = &[
    ("install", "add the completion to your bash startup files"),
    ("remove", "take the completion out of your bash startup files"),
    ("refresh", "rebuild the API index now"),
    ("status", "show socket, index and cache state"),
    ("list", "print indexed commands"),
    ("info", "print a command's cached signature and argument names"),
    ("explain", "show how a command line is completed"),
    ("rules", "print the argument rules in effect"),
    ("clear", "delete all cached data"),
    ("bash", "print the bash completion script"),
];

/// `beacon exec` options that take a value.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ExecOpt {
    Format,
    /// a file on this machine (`--keyfile`)
    File,
    /// free text (`--key`, `--endpoint`)
    Text,
}

fn exec_value_opt(name: &str) -> Option<ExecOpt> {
    match name {
        "--format" => Some(ExecOpt::Format),
        "--keyfile" => Some(ExecOpt::File),
        "--key" | "--endpoint" => Some(ExecOpt::Text),
        _ => None,
    }
}

/// What the word under the cursor stands for, after the command.
enum Target {
    /// The N-th positional value and the parameter it goes to, if known.
    Position(usize, Option<Param>),
    /// The value in `--name=value`; `prefix` is `--name=` as typed.
    Value { prefix: String, index: usize, param: Param },
    /// A parameter name: `--` was typed, or the next position has already
    /// been given by name.
    Names,
    /// A positional value where the parameter was already given by name.
    Taken(usize, Param),
    /// `--name=` for a name the command does not have.
    NoSuchName(String),
}

pub struct Engine<'a> {
    cfg: &'a Config,
    cache: Result<Cache, String>,
    rules: Option<Vec<Rule>>,
    notes: Vec<String>,
    style: Style,
    /// Human-readable account of the decisions taken (`explain` subcommand).
    pub trace: Vec<String>,
}

impl<'a> Engine<'a> {
    pub fn new(cfg: &'a Config) -> Engine<'a> {
        Engine {
            cfg,
            cache: Cache::open(&cfg.cache_dir, cfg.euid),
            rules: None,
            notes: Vec::new(),
            style: Style::Colon,
            trace: Vec::new(),
        }
    }

    fn note(&mut self, n: String) {
        if !self.notes.contains(&n) {
            self.notes.push(n);
        }
    }

    fn catalog_text(&mut self) -> Option<String> {
        let state = match &self.cache {
            Ok(cache) => refresh::ensure_catalog(self.cfg, cache),
            Err(e) => {
                let msg = format!("ApisCP completion: cache unavailable: {}", e);
                self.note(msg);
                return None;
            }
        };
        if let Some(n) = state.note {
            self.note(n);
        }
        state.text.filter(|t| catalog::valid_index(t))
    }

    fn api(&mut self, argv: &[String], extract: Extract) -> Vec<String> {
        let (values, pending) = match &self.cache {
            Ok(cache) => refresh::api_values(self.cfg, cache, argv, extract),
            Err(_) => (Vec::new(), false),
        };
        if pending {
            self.note(format!("fetching values from {} in the background, press TAB again", argv.join(" ")));
        }
        values
    }

    /// Candidates for an API command name (or a `misc:list-commands` filter).
    fn command_cands(&mut self, cur: &Cur) -> Vec<Cand> {
        let text = match self.catalog_text() {
            Some(t) => t,
            None => return Vec::new(),
        };
        let typed = cur.value.as_str();
        let mut out = Vec::new();

        if let Some(colon) = typed.find(':') {
            // module:function-name
            let module = &typed[..colon];
            let underscores = typed[colon + 1..].contains('_');
            for (func, doc) in catalog::scan_functions(&text, module) {
                let name = if underscores { func.to_string() } else { func.replace('_', "-") };
                out.push(Cand::new(format!("{}:{}", module, name)).desc(doc));
            }
            return out;
        }

        let modules = catalog::scan_module_counts(&text);
        if let Some(us) = typed.find('_') {
            // legacy module_function_name spelling
            let module = &typed[..us];
            if modules.iter().any(|(m, _)| *m == module) {
                for (func, doc) in catalog::scan_functions(&text, module) {
                    out.push(Cand::new(format!("{}_{}", module, func)).desc(doc));
                }
                return out;
            }
        }

        let matching: Vec<&(&str, usize)> = modules.iter().filter(|(m, _)| m.starts_with(typed)).collect();
        // One module left, or an open quote (which readline would close after
        // a lone `module:`): go straight to full command names.
        let underscore = self.style == Style::Underscore;
        if matching.len() == 1 || (cur.quote.is_some() && !matching.is_empty()) {
            for (module, _) in matching {
                for (func, doc) in catalog::scan_functions(&text, module) {
                    let name = match underscore {
                        true => format!("{}_{}", module, func),
                        false => format!("{}:{}", module, func.replace('_', "-")),
                    };
                    out.push(Cand::new(name).desc(doc));
                }
            }
        } else {
            let sep = if underscore { '_' } else { ':' };
            for (module, n) in matching {
                let desc = if *n == 1 { "1 command".to_string() } else { format!("{} commands", n) };
                out.push(Cand::new(format!("{}{}", module, sep)).desc(desc).open());
            }
        }
        out
    }

    fn option_value_cands(&mut self, opt: Opt, cur: &Cur, prefix: &str) -> Vec<Cand> {
        let typed = &cur.value[prefix.len().min(cur.value.len())..];
        let mut out = Vec::new();
        match opt {
            Opt::Output => out.extend(crate::output::Format::NAMES.iter().map(|f| Cand::new(*f))),
            Opt::Color => out.extend(crate::color::When::NAMES.iter().map(|w| Cand::new(*w))),
            Opt::Socket => {
                for (path, is_dir) in sources::complete_path(typed, false) {
                    out.push(if is_dir { Cand::new(path).open() } else { Cand::new(path) });
                }
            }
        }
        for c in &mut out {
            c.text.insert_str(0, prefix);
        }
        out
    }

    /// Returns the candidates and whether the type-based fallback is ruled out.
    fn eval_source(&mut self, src: &Source, cur: &Cur) -> (Vec<Cand>, bool) {
        let mut out = Vec::new();
        match src {
            Source::Nothing => return (out, true),
            Source::Words(words) => out.extend(words.iter().map(Cand::new)),
            Source::Commands => out = self.command_cands(cur),
            Source::Paths | Source::Dirs => {
                let dirs_only = *src == Source::Dirs;
                let mut found = sources::complete_path(&cur.value, dirs_only);
                if cur.quote.is_some() {
                    // readline closes the quote after a lone match, which would
                    // end the descent; offer that directory's entries instead.
                    for _ in 0..16 {
                        if found.len() != 1 || !found[0].1 {
                            break;
                        }
                        let inner = sources::complete_path(&found[0].0, dirs_only);
                        if inner.is_empty() {
                            break;
                        }
                        found = inner;
                    }
                }
                for (path, is_dir) in found {
                    let c = Cand::new(path);
                    out.push(if is_dir { c.open() } else { c });
                }
            }
            Source::Scopes => {
                let call = ["scope:list".to_string()];
                out.extend(self.api(&call, Extract::Auto).into_iter().map(Cand::new));
            }
            Source::Api { argv, extract } => {
                out.extend(self.api(argv, *extract).into_iter().map(Cand::new));
            }
        }
        (out, false)
    }

    /// Candidates for the value of one parameter: what a rule names, else
    /// what its type implies.
    fn value_cands(&mut self, command: &str, pos: usize, param: Option<&Param>, cur: &Cur) -> Vec<Cand> {
        let pname = param.map(|p| p.name.to_ascii_lowercase()).unwrap_or_default();
        self.trace.push(match param {
            Some(p) => format!("parameter: {}", p.render()),
            None => "parameter: (unknown)".to_string(),
        });
        if self.rules.is_none() {
            self.rules = Some(rules::load(self.cfg));
        }
        let rule = rules::find(self.rules.as_deref().unwrap_or(&[]), command, pos, &pname).cloned();
        let mut cands = Vec::new();
        let mut closed = false;
        match &rule {
            Some(rule) => {
                self.trace.push(format!("rule: {:?}", rule.sources));
                for src in &rule.sources {
                    let (c, fin) = self.eval_source(src, cur);
                    cands.extend(c);
                    closed |= fin;
                }
            }
            None => self.trace.push("rule: none".to_string()),
        }
        if rule.is_none() && !closed {
            if let Some(param) = param {
                cands = type_cands(param);
            }
        }
        cands
    }

    /// Complete what follows the command.  With `names`, arguments may also
    /// be written `--name=value` (cpcmd); Beacon's are positional only.
    fn arg_cands(&mut self, p: &Parsed, cur: &Cur, names: bool) -> (Vec<Cand>, Vec<String>) {
        let command = p.command.as_deref().unwrap_or("");
        let (module, func) = match catalog::split_command(command) {
            Some(c) => c,
            None => return (Vec::new(), vec![format!("{}: not a module:function command name", command)]),
        };
        let display = format!("{}:{}", module, func.replace('_', "-"));
        let underscore = self.style == Style::Underscore;
        let shown = if underscore { format!("{}_{}", module, func) } else { display.clone() };
        let text = self.catalog_text();
        let cmd = text.as_deref().and_then(|t| catalog::scan_lookup(t, &module, &func));

        let seen = match names {
            true => named::seen(&p.args),
            false => Seen { positional: p.args.len(), ..Default::default() },
        };
        // Names apply once the signature is known and until a bare `--`.
        let sig = cmd.as_ref().filter(|c| names && c.has_info && !seen.literal);
        let given: Vec<usize> =
            sig.map(|c| seen.named.iter().filter_map(|n| named::find_param(c, n)).collect()).unwrap_or_default();
        let open: Vec<&Param> = sig.map(|c| open_params(c, &seen, &given)).unwrap_or_default();
        let by_name = match open.is_empty() {
            true => None,
            false => Some(format!("  by name: {}", open.iter().map(|p| format!("--{}=", p.name)).collect::<Vec<_>>().join(" "))),
        };
        let target = target_of(cmd.as_ref(), sig, &seen, &given, &open, cur);

        let mut details: Vec<String> = Vec::new();
        let cands = match &target {
            Target::Position(pos, param) => {
                self.trace.push(format!("command: {}  argument #{}", shown, pos));
                let cands = self.value_cands(&display, *pos, param.as_ref(), cur);
                if let Some(c) = &cmd {
                    details.extend(position_detail(c, *pos, param.as_ref(), sig.is_some()));
                }
                cands
            }
            Target::Value { prefix, index, param } => {
                self.trace.push(format!("command: {}  value of --{} (argument #{})", shown, param.name, index + 1));
                // the value alone is what sources complete; the name goes back on afterwards
                let value = Cur {
                    value: cur.value[prefix.len()..].to_string(),
                    strip: cur.strip.saturating_sub(prefix.len()),
                    quote: cur.quote,
                };
                let mut cands = self.value_cands(&display, index + 1, Some(param), &value);
                for c in &mut cands {
                    c.text.insert_str(0, prefix);
                }
                let mut detail = format!("  --{}: {}", param.name, param.render());
                if !param.doc.is_empty() {
                    detail.push_str("  -- ");
                    detail.push_str(&param.doc);
                }
                details.push(detail);
                if given.contains(index) || *index < seen.positional {
                    details.push(format!("  ${} is already given earlier on the line", param.name));
                }
                cands
            }
            Target::Names => {
                self.trace.push(format!("command: {}  argument name", shown));
                // `--dry-` asks for the hyphenated spelling of `$dry_run`
                let hyphens = cur.value.get(2..).is_some_and(|typed| typed.contains('-'));
                details.extend(by_name.clone());
                open.iter()
                    .map(|p| {
                        let name = if hyphens { p.name.replace('_', "-") } else { p.name.clone() };
                        let mut desc = p.render();
                        if !p.doc.is_empty() {
                            desc.push_str("  -- ");
                            desc.push_str(&p.doc);
                        }
                        Cand::new(format!("--{}=", name)).desc(desc).open()
                    })
                    .collect()
            }
            Target::Taken(pos, param) => {
                self.trace.push(format!("command: {}  argument #{} (already named)", shown, pos));
                details.push(format!("  argument {} (${}) is already given as --{}", pos, param.name, param.name));
                details.extend(by_name.clone());
                Vec::new()
            }
            Target::NoSuchName(name) => {
                self.trace.push(format!("command: {}  unknown name --{}", shown, name));
                details.push(format!("  no parameter is named \"{}\"", name));
                details.extend(by_name.clone());
                Vec::new()
            }
        };

        let hints = match (&cmd, text.is_some()) {
            (Some(c), _) => usage(c, underscore, details),
            (None, true) => vec![format!("{}: not in the cached command list", shown)],
            (None, false) => Vec::new(),
        };
        (cands, hints)
    }

    pub fn complete(&mut self, req: &Request) -> Rendered {
        let line = shell::parse(req.line, req.wordbreaks);
        let cur = &line.cur;
        let start = program_end(&line.words, req.prog);
        if line.words.is_empty() {
            return Rendered::default(); // cursor is on the program name itself
        }
        let words = &line.words[start..];
        self.trace.push(format!("words: {:?}", words));
        self.trace.push(format!("cursor word: {:?} (readline keeps the first {} bytes, quote {:?})", cur.value, cur.strip, cur.quote));

        let (cands, hints) = match basename(req.prog) {
            "beacon" => self.complete_beacon(words, cur),
            "cpcmd-autocomplete" => self.complete_own(words, cur),
            _ => self.complete_cpcmd(words, cur),
        };

        // Notes (index still building, errors) come before usage text.
        let mut all_hints = std::mem::take(&mut self.notes);
        all_hints.extend(hints);
        let rendered = render(self.cfg, req, cur, cands, all_hints);
        self.trace.push(format!("candidates: {}", rendered.lines.len()));
        rendered
    }

    /// `cpcmd [options] module:function [args | --name=value ...]`
    fn complete_cpcmd(&mut self, words: &[String], cur: &Cur) -> (Vec<Cand>, Vec<String>) {
        let p = parse_words(words);
        if let Some(opt) = p.pending {
            self.trace.push(format!("completing: value of {:?}", opt));
            return (self.option_value_cands(opt, cur, ""), Vec::new());
        }
        if p.command.is_none() {
            // --color takes its value attached only, so it is not among those that wait for one
            let long = LONG_VALUE_OPTS.iter().chain(&[("--color", Opt::Color)]).find_map(|(name, opt)| {
                let prefix = format!("{}=", name);
                if !p.opts_done && cur.value.starts_with(&prefix) {
                    Some((prefix, *opt))
                } else {
                    None
                }
            });
            if let Some((prefix, opt)) = long {
                self.trace.push(format!("completing: value of {:?}", opt));
                return (self.option_value_cands(opt, cur, &prefix), Vec::new());
            }
            if !p.opts_done && cur.value.starts_with('-') {
                self.trace.push("completing: option".to_string());
                return (option_cands(OPTIONS), Vec::new());
            }
            self.trace.push("completing: command name".to_string());
            return (self.command_cands(cur), Vec::new());
        }
        // a bare `--` in front of the command rules out names as well
        self.arg_cands(&p, cur, !p.opts_done)
    }

    /// The first word that is not an option, and what follows it.
    fn subcommand(words: &[String]) -> Option<(&str, &[String])> {
        let at = words.iter().position(|w| !w.starts_with('-') || w == "-")?;
        Some((words[at].as_str(), &words[at + 1..]))
    }

    fn subcommand_cands(&mut self, table: &[(&str, &str)], cur: &Cur) -> (Vec<Cand>, Vec<String>) {
        self.trace.push("completing: subcommand".to_string());
        if cur.value.starts_with('-') {
            return (option_cands(&[("--help", "show usage", false), ("--version", "show the version", false)]), Vec::new());
        }
        (table.iter().map(|(name, desc)| Cand::new(*name).desc(*desc)).collect(), Vec::new())
    }

    /// `beacon exec|show ...`
    fn complete_beacon(&mut self, words: &[String], cur: &Cur) -> (Vec<Cand>, Vec<String>) {
        let (sub, rest) = match Self::subcommand(words) {
            Some(found) => found,
            None => return self.subcommand_cands(BEACON_COMMANDS, cur),
        };
        if EXEC_NAMES.contains(&sub) {
            return self.complete_exec(rest, cur);
        }
        if SHOW_NAMES.contains(&sub) {
            self.style = Style::Underscore;
            if rest.iter().any(|w| !w.starts_with('-')) || cur.value.starts_with('-') {
                return (Vec::new(), Vec::new());
            }
            self.trace.push("completing: service name".to_string());
            return (self.command_cands(cur), Vec::new());
        }
        (Vec::new(), Vec::new())
    }

    /// `cpcmd-autocomplete <subcommand> ...`
    fn complete_own(&mut self, words: &[String], cur: &Cur) -> (Vec<Cand>, Vec<String>) {
        let (sub, rest) = match Self::subcommand(words) {
            Some(found) => found,
            None => return self.subcommand_cands(OWN_COMMANDS, cur),
        };
        if matches!(sub, "install" | "remove" | "uninstall") {
            // -f FILE and --dry-run
            let files = |typed: &str, prefix: &str| -> Vec<Cand> {
                sources::complete_path(typed, false)
                    .into_iter()
                    .map(|(path, is_dir)| {
                        let c = Cand::new(format!("{}{}", prefix, path));
                        if is_dir {
                            c.open()
                        } else {
                            c
                        }
                    })
                    .collect()
            };
            if matches!(rest.last().map(String::as_str), Some("-f" | "--file")) {
                return (files(&cur.value, ""), Vec::new());
            }
            if let Some(typed) = cur.value.strip_prefix("--file=") {
                return (files(typed, "--file="), Vec::new());
            }
            if cur.value.starts_with('-') {
                let opts = [("-f", "one startup file, instead of your own", false), ("--dry-run", "say what would be done", false)];
                return (option_cands(&opts), Vec::new());
            }
            return (Vec::new(), Vec::new());
        }
        // info and list take one command (pattern); the rest take nothing
        if !matches!(sub, "info" | "list") || !rest.is_empty() || cur.value.starts_with('-') {
            return (Vec::new(), Vec::new());
        }
        (self.command_cands(cur), Vec::new())
    }

    /// `beacon exec [options] service [args...]`: options may come anywhere
    /// before `--`, services are written `module_function`, and arguments
    /// are positional.
    fn complete_exec(&mut self, rest: &[String], cur: &Cur) -> (Vec<Cand>, Vec<String>) {
        self.style = Style::Underscore;
        let mut service: Option<String> = None;
        let mut args: Vec<String> = Vec::new();
        let mut pending: Option<ExecOpt> = None;
        let mut opts_done = false;
        for w in rest {
            if pending.take().is_some() {
                continue; // this word is the option's value
            }
            if !opts_done && w.len() > 1 && w.starts_with('-') {
                if w == "--" {
                    opts_done = true;
                } else if w == "-k" {
                    pending = Some(ExecOpt::Text);
                } else if !w.contains('=') {
                    pending = exec_value_opt(w);
                }
                continue;
            }
            match service {
                None => service = Some(w.clone()),
                Some(_) => args.push(w.clone()),
            }
        }

        let mut valued: Option<(ExecOpt, String)> = pending.map(|opt| (opt, String::new()));
        if valued.is_none() && !opts_done {
            valued = ["--format", "--keyfile", "--key", "--endpoint"].iter().find_map(|name| {
                let prefix = format!("{}=", name);
                if cur.value.starts_with(&prefix) {
                    exec_value_opt(name).map(|opt| (opt, prefix))
                } else {
                    None
                }
            });
        }
        if let Some((opt, prefix)) = valued {
            self.trace.push(format!("completing: value of {:?}", opt));
            let mut out: Vec<Cand> = match opt {
                ExecOpt::Format => BEACON_FORMATS.iter().map(|f| Cand::new(*f)).collect(),
                ExecOpt::File => sources::complete_path(&cur.value[prefix.len()..], false)
                    .into_iter()
                    .map(|(path, is_dir)| if is_dir { Cand::new(path).open() } else { Cand::new(path) })
                    .collect(),
                ExecOpt::Text => Vec::new(),
            };
            for c in &mut out {
                c.text.insert_str(0, &prefix);
            }
            return (out, Vec::new());
        }
        if !opts_done && cur.value.starts_with('-') {
            self.trace.push("completing: option".to_string());
            let opts = [
                ("--format=", "output format: php, json or bash", true),
                ("--key=", "API key", true),
                ("--keyfile=", "file holding the API key", true),
                ("--endpoint=", "endpoint URL", true),
                ("--set", "save the key as the default", false),
            ];
            return (option_cands(&opts), Vec::new());
        }
        match service {
            None => {
                self.trace.push("completing: service name".to_string());
                (self.command_cands(cur), Vec::new())
            }
            Some(service) => {
                let p = Parsed { command: Some(service), args, ..Default::default() };
                self.arg_cands(&p, cur, false)
            }
        }
    }
}

/// The fixed parameters still to be given: not covered by a positional
/// value and not named.
fn open_params<'c>(cmd: &'c Cmd, seen: &Seen, given: &[usize]) -> Vec<&'c Param> {
    named::fixed(cmd).iter().enumerate().skip(seen.positional).filter(|(i, _)| !given.contains(i)).map(|(_, p)| p).collect()
}

/// Work out what the word under the cursor is.  `sig` is the command when
/// its arguments may be named here.
fn target_of(cmd: Option<&Cmd>, sig: Option<&Cmd>, seen: &Seen, given: &[usize], open: &[&Param], cur: &Cur) -> Target {
    let pos = seen.positional + 1;
    let at_position =
        |c: Option<&Cmd>| c.and_then(|c| c.params.get(pos - 1).or_else(|| c.params.last().filter(|l| l.variadic)).cloned());
    let sig = match sig {
        Some(c) => c,
        None => return Target::Position(pos, at_position(cmd)),
    };
    if let Some((name, _)) = named::split_named(cur.value.as_bytes()) {
        return match named::find_param(sig, name).filter(|i| *i < named::fixed(sig).len()) {
            Some(index) => Target::Value { prefix: format!("--{}=", name), index, param: sig.params[index].clone() },
            None => Target::NoSuchName(name.to_string()),
        };
    }
    if cur.quote.is_none() && (cur.value == "-" || cur.value.starts_with("--")) {
        return Target::Names;
    }
    match sig.params.get(pos - 1) {
        // the next position was given by name: carry on with names
        Some(_) if given.contains(&(pos - 1)) && cur.value.is_empty() && !open.is_empty() => Target::Names,
        Some(p) if given.contains(&(pos - 1)) => Target::Taken(pos, p.clone()),
        _ => Target::Position(pos, at_position(Some(sig))),
    }
}

fn option_cands(options: &[(&str, &str, bool)]) -> Vec<Cand> {
    options
        .iter()
        .map(|(name, desc, open)| {
            let c = Cand::new(*name).desc(*desc);
            if *open {
                c.open()
            } else {
                c
            }
        })
        .collect()
}

/// Candidates implied by the declared type when no rule applies.
fn type_cands(p: &Param) -> Vec<Cand> {
    let ty = p.ty.to_ascii_lowercase();
    let parts: Vec<&str> = ty.split('|').map(|t| t.trim().trim_start_matches('?')).collect();
    let mut out = Vec::new();
    if parts.iter().any(|t| *t == "bool" || *t == "boolean") {
        out.push(Cand::new("true"));
        out.push(Cand::new("false"));
    }
    if !out.is_empty() && (ty.starts_with('?') || parts.contains(&"null") || p.default.eq_ignore_ascii_case("null")) {
        out.push(Cand::new("null"));
    }
    out
}

/// The line of usage text about positional argument `pos`.  With `name`
/// it also says how to give the argument by name.
fn position_detail(cmd: &Cmd, pos: usize, param: Option<&Param>, name: bool) -> Option<String> {
    match param {
        Some(p) => {
            let by_name = if name && !p.variadic { format!(" (--{}=)", p.name) } else { String::new() };
            let mut detail = format!("  argument {}{}: {}", pos, by_name, p.render());
            if !p.doc.is_empty() {
                detail.push_str("  -- ");
                detail.push_str(&p.doc);
            }
            Some(detail)
        }
        None => {
            let limit = cmd.max.map(|m| m as usize).unwrap_or(cmd.params.len());
            (pos > limit).then(|| match limit {
                0 => "  takes no arguments".to_string(),
                1 => "  takes 1 argument".to_string(),
                n => format!("  takes at most {} arguments", n),
            })
        }
    }
}

/// Usage text shown when there is nothing to complete for an argument: the
/// signature, `details` about the word under the cursor, the description.
fn usage(cmd: &Cmd, underscore: bool, details: Vec<String>) -> Vec<String> {
    let mut head = if underscore { format!("{}_{}", cmd.module, cmd.func) } else { cmd.display() };
    if !cmd.has_info {
        head.push_str("  (no signature cached yet)");
        return vec![head];
    }
    for p in &cmd.params {
        head.push(' ');
        if p.variadic {
            head.push_str(&format!("[{}...]", p.name));
        } else if p.optional {
            head.push_str(&format!("[{}]", p.name));
        } else {
            head.push_str(&format!("<{}>", p.name));
        }
    }
    if !cmd.ret.is_empty() {
        head.push_str("  -> ");
        head.push_str(&cmd.ret);
    }
    let mut out = vec![head];
    out.extend(details);
    if !cmd.doc.is_empty() {
        out.push(format!("  {}", cmd.doc));
    }
    out
}

/// Printable, single-line and at most `max` characters: hint text ends up
/// on the terminal, and some of it originates in panel output.
fn truncate(s: &str, max: usize) -> String {
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if s.chars().count() <= max {
        return s;
    }
    let mut t: String = s.chars().take(max.saturating_sub(3)).collect();
    t.push_str("...");
    t
}

/// Filter, order and quote candidates for readline.
fn render(cfg: &Config, req: &Request, cur: &Cur, mut cands: Vec<Cand>, hints: Vec<String>) -> Rendered {
    cands.retain(|c| c.text.starts_with(&cur.value) && !c.text.chars().any(|ch| ch.is_control()));
    cands.sort_by(|a, b| a.text.cmp(&b.text));
    cands.dedup_by(|b, a| {
        if a.text != b.text {
            return false;
        }
        if a.desc.is_empty() {
            a.desc = std::mem::take(&mut b.desc);
        }
        true
    });

    let width = req.columns.clamp(40, 500);
    if cands.is_empty() {
        let hints = if cfg.hints { hints.iter().map(|h| truncate(h, width - 1)).collect() } else { Vec::new() };
        return Rendered { nospace: false, hints, lines: Vec::new() };
    }

    let tail = |c: &Cand| shell::escape(&c.text[cur.strip..], cur.quote, cur.strip == 0);
    if cands.len() == 1 {
        return Rendered { nospace: cands[0].nospace, hints: Vec::new(), lines: vec![tail(&cands[0])] };
    }

    // menu-complete and insert-completions put every candidate on the
    // command line verbatim, so they must not carry descriptions.
    let inserting = matches!(req.comp_type, 37 | 42);
    let tails: Vec<String> = cands.iter().map(tail).collect();
    let describe = cfg.descriptions
        && !inserting
        && cur.quote.is_none()
        && cands.len() <= cfg.desc_max
        && cands.iter().any(|c| !c.desc.is_empty());
    let lines = if describe {
        let pad = tails.iter().map(|t| t.chars().count()).max().unwrap_or(0);
        tails
            .iter()
            .zip(&cands)
            .map(|(t, c)| {
                if c.desc.is_empty() {
                    t.clone()
                } else {
                    let room = width.saturating_sub(pad + 5).max(12);
                    format!("{:<pad$}  ({})", t, truncate(&c.desc, room), pad = pad)
                }
            })
            .collect()
    } else {
        tails
    };
    Rendered { nospace: inserting && cands.iter().any(|c| c.nospace), hints: Vec::new(), lines }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn finds_the_program() {
        assert_eq!(program_end(&w("cpcmd -o json"), "cpcmd"), 1);
        assert_eq!(program_end(&w("DEBUG=1 /usr/bin/cpcmd -o json"), "cpcmd"), 2);
        assert_eq!(program_end(&w("env X=1 cpcmd"), "cpcmd"), 3);
        assert_eq!(program_end(&w("A=1 other x"), "cpcmd"), 2);
    }

    #[test]
    fn parses_options_and_command() {
        let p = parse_words(&w("-o json --color=no mysql:add-user bob localhost"));
        assert_eq!(p.command.as_deref(), Some("mysql:add-user"));
        assert_eq!(p.args, ["bob", "localhost"]);
        assert_eq!(p.pending, None);

        // a value attached to its option is not waited for
        let p = parse_words(&w("--output=json -ojson --socket /tmp/p.sock"));
        assert!(p.command.is_none());
        assert_eq!(p.pending, None);

        assert_eq!(parse_words(&w("-o")).pending, Some(Opt::Output));
        assert_eq!(parse_words(&w("--output")).pending, Some(Opt::Output));
        assert_eq!(parse_words(&w("--format")).pending, Some(Opt::Output));
        assert_eq!(parse_words(&w("--socket")).pending, Some(Opt::Socket));
        // these take no value: the next word is the command
        assert_eq!(parse_words(&w("--dry-run file:stat")).command.as_deref(), Some("file:stat"));
        assert_eq!(parse_words(&w("--color file:stat")).command.as_deref(), Some("file:stat"));

        // options stop at the command: later dashes are arguments
        let p = parse_words(&w("file:chmod -o 755"));
        assert_eq!(p.pending, None);
        assert_eq!(p.args, ["-o", "755"]);

        let p = parse_words(&w("-- -odd"));
        assert_eq!(p.command.as_deref(), Some("-odd"));
    }

    fn cfg() -> Config {
        let mut c = Config::from_env();
        c.hints = true;
        c.descriptions = true;
        c.desc_max = 40;
        c
    }

    fn req(line: &str, comp_type: u32) -> Request<'_> {
        Request { prog: "cpcmd", line, comp_type, wordbreaks: shell::DEFAULT_WORDBREAKS, columns: 80 }
    }

    fn cur(line: &str) -> Cur {
        shell::parse(line, shell::DEFAULT_WORDBREAKS).cur
    }

    #[test]
    fn render_single_strips_what_readline_keeps() {
        let line = "cpcmd admin:add-s";
        let r = render(&cfg(), &req(line, 9), &cur(line), vec![Cand::new("admin:add-site"), Cand::new("admin:delete-site")], vec![]);
        assert_eq!(r.lines, ["add-site"]);
        assert!(!r.nospace);

        let line = "cpcmd adm";
        let r = render(&cfg(), &req(line, 9), &cur(line), vec![Cand::new("admin:").open()], vec![]);
        assert_eq!((r.lines, r.nospace), (vec!["admin:".to_string()], true));
    }

    #[test]
    fn render_descriptions_only_when_listing() {
        let c = vec![Cand::new("admin:add-site").desc("Add a site"), Cand::new("admin:add-plan").desc("Add a plan")];
        let line = "cpcmd admin:add-";
        let r = render(&cfg(), &req(line, 63), &cur(line), c.clone(), vec![]);
        assert_eq!(r.lines, ["add-plan  (Add a plan)", "add-site  (Add a site)"]);
        // menu-complete inserts candidates verbatim
        let r = render(&cfg(), &req(line, 37), &cur(line), c.clone(), vec![]);
        assert_eq!(r.lines, ["add-plan", "add-site"]);
        // inside quotes readline replaces the whole quoted word
        let line = "cpcmd 'admin:add-";
        let r = render(&cfg(), &req(line, 63), &cur(line), c, vec![]);
        assert_eq!(r.lines, ["admin:add-plan", "admin:add-site"]);
    }

    #[test]
    fn render_escapes_and_hints() {
        let line = "cpcmd file:stat /var/my";
        let r = render(&cfg(), &req(line, 9), &cur(line), vec![Cand::new("/var/my dir/").open()], vec!["h".into()]);
        assert_eq!((r.lines, r.nospace, r.hints.len()), (vec!["/var/my\\ dir/".to_string()], true, 0));

        let line = "cpcmd file:stat \"/var/my";
        let r = render(&cfg(), &req(line, 9), &cur(line), vec![Cand::new("/var/my $dir")], vec![]);
        assert_eq!(r.lines, ["/var/my \\$dir"]);

        let line = "cpcmd x:y zzz";
        let r = render(&cfg(), &req(line, 9), &cur(line), vec![Cand::new("abc")], vec!["usage".into()]);
        assert!(r.lines.is_empty());
        assert_eq!(r.hints, ["usage"]);
        assert_eq!(r.serialize(), "1 -\nusage\n");
    }

    #[test]
    fn type_fallback() {
        let p = |ty: &str, default: &str| Param { ty: ty.into(), default: default.into(), ..Default::default() };
        let names = |p: &Param| type_cands(p).into_iter().map(|c| c.text).collect::<Vec<_>>();
        assert_eq!(names(&p("bool", "")), ["true", "false"]);
        assert_eq!(names(&p("?bool", "")), ["true", "false", "null"]);
        assert_eq!(names(&p("bool|null", "")), ["true", "false", "null"]);
        assert!(names(&p("string", "null")).is_empty());
        assert!(names(&p("array", "[]")).is_empty());
    }

    #[test]
    fn usage_text() {
        let (params, ret) = catalog::parse_signature("f(string $hostname, string $path = '', array $opts = []): bool");
        let cmd = Cmd {
            module: "wordpress".into(),
            func: "install".into(),
            has_info: true,
            max: Some(3),
            ret,
            doc: "Install WordPress".into(),
            params,
            ..Default::default()
        };
        let at = |pos: usize, name: bool| position_detail(&cmd, pos, cmd.params.get(pos - 1), name).into_iter().collect::<Vec<_>>();
        let u = usage(&cmd, false, at(2, true));
        assert_eq!(u[0], "wordpress:install <hostname> [path] [opts]  -> bool");
        assert_eq!(u[1], "  argument 2 (--path=): string $path = ''");
        assert_eq!(u[2], "  Install WordPress");
        // Beacon's line: its spelling, and no names
        let u = usage(&cmd, true, at(2, false));
        assert_eq!(u[0], "wordpress_install <hostname> [path] [opts]  -> bool");
        assert_eq!(u[1], "  argument 2: string $path = ''");
        assert_eq!(usage(&cmd, false, at(4, true))[1], "  takes at most 3 arguments");
    }

    fn target(signature: &str, args: &str, cur_word: &str) -> String {
        let (params, _) = catalog::parse_signature(&format!("f({})", signature));
        let cmd = Cmd { module: "m".into(), func: "f".into(), has_info: true, params, ..Default::default() };
        let seen = named::seen(&w(args));
        let given: Vec<usize> = seen.named.iter().filter_map(|n| named::find_param(&cmd, n)).collect();
        let sig = (!seen.literal).then_some(&cmd);
        let open = sig.map(|c| open_params(c, &seen, &given)).unwrap_or_default();
        let cur = Cur { value: cur_word.into(), ..Default::default() };
        let names = |open: &[&Param]| open.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(",");
        match target_of(Some(&cmd), sig, &seen, &given, &open, &cur) {
            Target::Position(pos, p) => format!("position {} {}", pos, p.map(|p| p.name).unwrap_or_default()),
            Target::Value { prefix, index, param } => format!("value {} {} {}", prefix, index + 1, param.name),
            Target::Names => format!("names {}", names(&open)),
            Target::Taken(pos, p) => format!("taken {} {}", pos, p.name),
            Target::NoSuchName(n) => format!("unknown {}", n),
        }
    }

    #[test]
    fn named_arguments_are_followed() {
        let sig = "string $source, string $dest, bool $force = true, int $depth = 0";
        // positional, as before
        assert_eq!(target(sig, "", ""), "position 1 source");
        assert_eq!(target(sig, "/a", "/b"), "position 2 dest");
        assert_eq!(target(sig, "/a /b t 1", ""), "position 5 ");
        // a dash asks for names: those not given yet
        assert_eq!(target(sig, "", "--"), "names source,dest,force,depth");
        assert_eq!(target(sig, "/a", "-"), "names dest,force,depth");
        assert_eq!(target(sig, "/a --depth=1", "--f"), "names dest,force");
        assert_eq!(target(sig, "/a", "-5"), "position 2 dest");
        // the value of a name completes as that parameter
        assert_eq!(target(sig, "", "--dest=/var"), "value --dest= 2 dest");
        assert_eq!(target(sig, "--source=/a", "--DEPTH="), "value --DEPTH= 4 depth");
        assert_eq!(target(sig, "", "--nope=1"), "unknown nope");
        // names do not use up positions ...
        assert_eq!(target(sig, "--depth=1", ""), "position 1 source");
        assert_eq!(target(sig, "--depth=1 /a", "/b"), "position 2 dest");
        // ... and a position that was named is skipped in favour of the names left
        assert_eq!(target(sig, "--source=/a", ""), "names dest,force,depth");
        assert_eq!(target(sig, "--source=/a", "x"), "taken 1 source");
        assert_eq!(target(sig, "--source=/a --dest=/b --force=1 --depth=2", ""), "taken 1 source");
        // after a bare -- everything is a value
        assert_eq!(target(sig, "--", "--dest=x"), "position 1 source");
        assert_eq!(target(sig, "/a --", "--"), "position 2 dest");
        // a variadic parameter has no name
        assert_eq!(target("string $name, ...$val", "cp.debug", "--"), "names ");
        assert_eq!(target("string $name, ...$val", "cp.debug x", "--val=1"), "unknown val");
        assert_eq!(target("string $name, ...$val", "cp.debug x y", ""), "position 4 val");
    }
}
