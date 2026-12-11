//! Everything that asks the panel something: building the command catalog,
//! fetching dynamic value lists and looking up one command's signature.
//! None of this runs on the TAB path; a completion either reads the cached
//! result or kicks one of these off in a detached process.  Requests go
//! through `backend`: over the panel socket as the caller, or through the
//! panel's own cpcmd for a caller the socket refuses.

use crate::backend;
use crate::cache::{self, Age, Cache};
use crate::catalog::{self, Catalog, Cmd};
use crate::config::{fnv1a, Config};
use crate::json::Value;
use crate::rules::Extract;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

const LIST_TIMEOUT: Duration = Duration::from_secs(120);
const INFO_TIMEOUT: Duration = Duration::from_secs(300);
const DATA_TIMEOUT: Duration = Duration::from_secs(30);
const SIGNATURE_TIMEOUT: Duration = Duration::from_secs(60);
/// After a failed refresh, wait this long before trying again from a TAB.
const RETRY_BACKOFF_SECS: u64 = 60;

pub fn catalog_name(cfg: &Config) -> String {
    format!("catalog.{}", cfg.caller_key())
}

/// Was `name` written before the panel last started?  A daemon that binds
/// its socket at start-up leaves the socket file dated with that start, and
/// the panel restarts for every update, which is when the API changes; what
/// was learned from an earlier run is then due for a refresh whatever its
/// age.  (Where the socket file is not made anew, this never fires and the
/// TTL alone decides.)
fn predates_panel(cfg: &Config, cache: &Cache, name: &str) -> bool {
    let modified = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    match (modified(&cache.path(name)), modified(&cfg.socket)) {
        (Some(written), Some(started)) => started > written,
        _ => false,
    }
}

/// Age of a cached API description: stale once past its TTL or once the
/// panel has restarted since.
fn api_age(cfg: &Config, cache: &Cache, name: &str) -> Age {
    match cache.age(name, cfg.ttl) {
        Age::Fresh if predates_panel(cfg, cache, name) => Age::Stale,
        age => age,
    }
}

pub struct Summary {
    pub commands: usize,
    pub modules: usize,
    pub with_info: usize,
    pub calls: usize,
    pub elapsed: Duration,
    pub notes: Vec<String>,
}

fn first_line(s: &str) -> String {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(200).collect()
}

/// Build the caller's catalog and write it to the cache.
pub fn build_catalog(cfg: &Config, cache: &Cache) -> Result<Summary, String> {
    let name = catalog_name(cfg);
    let err_name = format!("{}.err", name);
    // Losing the race for the lock is not a failure worth recording.
    let _lock = cache
        .lock(&format!("{}.lock", name))
        .ok_or_else(|| "a refresh is already running".to_string())?;
    let result = build_catalog_inner(cfg, cache, &name);
    match &result {
        Ok(s) => {
            cache.remove(&err_name);
            cache::log(
                cache,
                &format!(
                    "{}: {} commands, {} with signatures, {} calls, {:.1}s",
                    name,
                    s.commands,
                    s.with_info,
                    s.calls,
                    s.elapsed.as_secs_f64()
                ),
            );
        }
        Err(e) => {
            let _ = cache.write(&err_name, e.as_bytes());
            cache::log(cache, &format!("{}: {}", name, e));
        }
    }
    result
}

