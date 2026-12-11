//! panel-userland-cli: ApisCP's API from the shell.
//!
//! Two programs are built on this library:
//!
//! * `cpcmd` runs one API command and prints the result;
//! * `cpcmd-autocomplete` answers bash's completion requests from a cached
//!   index of the panel's API (and keeps that index up to date).
//!
//! Both reach the panel over its local socket; see `panel` and `backend`.
//! The socket refuses callers that are not accounts, so for those the
//! second program asks through the panel's own cpcmd; see `panelcli`.

pub mod backend;
pub mod beacon;
pub mod cache;
pub mod catalog;
pub mod color;
pub mod complete;
pub mod config;
pub mod install;
pub mod json;
pub mod literal;
pub mod named;
pub mod output;
pub mod panel;
pub mod panelcli;
pub mod refresh;
pub mod rules;
pub mod shell;
pub mod sources;
pub mod yaml;

use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Write to stdout, treating a closed pipe as success.
pub fn out(s: &str) -> Result<(), String> {
    let _ = std::io::stdout().lock().write_all(s.as_bytes());
    Ok(())
}

/// The name this program was started under, for its messages.
pub fn program(argv: &[OsString], default: &str) -> String {
    argv.first()
        .map(|a| a.to_string_lossy().rsplit('/').next().unwrap_or("").to_string())
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| default.to_string())
}

/// Turn a command's result into the process exit status.  An empty error
/// message means the failure has been reported already.
pub fn finish(program: &str, result: Result<(), String>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("{}: {}", program, e);
            }
            ExitCode::FAILURE
        }
    }
}
