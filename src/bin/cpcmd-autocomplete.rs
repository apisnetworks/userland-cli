//! cpcmd-autocomplete: bash completion for ApisCP's command lines.
//!
//! bash calls `cpcmd-autocomplete complete ...` once per TAB.  That call reads
//! a cached index of the panel's API and never contacts the panel; the index
//! itself is (re)built by a detached copy of this program, which asks the
//! panel over its local socket as the calling user -- or, for root and any
//! other caller under uid 1000, whom the socket refuses, through the
//! panel's own cpcmd.

use panel_userland_cli::cache::Cache;
use panel_userland_cli::config::{Config, FIRST_ACCOUNT_UID};
use panel_userland_cli::install::{self, Done, Login};
use panel_userland_cli::named;
use panel_userland_cli::{backend, catalog, complete, finish, out, panel, program, refresh, rules, shell, VERSION};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

const BASH_SCRIPT: &str = include_str!("../../completions/cpcmd.bash");
/// Where the package puts the completion for everyone.
const SYSTEM_COMPLETION: &str = "/usr/share/bash-completion/completions/cpcmd";

const HELP: &str = "\
cpcmd-autocomplete - bash completion for cpcmd and beacon

  cpcmd-autocomplete install [-f FILE] [--dry-run]
                                        add the completion to your bash
                                        startup files: ~/.bashrc, and what a
                                        login shell (ssh) reads if that does
                                        not read ~/.bashrc
  cpcmd-autocomplete remove [-f FILE] [--dry-run]
                                        take it out again
  cpcmd-autocomplete bash               print the bash completion script
  cpcmd-autocomplete refresh            rebuild the API index now: over the
                                        panel's socket, or through the panel's
                                        own cpcmd when run as root or another
                                        uid under 1000, which the socket
                                        refuses
  cpcmd-autocomplete status             show socket, index and cache state
  cpcmd-autocomplete list [GLOB]        print indexed commands
  cpcmd-autocomplete info COMMAND       print a command's cached signature and
                                        the names its arguments go by
  cpcmd-autocomplete explain [-t COMP_TYPE] 'LINE'
                                        show how a command line is completed
  cpcmd-autocomplete rules              print the argument rules in effect
  cpcmd-autocomplete clear              delete all cached data

  cpcmd-autocomplete complete PROG LINE [COMP_TYPE [COMP_WORDBREAKS [COLUMNS]]]
                                        what the bash function calls

ENVIRONMENT
  CPCMD_SOCKET          panel socket (default: /.socket/panel.sock)
  CPCMD_CACHE_DIR       cache location (default: ~/.cache/cpcmd, and
                        /var/cache/cpcmd for root)
  CPCMD_TTL             seconds before the index is refreshed (86400)
  CPCMD_DATA_TTL        seconds before value lists are refreshed (300)
  CPCMD_WAIT_MS         longest a TAB waits for a first index (5000)
  CPCMD_DATA_WAIT_MS    longest a TAB waits for a first value list (1500)
  CPCMD_HINTS=0         no usage text when there is nothing to complete
  CPCMD_DESCRIPTIONS=0  plain candidate lists
  CPCMD_DESC_MAX        most candidates listed with descriptions (40)
  CPCMD_RULES           rules file (default: ~/.config/cpcmd/rules,
                        /etc/cpcmd/rules)
";

fn main() -> ExitCode {
    let raw: Vec<OsString> = std::env::args_os().collect();
    let prog = program(&raw, "cpcmd-autocomplete");
    let args: Vec<String> = raw.iter().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let cfg = Config::for_completion();
    let (sub, rest) = match args.split_first() {
        Some((s, r)) => (s.as_str(), r),
        None => {
            eprint!("{}", HELP);
            return ExitCode::from(2);
        }
    };
    let result = match sub {
        "complete" => cmd_complete(&cfg, rest),
        "explain" => cmd_explain(&cfg, rest),
        "bash" => out(BASH_SCRIPT),
        "install" => cmd_install(rest, true),
        "remove" | "uninstall" => cmd_install(rest, false),
        "refresh" => no_args(sub, rest).and_then(|_| cmd_refresh(&cfg)),
        "status" => cmd_status(&cfg),
        "list" => cmd_list(&cfg, rest),
        "info" => cmd_info(&cfg, rest),
        "rules" => cmd_rules(&cfg),
        "clear" => cmd_clear(&cfg),
        "__refresh-catalog" => cmd_bg_refresh(&cfg),
        "__fetch" => cmd_bg_fetch(&cfg, rest),
        "-h" | "--help" | "help" => out(HELP),
        "-V" | "--version" => out(&format!("cpcmd-autocomplete {}\n", VERSION)),
        other => Err(format!("unknown subcommand {:?} (try --help)", other)),
    };
    finish(&prog, result)
}

