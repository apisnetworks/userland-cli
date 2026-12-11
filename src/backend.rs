//! Reaching the panel: over its local socket, which answers as the calling
//! process, or (`Config::native`) through the panel's own cpcmd, for callers
//! the socket refuses.

use crate::beacon::{self, PVal};
use crate::config::Config;
use crate::json::{self, Value};
use crate::panel::{self, CallError};
use crate::panelcli;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::time::Duration;

/// One argument of a call.
#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    /// As typed on the command line, to be read with the CLI grammar.
    Cli(Vec<u8>),
    /// A value in its own right (a default filled in for a skipped parameter).
    Value(Value),
}

impl Arg {
    /// What the socket request carries for this argument.
    pub fn to_json(&self) -> Result<Value, String> {
        match self {
            Arg::Cli(text) => beacon::arg_to_json(text).map_err(|e| format!("Cannot encode arguments: {}", e)),
            Arg::Value(v) => Ok(v.clone()),
        }
    }

    /// The command-line word that stands for this argument.
    pub fn to_cli(&self) -> Result<Vec<u8>, String> {
        match self {
            Arg::Cli(text) => Ok(text.clone()),
            Arg::Value(v) => beacon::to_cli(&PVal::from_json(v))
                .ok_or_else(|| format!("{} cannot be written as a command-line argument", json::encode(v))),
        }
    }
}

/// Arguments as command-line words.
pub fn cli_words(args: &[Arg]) -> Result<Vec<OsString>, String> {
    args.iter().map(|a| a.to_cli().map(OsString::from_vec)).collect()
}

pub struct Answer {
    /// The call's result, if one could be decoded.
    pub value: Option<Value>,
    /// What the panel's cpcmd printed (empty for the socket), for the
    /// line-based fallback.
    pub raw: String,
    /// Did the panel report success?
    pub ok: bool,
    /// Why not, or what was odd about the reply.
    pub detail: String,
}

fn first_line(s: &str) -> String {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(200).collect()
}

/// How requests are made, in words: for `refresh` and `status`.
pub fn route(cfg: &Config) -> Result<String, String> {
    match cfg.native {
        true => Ok(format!("through {}", panelcli::locate()?.display())),
        false => Ok(format!("over {}", cfg.socket.display())),
    }
}

fn via_cpcmd(service: &str, args: &[Arg], timeout: Duration) -> Result<Answer, String> {
    let bin = panelcli::locate()?;
    let name = panel::command_name(service);
    let mut argv = vec![OsString::from(&name)];
    argv.extend(cli_words(args)?);
    let out = panelcli::run(&bin, &argv, timeout)?;
    let value = json::parse_lenient(&out.stdout);
    let ok = out.status == Some(0);
    let detail = {
        let said = match first_line(&out.stderr) {
            e if e.is_empty() => first_line(&out.stdout),
            e => e,
        };
        let status = out.status.map(|s| s.to_string()).unwrap_or_else(|| "signal".into());
        match (ok && value.is_some(), said.is_empty()) {
            (true, _) => String::new(),
            (false, true) => format!("{} returned nothing usable (exit {})", name, status),
            (false, false) => format!("{} failed (exit {}): {}", name, status, said),
        }
    };
    Ok(Answer { value, raw: out.stdout, ok, detail })
}

/// Call `service` with command-line style arguments.
///
/// `Err` means the panel could not be reached at all; a call the panel
/// rejected comes back as an `Answer` with `ok == false`.
pub fn call(cfg: &Config, service: &str, args: &[&str], timeout: Duration) -> Result<Answer, String> {
    let args: Vec<Arg> = args.iter().map(|a| Arg::Cli(a.as_bytes().to_vec())).collect();
    call_args(cfg, service, &args, timeout)
}

/// `call`, for arguments that are not all command-line text.
pub fn call_args(cfg: &Config, service: &str, args: &[Arg], timeout: Duration) -> Result<Answer, String> {
    if cfg.native {
        return via_cpcmd(service, args, timeout);
    }
    let method = panel::method_name(service);
    let values = args.iter().map(Arg::to_json).collect::<Result<Vec<_>, _>>()?;
    match panel::call(&cfg.socket, &method, &values, timeout) {
        Ok(reply) => Ok(Answer { value: Some(reply.value), raw: String::new(), ok: true, detail: String::new() }),
        Err(CallError::Failed { error, .. }) => Ok(Answer {
            value: None,
            raw: String::new(),
            ok: false,
            detail: format!("{} failed: {}", method, first_line(&error)),
        }),
        Err(e) => Err(e.text().to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    // The runner's configuration: the socket, whoever calls.
    fn cfg_at(tag: &str) -> Config {
        let mut cfg = Config::from_env();
        assert!(!cfg.native);
        cfg.socket = std::env::temp_dir().join(format!("cpcmd-test-backend-{}-{}.sock", tag, std::process::id()));
        let _ = std::fs::remove_file(&cfg.socket);
        cfg
    }

    #[test]
    fn a_call_goes_over_the_socket() {
        let cfg = cfg_at("ok");
        let listener = UnixListener::bind(&cfg.socket).unwrap();
        let server = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut request = String::new();
            let _ = BufReader::new(conn.try_clone().unwrap()).read_line(&mut request);
            let _ = conn.write_all(b"{\"return\":[\"a\"],\"error\":false,\"messages\":[]}\n");
            request
        });
        let answer = call(&cfg, "file:stat", &["/x", "[a:1]"], Duration::from_secs(5)).unwrap();
        assert_eq!(server.join().unwrap(), "{\"cmd\":\"file_stat\",\"args\":[\"\\/x\",{\"a\":1}]}\n");
        assert!(answer.ok);
        assert_eq!(answer.value.map(|v| json::encode(&v)).as_deref(), Some(r#"["a"]"#));
        let _ = std::fs::remove_file(&cfg.socket);
    }

    #[test]
    fn no_socket_is_an_error_and_nothing_else_is_tried() {
        let cfg = cfg_at("none");
        let why = call(&cfg, "common:whoami", &[], Duration::from_secs(1)).err().unwrap();
        assert!(why.starts_with(&format!("Cannot connect to {}", cfg.socket.display())), "{}", why);
    }
}
