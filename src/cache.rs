//! On-disk cache: atomic writes, age checks, advisory locks and detached
//! background refreshes.
//!
//! The cache is what keeps PHP out of the TAB path.  A completion only ever
//! reads small text files; anything that needs `cpcmd` is done by a detached
//! copy of this binary, and stale data is served while that runs.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

extern "C" {
    fn setsid() -> i32;
}

/// A lock older than this belongs to a refresh that died without cleaning up.
const LOCK_STALE_SECS: u64 = 900;

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Age {
    Missing,
    Fresh,
    Stale,
}

pub struct Cache {
    pub dir: PathBuf,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn age_secs(path: &Path) -> Option<u64> {
    let m = fs::metadata(path).ok()?.modified().ok()?;
    Some(SystemTime::now().duration_since(m).map(|d| d.as_secs()).unwrap_or(0))
}

impl Cache {
    /// Open (creating if needed) a cache directory that only `uid` can write.
    /// Completions are typed into a root shell, so a directory someone else
    /// could plant files in is refused outright.
    pub fn open(dir: &Path, uid: u32) -> Result<Cache, String> {
        if !dir.exists() {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(|e| format!("cannot create {}: {}", dir.display(), e))?;
        }
        let md = fs::metadata(dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
        if !md.is_dir() {
            return Err(format!("{} is not a directory", dir.display()));
        }
        if md.uid() != uid {
            return Err(format!("{} is not owned by uid {}", dir.display(), uid));
        }
        if md.mode() & 0o022 != 0 {
            return Err(format!("{} is writable by group or others", dir.display()));
        }
        Ok(Cache { dir: dir.to_path_buf() })
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub fn age(&self, name: &str, ttl: u64) -> Age {
        match age_secs(&self.path(name)) {
            None => Age::Missing,
            Some(a) if a <= ttl => Age::Fresh,
            Some(_) => Age::Stale,
        }
    }

    pub fn exists(&self, name: &str) -> bool {
        self.path(name).exists()
    }

    /// Exists and was modified within the last `secs` seconds.
    pub fn recent(&self, name: &str, secs: u64) -> bool {
        matches!(age_secs(&self.path(name)), Some(a) if a <= secs)
    }

    pub fn read(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.path(name)).ok()
    }

    /// Write via a temporary file and rename, so readers never see a partial file.
    pub fn write(&self, name: &str, data: &[u8]) -> io::Result<()> {
        let tmp = self.dir.join(format!(".{}.{}.tmp", name, std::process::id()));
        {
            let mut f = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
            f.write_all(data)?;
        }
        let renamed = fs::rename(&tmp, self.path(name));
        if renamed.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        renamed
    }

    pub fn remove(&self, name: &str) {
        let _ = fs::remove_file(self.path(name));
    }

    /// Is the lock held by a process that is still alive?
    pub fn locked(&self, name: &str) -> bool {
        self.recent(name, LOCK_STALE_SECS) && self.holder_alive(name)
    }

    /// A lock records its owner's pid; a refresh that was killed leaves a
    /// lock whose pid is gone, which must not block the next one.
    fn holder_alive(&self, name: &str) -> bool {
        match self.read(name).and_then(|t| t.trim().parse::<u32>().ok()) {
            Some(pid) => Path::new(&format!("/proc/{}", pid)).exists() || !Path::new("/proc/self").exists(),
            None => true, // just created, pid not written yet
        }
    }

    /// Take an exclusive lock, or `None` if another process holds it.
    pub fn lock(&self, name: &str) -> Option<Lock> {
        let path = self.path(name);
        for attempt in 0..2 {
            match OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
                Ok(mut f) => {
                    let _ = writeln!(f, "{}", std::process::id());
                    return Some(Lock { path });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempt == 0 => {
                    if self.locked(name) {
                        return None;
                    }
                    let _ = fs::remove_file(&path);
                }
                Err(_) => return None,
            }
        }
        None
    }

    /// `(name, size, age in seconds)` for every regular cache file.
    pub fn entries(&self) -> Vec<(String, u64, u64)> {
        let mut out = Vec::new();
        if let Ok(rd) = fs::read_dir(&self.dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if let Ok(md) = e.metadata() {
                    if md.is_file() {
                        out.push((name, md.len(), age_secs(&e.path()).unwrap_or(0)));
                    }
                }
            }
        }
        out.sort();
        out
    }

    pub fn clear(&self) -> usize {
        let mut n = 0;
        for (name, _, _) in self.entries() {
            if fs::remove_file(self.path(&name)).is_ok() {
                n += 1;
            }
        }
        n
    }
}

pub struct Lock {
    path: PathBuf,
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Re-run this binary detached from the terminal and from bash's pipe, so the
/// completion returns immediately while the refresh carries on.
pub fn spawn_background(args: &[String]) -> bool {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(_) => return false,
    };
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // SAFETY: setsid(2) is async-signal-safe and touches no memory; it runs
    // in the forked child before exec.  Its only failure mode (already a
    // session leader) cannot occur right after fork and is harmless anyway.
    unsafe {
        cmd.pre_exec(|| {
            setsid();
            Ok(())
        });
    }
    cmd.spawn().is_ok()
}

/// Poll `done` until it holds or `timeout_ms` passes.
pub fn wait_for(timeout_ms: u64, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Append a line to the refresh log (best effort, size-capped).
pub fn log(cache: &Cache, msg: &str) {
    let path = cache.path("refresh.log");
    if fs::metadata(&path).map(|m| m.len() > 256 * 1024).unwrap_or(false) {
        let _ = fs::remove_file(&path);
    }
    if let Ok(mut f) = OpenOptions::new().append(true).create(true).mode(0o600).open(&path) {
        let _ = writeln!(f, "{} [{}] {}", now(), std::process::id(), msg);
    }
}
