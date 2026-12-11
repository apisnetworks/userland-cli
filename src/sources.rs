//! Value sources answered straight from the filesystem: paths.
//!
//! The programs run inside the account's own filesystem, so a path typed on
//! the command line is the path the panel sees.

use std::fs;
use std::path::PathBuf;

const MAX_ENTRIES: usize = 20_000;

/// Path candidates for `cur`.  Returns `(candidate, is_directory)`;
/// directories end in `/`.
pub fn complete_path(cur: &str, dirs_only: bool) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let (dir_part, prefix) = match cur.rfind('/') {
        Some(i) => (&cur[..=i], &cur[i + 1..]),
        None => ("", cur),
    };
    let dir = match dir_part {
        "" => PathBuf::from("."),
        dir => PathBuf::from(dir),
    };
    let rd = match fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(_) => return out,
    };
    for e in rd.flatten().take(MAX_ENTRIES) {
        let name = match e.file_name().into_string() {
            Ok(n) => n,
            Err(_) => continue,
        };
        if !name.starts_with(prefix) || (name.starts_with('.') && !prefix.starts_with('.')) {
            continue;
        }
        if name.chars().any(|c| c.is_control()) {
            continue;
        }
        let ft = match e.file_type() {
            Ok(t) => t,
            Err(_) => continue,
        };
        let is_dir = match ft.is_symlink() {
            true => fs::metadata(e.path()).map(|m| m.is_dir()).unwrap_or(false),
            false => ft.is_dir(),
        };
        if dirs_only && !is_dir {
            continue;
        }
        let mut cand = format!("{}{}", dir_part, name);
        if is_dir {
            cand.push('/');
        }
        out.push((cand, is_dir));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Tmp {
            let p = std::env::temp_dir().join(format!("cpcmd-test-{}-{}", tag, std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn paths() {
        let t = Tmp::new("paths");
        fs::create_dir_all(t.0.join("html")).unwrap();
        fs::create_dir_all(t.0.join("my dir")).unwrap();
        fs::write(t.0.join("html/index.php"), "").unwrap();
        fs::write(t.0.join("hello.txt"), "").unwrap();
        fs::write(t.0.join(".hidden"), "").unwrap();
        symlink("html", t.0.join("public")).unwrap();
        symlink("nowhere", t.0.join("broken")).unwrap();
        symlink("loop", t.0.join("loop")).unwrap();
        let base = format!("{}/", t.0.display());
        let names = |cur: &str, dirs: bool| {
            let mut v: Vec<String> =
                complete_path(&format!("{}{}", base, cur), dirs).into_iter().map(|(c, _)| c[base.len()..].to_string()).collect();
            v.sort();
            v
        };
        // dot files only when asked for; a link to a directory is one
        assert_eq!(names("", false), ["broken", "hello.txt", "html/", "loop", "my dir/", "public/"]);
        assert_eq!(names(".", false), [".hidden"]);
        assert_eq!(names("h", false), ["hello.txt", "html/"]);
        assert_eq!(names("h", true), ["html/"]);
        assert_eq!(names("", true), ["html/", "my dir/", "public/"]);
        assert_eq!(names("public/", false), ["public/index.php"]);
        assert!(names("html/", true).is_empty());
        // nothing there: no candidates, no error
        assert!(names("nowhere/", false).is_empty());
        assert!(names("loop/", false).is_empty());
        let mut v = complete_path(&format!("{}h", base), false);
        v.sort();
        assert_eq!(v, [(format!("{}hello.txt", base), false), (format!("{}html/", base), true)]);
    }
}
