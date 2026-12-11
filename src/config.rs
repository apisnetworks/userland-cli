//! Runtime configuration (environment).

use std::env;
use std::path::PathBuf;

extern "C" {
    fn geteuid() -> u32;
}

pub fn euid() -> u32 {
    // SAFETY: geteuid(2) has no preconditions and cannot fail.
    unsafe { geteuid() }
}

/// Callers under this uid are system accounts, root among them.  The
/// panel's socket serves accounts only and refuses the rest.
pub const FIRST_ACCOUNT_UID: u32 = 1000;

pub struct Config {
    pub cache_dir: PathBuf,
    /// Seconds before the command catalog is refreshed in the background.
    pub ttl: u64,
    /// Seconds before dynamic value lists (databases, aliases, ...) are refreshed.
    pub data_ttl: u64,
    /// How long a TAB may block on a catalog that does not exist yet.
    pub wait_ms: u64,
    /// How long a TAB may block on a value list that does not exist yet.
    pub data_wait_ms: u64,
    pub hints: bool,
    pub descriptions: bool,
    /// Above this many candidates the listing stays compact (no descriptions).
    pub desc_max: usize,
    pub rules: Option<PathBuf>,
    /// The panel's local socket.
    pub socket: PathBuf,
    /// Seconds an `exec` waits for the panel (Beacon allows 300).
    pub exec_timeout: u64,
    pub euid: u32,
    /// Ask through the panel's own cpcmd instead of the socket.
    pub native: bool,
}

fn num(name: &str, default: u64) -> u64 {
    env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

fn flag(name: &str, default: bool) -> bool {
    match env::var(name) {
        Ok(v) => !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no" | "off" | ""),
        Err(_) => default,
    }
}

fn path(name: &str) -> Option<PathBuf> {
    env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

impl Config {
    pub fn from_env() -> Config {
        let euid = euid();
        let cache_dir = path("CPCMD_CACHE_DIR").unwrap_or_else(|| {
            if euid == 0 {
                PathBuf::from("/var/cache/cpcmd")
            } else if let Some(x) = path("XDG_CACHE_HOME") {
                x.join("cpcmd")
            } else if let Some(h) = path("HOME") {
                h.join(".cache").join("cpcmd")
            } else {
                PathBuf::from(format!("/tmp/cpcmd-{}", euid))
            }
        });
        Config {
            cache_dir,
            ttl: num("CPCMD_TTL", 86_400),
            data_ttl: num("CPCMD_DATA_TTL", 300),
            wait_ms: num("CPCMD_WAIT_MS", 5_000),
            data_wait_ms: num("CPCMD_DATA_WAIT_MS", 1_500),
            hints: flag("CPCMD_HINTS", true),
            descriptions: flag("CPCMD_DESCRIPTIONS", true),
            desc_max: num("CPCMD_DESC_MAX", 40) as usize,
            rules: path("CPCMD_RULES"),
            socket: path("CPCMD_SOCKET").unwrap_or_else(|| PathBuf::from(crate::panel::DEFAULT_SOCKET)),
            exec_timeout: num("CPCMD_TIMEOUT", 300),
            euid,
            native: false,
        }
    }

    /// For the completion broker: a caller the socket refuses (root, or any
    /// uid under 1000) has the index and the value lists built through the
    /// panel's own cpcmd.
    pub fn for_completion() -> Config {
        let mut cfg = Config::from_env();
        cfg.native = cfg.euid < FIRST_ACCOUNT_UID;
        cfg
    }

    /// Who the panel answers as: the socket takes the calling process for
    /// what it is.
    pub fn caller(&self) -> &'static str {
        match self.euid {
            0 => "admin",
            _ => "the current user",
        }
    }

    /// The caller's name in cache file names.
    pub fn caller_key(&self) -> String {
        match self.euid {
            0 => "admin".to_string(),
            uid => format!("self.{}", uid),
        }
    }
}

pub fn fnv1a(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in data {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}