/// For a subcommand that takes no arguments.
fn no_args(sub: &str, rest: &[String]) -> Result<(), String> {
    match rest.first() {
        Some(extra) => Err(format!("{}: unexpected argument {:?} (it takes none)", sub, extra)),
        None => Ok(()),
    }
}

/// The one operand of `list` and `info`, which is not an option.
fn operand<'a>(sub: &str, rest: &'a [String], what: &str) -> Result<Option<&'a String>, String> {
    match rest {
        [] => Ok(None),
        [one] if !one.starts_with('-') => Ok(Some(one)),
        _ => Err(format!("{}: it takes {}, and no options", sub, what)),
    }
}

fn open_cache(cfg: &Config) -> Result<Cache, String> {
    Cache::open(&cfg.cache_dir, cfg.euid)
}

fn cmd_complete(cfg: &Config, args: &[String]) -> Result<(), String> {
    let line = args.get(1).ok_or("complete: missing LINE")?;
    let req = complete::Request {
        prog: args.first().map(String::as_str).unwrap_or("cpcmd"),
        line,
        comp_type: args.get(2).and_then(|s| s.parse().ok()).unwrap_or(9),
        wordbreaks: args.get(3).map(String::as_str).unwrap_or(shell::DEFAULT_WORDBREAKS),
        columns: args.get(4).and_then(|s| s.parse().ok()).unwrap_or(80),
    };
    let rendered = complete::Engine::new(cfg).complete(&req);
    out(&rendered.serialize())
}

fn cmd_explain(cfg: &Config, args: &[String]) -> Result<(), String> {
    let mut comp_type = 63;
    let mut line: Option<&String> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "-t" {
            comp_type = it.next().and_then(|s| s.parse().ok()).ok_or("-t needs a number")?;
        } else {
            line = Some(a);
        }
    }
    let line = line.ok_or("explain: give the command line in quotes, e.g. explain 'cpcmd mysql:'")?;
    let prog = shell::words(line)
        .into_iter()
        .find(|w| !shell::is_assignment(w))
        .unwrap_or_else(|| "cpcmd".to_string());
    let req = complete::Request { prog: &prog, line, comp_type, wordbreaks: shell::DEFAULT_WORDBREAKS, columns: 100 };
    let mut engine = complete::Engine::new(cfg);
    let rendered = engine.complete(&req);
    let mut s = String::new();
    for t in &engine.trace {
        s.push_str(t);
        s.push('\n');
    }
    s.push_str(&format!("append space: {}\n", if rendered.nospace { "no" } else { "yes" }));
    for h in &rendered.hints {
        s.push_str(&format!("hint | {}\n", h));
    }
    for l in &rendered.lines {
        s.push_str(&format!("     > {}\n", l));
    }
    out(&s)
}

/// What `install` did, or with `dry` would do, to the file it was pointed at.
fn told(done: Done, shown: &str, block: &str, dry: bool) -> String {
    match (done, dry) {
        (Done::Created, true) => format!("would create {} with these lines:\n{}", shown, block),
        (Done::Added, true) => format!("would add these lines to the end of {}:\n{}", shown, block),
        (Done::Updated, true) => format!("would bring the cpcmd-autocomplete lines in {} up to date:\n{}", shown, block),
        (Done::AlreadyThere, true) => format!("{} already has the completion; nothing to do\n", shown),
        (Done::Removed, true) => {
            format!("would take the cpcmd-autocomplete lines out of {}; the rest of the file stays as it is\n", shown)
        }
        (Done::Created, false) => format!("created {} with the completion for interactive shells\n", shown),
        (Done::Added, false) => format!("added the completion for interactive shells to {}\n", shown),
        (Done::Updated, false) => format!("brought the cpcmd-autocomplete lines in {} up to date\n", shown),
        (Done::AlreadyThere, false) => format!("{} already has the completion; nothing changed\n", shown),
        (Done::Removed, false) => format!("took the completion out of {}\n", shown),
        (Done::NotThere, _) => format!("{} has no cpcmd-autocomplete lines; nothing to remove\n", shown),
    }
}

