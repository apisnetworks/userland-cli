//! The panel's own `cpcmd`: the PHP command-line program that ships with
//! ApisCP.  The panel's socket serves accounts and refuses everyone else,
//! root included, so for those callers the completion broker asks through
//! this program instead.  Never on the TAB path.
//!
//! This project's runner is called `cpcmd` too, so finding "cpcmd" needs
//! care: a candidate that is this project's program is passed over.

use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Where the panel keeps it when PATH does not lead there.
pub const FALLBACKS: &[&str] = &["/usr/local/apnscp/bin/cpcmd", "/usr/local/apnscp/bin/cmd", "/usr/local/sbin/cpcmd"];

/// Text that this project's `cpcmd` carries (it is in its `--help`) and the
/// panel's does not.
const OUR_MARK: &[u8] = b"cpcmd-autocomplete info COMMAND";

fn executable(p: &Path) -> bool {
    std::fs::metadata(p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

fn file_id(p: &Path) -> Option<(u64, u64)> {
    std::fs::metadata(p).ok().map(|m| (m.dev(), m.ino()))
}

/// Is `p` this project's `cpcmd` (or this very program) rather than the
/// panel's?  The copy installed beside us is known by being that file; one
/// anywhere else by being a compiled program that carries our text.
fn ours(p: &Path) -> bool {
    let id = file_id(p);
    if let Ok(me) = std::env::current_exe() {
        if id.is_some() && (id == file_id(&me) || me.parent().is_some_and(|dir| id == file_id(&dir.join("cpcmd")))) {
            return true;
        }
    }
    let mut content = Vec::new();
    let read = std::fs::File::open(p).and_then(|f| f.take(64 << 20).read_to_end(&mut content));
    read.is_ok() && content.starts_with(b"\x7fELF") && content.windows(OUR_MARK.len()).any(|w| w == OUR_MARK)
}

/// The panel's cpcmd: the first `cpcmd` on PATH that is not ours, then the
/// places the panel is known to keep it.
pub fn locate() -> Result<PathBuf, String> {
    locate_in(std::env::var_os("PATH").as_deref(), FALLBACKS)
}

fn locate_in(path: Option<&OsStr>, fallbacks: &[&str]) -> Result<PathBuf, String> {
    let on_path = path
        .map(|path| std::env::split_paths(path).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("cpcmd"));
    on_path.chain(fallbacks.iter().map(PathBuf::from)).find(|p| executable(p) && !ours(p)).ok_or_else(|| {
        let places: Vec<&str> = fallbacks.iter().filter_map(|f| f.rsplit_once('/')).map(|(dir, _)| dir).collect();
        let mut dirs: Vec<&str> = Vec::new();
        for dir in places {
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        format!("the panel's own cpcmd was not found (looked on PATH and in {})", dirs.join(", "))
    })
}

pub struct Output {
    pub stdout: String,
    /// Up to 64 KiB of it.
    pub stderr: String,
    pub status: Option<i32>,
}

/// Run `cpcmd -o json <args>` with a hard timeout, keeping what it prints
/// on both streams.
pub fn run(cpcmd: &Path, args: &[OsString], timeout: Duration) -> Result<Output, String> {
    let started = Instant::now();
    let mut cmd = Command::new(cpcmd);
    cmd.args(["-o", "json"]).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // Keep completion state out of the panel's environment.
    for var in ["COMP_LINE", "COMP_POINT", "COMP_TYPE", "COMP_KEY"] {
        cmd.env_remove(var);
    }
    let mut child = cmd.spawn().map_err(|e| format!("{}: {}", cpcmd.display(), e))?;

    // Drain the pipes on threads so a chatty child can never block on a full pipe.
    let mut out_pipe = child.stdout.take().expect("piped stdout");
    let out_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out_pipe.read_to_end(&mut buf);
        buf
    });
    let mut err_pipe = child.stderr.take().expect("piped stderr");
    let err_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = err_pipe.by_ref().take(64 * 1024).read_to_end(&mut buf);
        let _ = std::io::copy(&mut err_pipe, &mut std::io::sink());
        buf
    });

    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code(),
            Ok(None) => {
                if started.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    let line: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
                    return Err(format!("{} {} timed out after {}s", cpcmd.display(), line.join(" "), timeout.as_secs()));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => return Err(format!("wait failed: {}", e)),
        }
    };
    Ok(Output {
        stdout: String::from_utf8_lossy(&out_thread.join().unwrap_or_default()).into_owned(),
        stderr: String::from_utf8_lossy(&err_thread.join().unwrap_or_default()).into_owned(),
        status,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cpcmd-test-native-{}-{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn script(path: &Path, body: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("#!/bin/sh\n{}\n", body)).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn finds_the_panels_program_and_never_ours() {
        let dir = scratch("locate");
        let none: &[&str] = &[];
        // nothing anywhere
        let path = std::env::join_paths([dir.join("a"), dir.join("b")]).unwrap();
        let why = locate_in(Some(&path), &["/nowhere/bin/cpcmd", "/nowhere/bin/cmd", "/nowhere/sbin/cpcmd"]).unwrap_err();
        assert_eq!(why, "the panel's own cpcmd was not found (looked on PATH and in /nowhere/bin, /nowhere/sbin)");
        // the first on PATH that can be run
        script(&dir.join("b/cpcmd"), "echo b");
        fs::create_dir_all(dir.join("a")).unwrap();
        fs::write(dir.join("a/cpcmd"), "not executable").unwrap();
        assert_eq!(locate_in(Some(&path), none).unwrap(), dir.join("b/cpcmd"));
        // PATH before the known places; those when PATH has none
        let kept = dir.join("kept/cmd");
        script(&kept, "echo kept");
        let kept_text = kept.to_string_lossy().into_owned();
        assert_eq!(locate_in(Some(&path), &[&kept_text]).unwrap(), dir.join("b/cpcmd"));
        assert_eq!(locate_in(None, &[&kept_text]).unwrap(), kept);
        // a relative PATH entry is not searched
        assert!(locate_in(Some(OsStr::new("b:.")), none).is_err());

        // this very program is not the panel's
        let me = std::env::current_exe().unwrap();
        assert!(ours(&me));
        assert!(!ours(&dir.join("b/cpcmd")));
        assert!(!ours(Path::new("/bin/sh")));
        // nor is a compiled program that carries our text, wherever it is
        let mut copy = b"\x7fELF\x02\x01\x01".to_vec();
        copy.extend_from_slice(b"...  \"cpcmd-autocomplete info COMMAND\".  ...");
        fs::write(dir.join("a/cpcmd"), &copy).unwrap();
        fs::set_permissions(dir.join("a/cpcmd"), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(ours(&dir.join("a/cpcmd")));
        assert_eq!(locate_in(Some(&path), none).unwrap(), dir.join("b/cpcmd"));
        // a script that merely mentions the text is still a candidate
        script(&dir.join("a/cpcmd"), "# cpcmd-autocomplete info COMMAND\necho a");
        assert_eq!(locate_in(Some(&path), none).unwrap(), dir.join("a/cpcmd"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn runs_it_for_json() {
        let dir = scratch("run");
        let bin = dir.join("cpcmd");
        script(&bin, "echo \"$#:$1:$2:$3:$4\"; echo \"${COMP_LINE-unset}\" >&2; exit 3");
        let out = run(&bin, &["misc:command-info".into(), "file:*".into()], Duration::from_secs(10)).unwrap();
        assert_eq!(out.stdout, "4:-o:json:misc:command-info:file:*\n");
        assert_eq!(out.stderr, "unset\n");
        assert_eq!(out.status, Some(3));
        script(&bin, "sleep 30");
        let why = run(&bin, &["misc:list-commands".into()], Duration::from_millis(200)).err().unwrap();
        assert!(why.ends_with("cpcmd misc:list-commands timed out after 0s"), "{}", why);
        assert!(run(&dir.join("missing"), &[], Duration::from_secs(1)).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