fn build_catalog_inner(cfg: &Config, cache: &Cache, name: &str) -> Result<Summary, String> {
    let started = Instant::now();
    let mut calls = 0usize;
    let mut notes = Vec::new();

    // 1. Command names.
    let listed = backend::call(cfg, "misc_list_commands", &[], LIST_TIMEOUT)?;
    calls += 1;
    let mut names = listed.value.as_ref().map(catalog::parse_command_list).unwrap_or_default();
    if names.is_empty() {
        names = catalog::parse_command_lines(&listed.raw);
    }
    if names.is_empty() {
        let mut msg = match listed.detail.is_empty() {
            true => "misc_list_commands returned no command names".to_string(),
            false => listed.detail.clone(),
        };
        // Keep what the panel said so an unexpected format can be diagnosed.
        let said = match &listed.value {
            Some(v) => crate::json::encode(v),
            None => listed.raw.clone(),
        };
        if !said.trim().is_empty() && said != "null" {
            let raw = format!("raw.{}.list", cfg.caller_key());
            if cache.write(&raw, said.as_bytes()).is_ok() {
                msg.push_str(&format!("\nraw output kept in {}", cache.path(&raw).display()));
            }
        }
        return Err(msg);
    }

    let mut cat = Catalog { generated: cache::now(), context: cfg.caller().to_string(), ..Default::default() };
    for (m, f) in &names {
        cat.add_name(m, f);
    }
    // Names alone are enough to complete commands; publish them right away
    // so the first TAB is not held up by the (much larger) signature dump.
    if !cache.exists(name) {
        cache.write(name, cat.serialize().as_bytes()).map_err(|e| format!("cannot write cache: {}", e))?;
    }

    // 2. Signatures and documentation: everything in one call if the panel allows it.
    let mut infos = Vec::new();
    match backend::call(cfg, "misc_command_info", &[], INFO_TIMEOUT) {
        Ok(answer) => {
            calls += 1;
            if let Some(v) = &answer.value {
                infos = catalog::parse_command_info(v, None, &|m, f| cat.has(m, f));
            }
            if infos.is_empty() {
                let why = if answer.detail.is_empty() { "no signatures in the reply" } else { answer.detail.as_str() };
                notes.push(format!("bulk misc_command_info unusable: {}", why));
            }
        }
        Err(e) => notes.push(e),
    }
    for c in infos.drain(..) {
        cat.apply(c);
    }

    // 3. Otherwise (or for whatever is still missing) ask module by module.
    let missing: Vec<String> = cat
        .modules()
        .into_iter()
        .filter(|m| cat.cmds.iter().any(|((cm, _), c)| cm == m && !c.has_info))
        .collect();
    if !missing.is_empty() {
        let mut style: Option<&str> = None; // which filter spelling the panel answers to
        let mut dry = 0;
        for module in &missing {
            let before = cat.with_info();
            let filters: Vec<String> = match style {
                Some(s) => vec![format!("{}{}*", module, s)],
                None => vec![format!("{}:*", module), format!("{}_*", module)],
            };
            for filter in filters {
                let funcs: Vec<String> = cat
                    .cmds
                    .keys()
                    .filter(|(m, _)| m == module)
                    .map(|(_, f)| f.clone())
                    .collect();
                let hint = if funcs.len() == 1 { Some((module.as_str(), funcs[0].as_str())) } else { None };
                let answer = match backend::call(cfg, "misc_command_info", &[filter.as_str()], INFO_TIMEOUT) {
                    Ok(a) => a,
                    Err(e) => {
                        notes.push(e);
                        continue;
                    }
                };
                calls += 1;
                let found = answer
                    .value
                    .as_ref()
                    .map(|v| catalog::parse_command_info(v, hint, &|m, f| cat.has(m, f)))
                    .unwrap_or_default();
                let relevant: Vec<_> = found.into_iter().filter(|c| &c.module == module).collect();
                if !relevant.is_empty() {
                    if style.is_none() {
                        style = Some(if filter.contains(':') { ":" } else { "_" });
                    }
                    for c in relevant {
                        cat.apply(c);
                    }
                    break;
                }
            }
            if cat.with_info() == before {
                dry += 1;
                if style.is_none() && dry >= 3 {
                    notes.push("misc:command-info gave no signatures; completing command names only".into());
                    break;
                }
            }
        }
    }

    cat.info_complete = cat.with_info() > 0;
    cache.write(name, cat.serialize().as_bytes()).map_err(|e| format!("cannot write cache: {}", e))?;
    Ok(Summary {
        commands: cat.cmds.len(),
        modules: cat.modules().len(),
        with_info: cat.with_info(),
        calls,
        elapsed: started.elapsed(),
        notes,
    })
}

pub struct CatalogState {
    pub text: Option<String>,
    /// Something worth telling the user (catalog being built, last error).
    pub note: Option<String>,
}

fn spawn_catalog_refresh(cache: &Cache, name: &str) -> bool {
    if cache.locked(&format!("{}.lock", name)) {
        return true; // already running
    }
    if cache.recent(&format!("{}.err", name), RETRY_BACKOFF_SECS) {
        return false; // failed moments ago; do not hammer the panel
    }
    cache::spawn_background(&["__refresh-catalog".to_string()])
}