/// The same for the login file, which comes second and gets the same lines.
fn told_login(login: &Login, done: Option<Done>, dry: bool) -> String {
    const WHO: &str = "a login shell (ssh, su -)";
    let (Login::ThroughBashrc(file) | Login::Own(file) | Login::Missing(file)) = login;
    let shown = file.display();
    match (login, done, dry) {
        (_, Some(Done::Updated), true) => format!("would bring the cpcmd-autocomplete lines in {} up to date\n", shown),
        (_, Some(Done::Updated), false) => format!("brought the cpcmd-autocomplete lines in {} up to date\n", shown),
        (Login::ThroughBashrc(_), _, _) => format!("{} gets it through {}, which reads ~/.bashrc\n", WHO, shown),
        (Login::Missing(_), _, true) => format!("would create {} with the same lines: {} reads that file, not ~/.bashrc\n", shown, WHO),
        (Login::Missing(_), _, false) => format!("created {} with it as well: {} reads that file, not ~/.bashrc\n", shown, WHO),
        (Login::Own(_), Some(Done::AlreadyThere), true) => format!("{} already has the completion; nothing to do\n", shown),
        (Login::Own(_), Some(Done::AlreadyThere), false) => format!("{} already has the completion; nothing changed\n", shown),
        (Login::Own(_), _, true) => {
            format!("would add the same lines to {}: {} reads that file, which does not read ~/.bashrc\n", shown, WHO)
        }
        (Login::Own(_), _, false) => {
            format!("added it to {} as well: {} reads that file, which does not read ~/.bashrc\n", shown, WHO)
        }
    }
}

const STILL_OPEN: &str = "shells that are open keep it until they exit, or: complete -r cpcmd beacon cpcmd-autocomplete\n";

/// `install` and `remove`: the completion in the caller's startup files.
fn cmd_install(args: &[String], add: bool) -> Result<(), String> {
    let verb = if add { "install" } else { "remove" };
    let mut file: Option<PathBuf> = None;
    let mut dry = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-f" | "--file" => file = Some(PathBuf::from(it.next().ok_or(format!("{}: {} needs a file", verb, a))?)),
            "-n" | "--dry-run" => dry = true,
            other => match other.strip_prefix("--file=") {
                Some(f) => file = Some(PathBuf::from(f)),
                None => return Err(format!("{}: unknown argument {:?} (it takes -f FILE and --dry-run)", verb, other)),
            },
        }
    }
    let block = install::block(&install::program());
    let wrote = |done: Done| matches!(done, Done::Created | Done::Added | Done::Updated);
    let mut s = String::new();
    // What is done to which file is settled before any of them is written.
    let (changed, source) = match (file, add) {
        // one file, named by the caller
        (Some(file), _) => {
            let plan = match add {
                true => install::plan_install(&file, &block)?,
                false => install::plan_remove(&file)?,
            };
            let done = if dry { plan.0 } else { install::apply(&file, plan)? };
            s.push_str(&told(done, &file.display().to_string(), &block, dry));
            if done == Done::Removed && !dry {
                s.push_str(STILL_OPEN);
            }
            (wrote(done), file)
        }
        // the caller's own startup files: ~/.bashrc, and what a login shell reads
        (None, true) => {
            let home = install::home()?;
            let rc = home.join(install::BASHRC);
            let rc_plan = install::plan_install(&rc, &block)?;
            let login = install::login(&home)?;
            let login_plan = match &login {
                // it reads ~/.bashrc: lines of its own are kept up to date if it has them, not added
                Login::ThroughBashrc(file) if !install::has_lines(file)? => None,
                Login::ThroughBashrc(file) | Login::Own(file) | Login::Missing(file) => {
                    Some((file.clone(), install::plan_install(file, &block)?))
                }
            };
            let rc_done = if dry { rc_plan.0 } else { install::apply(&rc, rc_plan)? };
            let login_done = match login_plan {
                Some((_, plan)) if dry => Some(plan.0),
                Some((file, plan)) => Some(install::apply(&file, plan)?),
                None => None,
            };
            s.push_str(&told(rc_done, &rc.display().to_string(), &block, dry));
            s.push_str(&told_login(&login, login_done, dry));
            (wrote(rc_done) || login_done.is_some_and(wrote), rc)
        }
        (None, false) => {
            let home = install::home()?;
            let mut plans = Vec::new();
            for file in install::startup_files(&home) {
                let plan = install::plan_remove(&file)?;
                if plan.0 == Done::Removed {
                    plans.push((file, plan));
                }
            }
            if plans.is_empty() {
                let rc = home.join(install::BASHRC);
                s.push_str(&format!("no cpcmd-autocomplete lines in {} or in a login file; nothing to remove\n", rc.display()));
            }
            let any = !plans.is_empty();
            for (file, plan) in plans {
                let done = if dry { plan.0 } else { install::apply(&file, plan)? };
                s.push_str(&told(done, &file.display().to_string(), &block, dry));
            }
            if any && !dry {
                s.push_str(STILL_OPEN);
            }
            (false, home)
        }
    };
    if changed && !dry {
        s.push_str(&format!("open a new shell, or: source {}\n", install::shell_word(&source.to_string_lossy())));
        if std::path::Path::new(SYSTEM_COMPLETION).exists() {
            s.push_str(&format!("note: the completion is also installed for all users ({})\n", SYSTEM_COMPLETION));
        }
    }
    out(&s)
}

fn cmd_refresh(cfg: &Config) -> Result<(), String> {
    let cache = open_cache(cfg)?;
    eprintln!("indexing the API as {} {} ...", cfg.caller(), backend::route(cfg)?);
    let s = refresh::build_catalog(cfg, &cache)?;
    for n in &s.notes {
        eprintln!("note: {}", n);
    }
    out(&format!(
        "{} commands in {} modules, {} with signatures ({} calls, {:.2}s)\nindex: {}\n",
        s.commands,
        s.modules,
        s.with_info,
        s.calls,
        s.elapsed.as_secs_f64(),
        cache.path(&refresh::catalog_name(cfg)).display()
    ))
}

fn human_age(secs: u64) -> String {
    match secs {
        0..=119 => format!("{}s", secs),
        120..=7199 => format!("{}m", secs / 60),
        7200..=172_799 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

fn cmd_status(cfg: &Config) -> Result<(), String> {
    let mut s = String::new();
    s.push_str(&format!(
        "socket:      {} ({})\n",
        cfg.socket.display(),
        if panel::present(&cfg.socket) { "present" } else { "not present" }
    ));
    s.push_str(&format!(
        "requests:    {}\n",
        match (cfg.native, backend::route(cfg)) {
            (false, _) => "over the socket".to_string(),
            (true, Ok(how)) => format!("{}: uid {} is under {}, and the socket serves accounts only", how, cfg.euid, FIRST_ACCOUNT_UID),
            (true, Err(why)) => format!("not possible: uid {} is under {}, which the socket refuses, and {}", cfg.euid, FIRST_ACCOUNT_UID, why),
        }
    ));
    s.push_str(&format!("cache dir:   {}\n", cfg.cache_dir.display()));
    s.push_str(&format!("index ttl:   {}s, value lists: {}s\n", cfg.ttl, cfg.data_ttl));
    let files: Vec<String> = rules::user_files(cfg)
        .into_iter()
        .filter(|p| p.exists())
        .map(|p| p.display().to_string())
        .collect();
    s.push_str(&format!("rules:       built-in{}\n", files.iter().map(|f| format!(" + {}", f)).collect::<String>()));
    match open_cache(cfg) {
        Err(e) => s.push_str(&format!("cache:       unavailable: {}\n", e)),
        Ok(cache) => {
            let entries = cache.entries();
            let mut lists = 0;
            for (name, _size, age) in &entries {
                if let Some(key) = name.strip_prefix("catalog.") {
                    if key.ends_with(".lock") {
                        s.push_str(&format!("  {:<14} refresh running\n", key.trim_end_matches(".lock")));
                    } else if key.ends_with(".err") {
                        let msg = cache.read(name).unwrap_or_default();
                        s.push_str(&format!("  {:<14} last refresh failed {} ago:\n", key.trim_end_matches(".err"), human_age(*age)));
                        for l in msg.lines() {
                            s.push_str(&format!("  {:<14}   {}\n", "", l));
                        }
                    } else if let Some(cat) = cache.read(name).and_then(|t| catalog::Catalog::parse(&t)) {
                        s.push_str(&format!(
                            "  {:<14} {} commands, {} modules, {} with signatures, built {} ago as {}{}\n",
                            key,
                            cat.cmds.len(),
                            cat.modules().len(),
                            cat.with_info(),
                            human_age(*age),
                            cat.context,
                            if *age > cfg.ttl { " (stale)" } else { "" }
                        ));
                    }
                } else if name.starts_with("data.") && !name.ends_with(".lock") {
                    lists += 1;
                }
            }
            if !entries.iter().any(|(n, _, _)| n.starts_with("catalog.")) {
                s.push_str("  no index yet: press TAB after cpcmd, or run `cpcmd-autocomplete refresh`\n");
            }
            s.push_str(&format!("value lists cached: {}\n", lists));
        }
    }
    out(&s)
}

/// Catalog text for an explicit (non-TAB) request, building it if needed.
fn catalog_text(cfg: &Config) -> Result<String, String> {
    let cache = open_cache(cfg)?;
    let name = refresh::catalog_name(cfg);
    if !cache.exists(&name) {
        refresh::build_catalog(cfg, &cache)?;
    }
    cache.read(&name).filter(|t| catalog::valid_index(t)).ok_or_else(|| "index unreadable".to_string())
}

fn cmd_list(cfg: &Config, args: &[String]) -> Result<(), String> {
    let pattern = operand("list", args, "one pattern, such as 'mysql:*'")?.map(|p| p.replace('_', "-"));
    let cat = catalog::Catalog::parse(&catalog_text(cfg)?).ok_or("index unreadable")?;
    let mut s = String::new();
    for c in cat.cmds.values() {
        let name = c.display();
        let legacy = format!("{}-{}", c.module, c.func.replace('_', "-"));
        if let Some(p) = &pattern {
            if !rules::glob(p, &name) && !rules::glob(p, &legacy) {
                continue;
            }
        }
        if c.doc.is_empty() {
            s.push_str(&name);
        } else {
            s.push_str(&format!("{:<40} {}", name, c.doc));
        }
        s.push('\n');
    }
    out(&s)
}

fn cmd_info(cfg: &Config, args: &[String]) -> Result<(), String> {
    let name = operand("info", args, "one command, such as file:copy")?.ok_or("info: which command?")?;
    let (module, func) = catalog::split_command(name).ok_or("info: expected module:function")?;
    let text = catalog_text(cfg)?;
    let c = catalog::scan_lookup(&text, &module, &func).ok_or_else(|| format!("{} is not in the index", name))?;
    let mut s = format!("{}\n", c.display());
    if !c.doc.is_empty() {
        s.push_str(&format!("  {}\n", c.doc));
    }
    if !c.has_info {
        s.push_str("  (no signature in the index)\n");
    }
    if !c.sig.is_empty() {
        s.push_str(&format!("  signature: {}\n", c.sig));
    }
    for (i, p) in c.params.iter().enumerate() {
        s.push_str(&format!("  {:>2}. {}{}", i + 1, p.render(), if p.optional { "  (optional)" } else { "" }));
        if !p.doc.is_empty() {
            s.push_str(&format!("  -- {}", p.doc));
        }
        s.push('\n');
    }
    if !c.ret.is_empty() {
        s.push_str(&format!("  returns: {}\n", c.ret));
    }
    let names: Vec<String> = named::fixed(&c).iter().map(|p| format!("--{}=", p.name)).collect();
    if !names.is_empty() {
        s.push_str(&format!("  by name: {}\n", names.join(" ")));
    }
    out(&s)
}

fn cmd_rules(cfg: &Config) -> Result<(), String> {
    let mut s = String::new();
    for file in rules::user_files(cfg) {
        match std::fs::read_to_string(&file) {
            Ok(text) => {
                let (parsed, errors) = rules::parse(&text);
                let used = rules::load_file(cfg, &file).is_some();
                s.push_str(&format!(
                    "# {}: {} rules{}\n",
                    file.display(),
                    parsed.len(),
                    if used { "" } else { " -- IGNORED: must be owned by you or root and not group/world-writable" }
                ));
                for e in errors {
                    s.push_str(&format!("#   {}\n", e));
                }
                if used {
                    s.push_str(text.trim_end());
                    s.push('\n');
                }
            }
            Err(_) => s.push_str(&format!("# {}: not present\n", file.display())),
        }
    }
    s.push_str("# built-in (consulted last)\n");
    s.push_str(rules::BUILTIN);
    out(&s)
}

fn cmd_clear(cfg: &Config) -> Result<(), String> {
    let cache = open_cache(cfg)?;
    let n = cache.clear();
    out(&format!("removed {} cached files from {}\n", n, cache.dir.display()))
}

fn cmd_bg_refresh(cfg: &Config) -> Result<(), String> {
    let cache = open_cache(cfg)?;
    refresh::build_catalog(cfg, &cache).map(|_| ())
}

/// `__fetch [--extract HOW] -- COMMAND [ARGS...]`
fn cmd_bg_fetch(cfg: &Config, args: &[String]) -> Result<(), String> {
    let split = args.iter().position(|a| a == "--").ok_or("__fetch: missing --")?;
    let (head, argv) = (&args[..split], &args[split + 1..]);
    let extract = match head {
        [] => rules::Extract::Auto,
        [flag, how] if flag == "--extract" => rules::Extract::from_name(how).ok_or("__fetch: bad --extract")?,
        _ => return Err("__fetch: bad arguments".into()),
    };
    if argv.is_empty() {
        return Err("__fetch: nothing to call".into());
    }
    let cache = open_cache(cfg)?;
    refresh::fetch_data(cfg, &cache, argv, extract).map(|_| ())
}