/// The caller's catalog text, refreshed in the background as needed.
pub fn ensure_catalog(cfg: &Config, cache: &Cache) -> CatalogState {
    let name = catalog_name(cfg);
    // An index written by another version of this program is as good as none.
    let age = match api_age(cfg, cache, &name) {
        Age::Missing => Age::Missing,
        _ if !cache.read(&name).is_some_and(|text| catalog::valid_index(&text)) => {
            cache.remove(&name);
            Age::Missing
        }
        age => age,
    };
    match age {
        Age::Fresh => CatalogState { text: cache.read(&name), note: None },
        Age::Stale => {
            spawn_catalog_refresh(cache, &name);
            CatalogState { text: cache.read(&name), note: None }
        }
        Age::Missing => {
            let running = spawn_catalog_refresh(cache, &name);
            if running {
                let err = format!("{}.err", name);
                cache::wait_for(cfg.wait_ms, || cache.exists(&name) || cache.recent(&err, 5));
            }
            match cache.read(&name) {
                Some(text) => CatalogState { text: Some(text), note: None },
                None => {
                    let note = match cache.read(&format!("{}.err", name)) {
                        Some(e) if !e.trim().is_empty() => {
                            format!("ApisCP completion unavailable ({}); see `cpcmd-autocomplete status`", first_line(&e))
                        }
                        _ => "ApisCP completion: indexing the API in the background, press TAB again shortly"
                            .to_string(),
                    };
                    CatalogState { text: None, note: Some(note) }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// One command's signature
// ---------------------------------------------------------------------------

/// The signature of `module:func` as the caller sees it, for resolving named
/// arguments.  Binding a name to the wrong position would run the command
/// with the wrong arguments, so only a current description is trusted: the
/// index or an earlier answer while fresh, otherwise the panel is asked.
pub fn command_signature(cfg: &Config, module: &str, func: &str) -> Result<Cmd, String> {
    let cache = Cache::open(&cfg.cache_dir, cfg.euid).ok();
    let own = format!("sig.{}.{}_{}", cfg.caller_key(), module, func);
    if let Some(cache) = &cache {
        for name in [catalog_name(cfg), own.clone()] {
            if api_age(cfg, cache, &name) != Age::Fresh {
                continue;
            }
            let hit = cache.read(&name).and_then(|text| catalog::scan_lookup(&text, module, func));
            if let Some(cmd) = hit.filter(|c| c.has_info) {
                return Ok(cmd);
            }
        }
    }

    let display = format!("{}:{}", module, func.replace('_', "-"));
    let mut why = String::new();
    // The filter is documented as a glob over command names; which spelling
    // of the name it matches is not, so both are tried.
    for filter in [display.clone(), format!("{}_{}", module, func)] {
        let answer = backend::call(cfg, "misc_command_info", &[filter.as_str()], SIGNATURE_TIMEOUT)?;
        let found = answer
            .value
            .as_ref()
            .map(|v| catalog::parse_command_info(v, Some((module, func)), &|m, f| m == module && f == func))
            .unwrap_or_default();
        if let Some(cmd) = found.into_iter().find(|c| c.module == module && c.func == func) {
            if let Some(cache) = &cache {
                let mut one = Catalog { generated: cache::now(), info_complete: true, context: cfg.caller().to_string(), ..Default::default() };
                one.apply(cmd.clone());
                let _ = cache.write(&own, one.serialize().as_bytes());
            }
            return Ok(cmd);
        }
        if why.is_empty() {
            why = answer.detail;
        }
    }
    if why.is_empty() {
        why = "the panel knows no such command".to_string();
    }
    Err(format!("named arguments need the signature of {}: {}", display, why))
}

// ---------------------------------------------------------------------------
// Dynamic value lists
// ---------------------------------------------------------------------------

pub fn data_name(cfg: &Config, argv: &[String], extract: Extract) -> String {
    let mut key = argv.join("\u{1f}");
    key.push('\u{1e}');
    key.push_str(extract.as_str());
    format!("data.{}.{:016x}", cfg.caller_key(), fnv1a(key.as_bytes()))
}

fn usable(s: &str) -> bool {
    !s.is_empty() && s.len() <= 255 && !s.chars().any(|c| c.is_control())
}

/// Turn an API result into a flat list of candidate strings.
pub fn extract_values(v: &Value, extract: Extract) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let scalars = |items: &mut dyn Iterator<Item = &Value>, out: &mut Vec<String>| {
        for it in items {
            match it {
                Value::Arr(inner) => out.extend(inner.iter().filter_map(Value::scalar)),
                other => out.extend(other.scalar()),
            }
        }
    };
    match v {
        Value::Arr(items) => scalars(&mut items.iter(), &mut out),
        Value::Obj(pairs) => {
            let numeric = pairs.iter().all(|(k, _)| !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()));
            let keys = match extract {
                Extract::Keys => true,
                Extract::Values => false,
                Extract::Auto => !numeric,
            };
            if keys {
                out.extend(pairs.iter().map(|(k, _)| k.clone()));
            } else {
                scalars(&mut pairs.iter().map(|(_, v)| v), &mut out);
            }
        }
        other => out.extend(other.scalar()),
    }
    let mut seen = BTreeSet::new();
    out.retain(|s| usable(s) && seen.insert(s.clone()));
    out
}

/// Run the API call and cache its values.  A failed call caches an empty
/// list, so a broken or unauthorised call is retried once per TTL rather
/// than on every TAB.
pub fn fetch_data(cfg: &Config, cache: &Cache, argv: &[String], extract: Extract) -> Result<usize, String> {
    let name = data_name(cfg, argv, extract);
    let _lock = match cache.lock(&format!("{}.lock", name)) {
        Some(l) => l,
        None => return Err("fetch already running".into()),
    };
    let result = (|| {
        let (service, args) = argv.split_first().ok_or("nothing to call")?;
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let answer = backend::call(cfg, service, &args, DATA_TIMEOUT)?;
        match answer.value {
            Some(v) if answer.ok => Ok(extract_values(&v, extract)),
            _ => Err(answer.detail),
        }
    })();
    match result {
        Ok(values) => {
            let mut text = values.join("\n");
            if !text.is_empty() {
                text.push('\n');
            }
            cache.write(&name, text.as_bytes()).map_err(|e| e.to_string())?;
            Ok(values.len())
        }
        Err(e) => {
            let _ = cache.write(&name, b"");
            cache::log(cache, &format!("{}: {}", name, e));
            Err(e)
        }
    }
}

/// Cached values for an API-backed source.  The second element is true when
/// the list is still being fetched and nothing is available yet.
pub fn api_values(cfg: &Config, cache: &Cache, argv: &[String], extract: Extract) -> (Vec<String>, bool) {
    let name = data_name(cfg, argv, extract);
    let spawn = || {
        if cache.locked(&format!("{}.lock", name)) {
            return;
        }
        let mut args = vec!["__fetch".to_string()];
        args.push("--extract".into());
        args.push(extract.as_str().into());
        args.push("--".into());
        args.extend(argv.iter().cloned());
        cache::spawn_background(&args);
    };
    match cache.age(&name, cfg.data_ttl) {
        Age::Fresh => {}
        Age::Stale => spawn(),
        Age::Missing => {
            spawn();
            cache::wait_for(cfg.data_wait_ms, || cache.exists(&name));
        }
    }
    match cache.read(&name) {
        Some(text) => (text.lines().filter(|l| usable(l)).map(String::from).collect(), false),
        None => (Vec::new(), true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ex(s: &str, e: Extract) -> Vec<String> {
        extract_values(&crate::json::parse(s).unwrap(), e)
    }

    #[test]
    fn extraction() {
        assert_eq!(ex(r#"["a","b","a"]"#, Extract::Auto), ["a", "b"]);
        assert_eq!(ex(r#"{"0":"a","1":"b"}"#, Extract::Auto), ["a", "b"]);
        assert_eq!(ex(r#"{"bob":{"host":"localhost"},"amy":{}}"#, Extract::Auto), ["bob", "amy"]);
        assert_eq!(ex(r#"{"db1":"/var/a","db2":"/var/b"}"#, Extract::Values), ["/var/a", "/var/b"]);
        assert_eq!(ex(r#"{"0":"a"}"#, Extract::Keys), ["0"]);
        assert_eq!(ex(r#""only""#, Extract::Auto), ["only"]);
        assert_eq!(ex(r#"[["a","b"],"c",{"x":1},3]"#, Extract::Auto), ["a", "b", "c", "3"]);
        assert!(ex(r#"["bad\nline","","ok"]"#, Extract::Auto) == ["ok"]);
        assert!(ex("null", Extract::Auto).is_empty());
    }
}
