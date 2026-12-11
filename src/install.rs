//! `cpcmd-autocomplete install` and `remove`: the completion for one user.
//!
//! The rules go into the user's bash startup files as a few marked lines:
//!
//! ```text
//! # >>> cpcmd-autocomplete >>>
//! # ...
//! case $- in *i*)
//!     if [ -n "${BASH_VERSION-}" ] && command -v cpcmd-autocomplete >/dev/null 2>&1; then
//!         eval "$(cpcmd-autocomplete bash)"
//!     fi ;;
//! esac
//! # <<< cpcmd-autocomplete <<<
//! ```
//!
//! bash reads `~/.bashrc` for an interactive shell that is not a login
//! shell, and for a login shell (ssh, `su -`) the first there is of
//! `~/.bash_profile`, `~/.bash_login` and `~/.profile` -- and `~/.bashrc`
//! then only if that file reads it.  So the lines go into `~/.bashrc`, and
//! into the login file as well unless it reads `~/.bashrc`.  With no login
//! file at all, `~/.profile` is made for them: being last in bash's list, it
//! keeps no other file from being read.
//!
//! The lines do nothing in a shell that is not interactive (`~/.bashrc` is
//! also read for commands run over ssh), nothing in a shell that is not bash
//! (`~/.profile` is read by others, hence the plain `sh` syntax), and
//! nothing once the program is gone.  Everything between the markers belongs
//! to this program: `install` puts the lines there or brings them up to
//! date, `remove` takes them out, and neither touches any other line.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{chown, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub const BEGIN: &str = "# >>> cpcmd-autocomplete >>>";
pub const END: &str = "# <<< cpcmd-autocomplete <<<";
const NAME: &str = "cpcmd-autocomplete";

/// How the lines in the startup file reach this program.
#[derive(Debug, PartialEq)]
pub enum Program {
    /// By name: it is the `cpcmd-autocomplete` that PATH leads to.
    OnPath,
    /// By its full path, because PATH leads elsewhere or nowhere.
    At(PathBuf),
}

/// How a startup file should call the program that is running now.
pub fn program() -> Program {
    let me = match std::env::current_exe().and_then(fs::canonicalize) {
        Ok(me) => me,
        Err(_) => return Program::OnPath,
    };
    let found = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(NAME))
        .find(|p| p.is_file());
    match found.and_then(|p| fs::canonicalize(p).ok()) {
        Some(on_path) if on_path == me => Program::OnPath,
        _ => Program::At(me),
    }
}

/// A word for a shell script, quoted where it needs to be.
pub fn shell_word(text: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-./:@%+,=".contains(c);
    if !text.is_empty() && text.chars().all(plain) {
        return text.to_string();
    }
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The marked lines, ending in a newline.
pub fn block(program: &Program) -> String {
    // sh syntax throughout: ~/.profile is read by shells other than bash
    let body = match program {
        Program::OnPath => format!(
            "case $- in *i*)\n    if [ -n \"${{BASH_VERSION-}}\" ] && command -v {name} >/dev/null 2>&1; then\n        eval \"$({name} bash)\"\n    fi ;;\nesac\n",
            name = NAME
        ),
        Program::At(path) => {
            let path = shell_word(&path.to_string_lossy());
            format!(
                "case $- in *i*)\n    if [ -n \"${{BASH_VERSION-}}\" ] && [ -x {path} ]; then\n        CPCMD_AUTOCOMPLETE_BIN={path}\n        eval \"$(\"$CPCMD_AUTOCOMPLETE_BIN\" bash)\"\n    fi ;;\nesac\n",
                path = path
            )
        }
    };
    format!(
        "{}\n# Completion for cpcmd in interactive bash.  Added by \"{} install\";\n# \"{} remove\" takes these lines out again.\n{}{}\n",
        BEGIN, NAME, NAME, body, END
    )
}

/// What has to happen to the file.
#[derive(Debug, PartialEq)]
pub enum Change {
    /// Add these bytes at the end; nothing that is there changes.
    Append(Vec<u8>),
    /// The file's new content.
    Rewrite(Vec<u8>),
    Nothing,
}

/// Is this line the marker, give or take blanks around it (and a CR)?
fn is_marker(line: &[u8], marker: &str) -> bool {
    let blank = |b: &u8| b.is_ascii_whitespace();
    let start = line.iter().position(|b| !blank(b)).unwrap_or(line.len());
    let end = line.iter().rposition(|b| !blank(b)).map_or(start, |i| i + 1);
    &line[start..end] == marker.as_bytes()
}

/// The marked stretches of `lines`, as (first, last) line numbers.  A start
/// without an end is nothing this program wrote, and is not guessed at.
fn marked(lines: &[&[u8]]) -> Result<Vec<(usize, usize)>, String> {
    let mut found = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if is_marker(lines[i], BEGIN) {
            let end = (i + 1..lines.len())
                .find(|j| is_marker(lines[*j], END))
                .ok_or_else(|| format!("line {} starts the {} lines, but nothing ends them (\"{}\"); put that right by hand", i + 1, NAME, END))?;
            found.push((i, end));
            i = end;
        }
        i += 1;
    }
    Ok(found)
}

/// `content` with the marked stretches taken out, and `block` put where the
/// first of them was.  The blank line in front of a stretch goes with it.
fn rebuilt(content: &[u8], found: &[(usize, usize)], block: Option<&str>) -> Vec<u8> {
    let lines: Vec<&[u8]> = content.split(|b| *b == b'\n').collect();
    let mut out: Vec<&[u8]> = Vec::with_capacity(lines.len());
    let mut next = 0;
    for (n, (first, last)) in found.iter().enumerate() {
        out.extend_from_slice(&lines[next..*first]);
        match block {
            Some(block) if n == 0 => out.extend(block.trim_end_matches('\n').split('\n').map(str::as_bytes)),
            _ => {
                if out.last().is_some_and(|line| line.is_empty()) {
                    out.pop();
                }
            }
        }
        next = last + 1;
    }
    out.extend_from_slice(&lines[next..]);
    out.join(&b'\n')
}

/// What `install` has to do to a file that reads `content`.
pub fn add(content: &[u8], block: &str) -> Result<Change, String> {
    let lines: Vec<&[u8]> = content.split(|b| *b == b'\n').collect();
    let found = marked(&lines)?;
    if found.is_empty() {
        // one blank line in front, which `remove` takes out again
        let lead: &[u8] = match content {
            [] => b"",
            [.., b'\n'] => b"\n",
            _ => b"\n\n",
        };
        return Ok(Change::Append([lead, block.as_bytes()].concat()));
    }
    let new = rebuilt(content, &found, Some(block));
    Ok(if new == content { Change::Nothing } else { Change::Rewrite(new) })
}

/// What `remove` has to do to a file that reads `content`.
pub fn take_out(content: &[u8]) -> Result<Change, String> {
    let lines: Vec<&[u8]> = content.split(|b| *b == b'\n').collect();
    let found = marked(&lines)?;
    if found.is_empty() {
        return Ok(Change::Nothing);
    }
    Ok(Change::Rewrite(rebuilt(content, &found, None)))
}

/// What was done to the file.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Done {
    Created,
    Added,
    Updated,
    AlreadyThere,
    Removed,
    NotThere,
}

/// The caller's home directory, where the startup files are.
pub fn home() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set; name the startup file with -f FILE".to_string())
}

/// What bash reads for an interactive shell that is not a login shell.
pub const BASHRC: &str = ".bashrc";

/// What bash looks for at the start of a login shell, in this order; it
/// reads the first there is and none of the others.
pub const LOGIN_FILES: [&str; 3] = [".bash_profile", ".bash_login", ".profile"];

/// Every startup file of `home` that may hold the lines.
pub fn startup_files(home: &Path) -> Vec<PathBuf> {
    std::iter::once(BASHRC).chain(LOGIN_FILES).map(|name| home.join(name)).collect()
}

/// Does a startup file that reads `content` read `~/.bashrc` in turn?  It
/// does if a line that is not a comment has `.` or `source` followed by a
/// path that ends in `.bashrc`, which is how the usual files put it:
///
/// ```text
/// [ -f ~/.bashrc ] && . ~/.bashrc
/// if [ -f "$HOME/.bashrc" ]; then source "$HOME/.bashrc"; fi
/// ```
///
/// A file that gets there some other way is taken not to, and is given the
/// lines itself; they are then read twice in a login shell, which does no
/// harm.
pub fn reads_bashrc(content: &[u8]) -> bool {
    let text = String::from_utf8_lossy(content);
    text.lines().any(|line| {
        let words: Vec<&str> = line
            .split(|c: char| c.is_whitespace() || ";&|()".contains(c))
            .filter(|w| !w.is_empty())
            .take_while(|w| !w.starts_with('#'))
            .collect();
        words.windows(2).any(|pair| {
            let path = pair[1].trim_matches(|c| c == '"' || c == '\'');
            matches!(pair[0], "." | "source") && (path == BASHRC || path.ends_with("/.bashrc"))
        })
    })
}

/// What a login shell reads in a home directory.
#[derive(Debug, PartialEq)]
pub enum Login {
    /// This file, which reads `~/.bashrc`: the lines there reach it.
    ThroughBashrc(PathBuf),
    /// This file, which does not: it needs the lines itself.
    Own(PathBuf),
    /// No login file; `~/.profile`, named here, is to be made.
    Missing(PathBuf),
}

/// The login file of `home`, as bash would choose it.
pub fn login(home: &Path) -> Result<Login, String> {
    for name in LOGIN_FILES {
        let file = home.join(name);
        if let Some(content) = read(&file)? {
            return Ok(match reads_bashrc(&content) {
                true => Login::ThroughBashrc(file),
                false => Login::Own(file),
            });
        }
    }
    Ok(Login::Missing(home.join(".profile")))
}

/// Does `file` hold the marked lines?
pub fn has_lines(file: &Path) -> Result<bool, String> {
    Ok(match read(file)? {
        Some(content) => !marked(&content.split(|b| *b == b'\n').collect::<Vec<_>>())?.is_empty(),
        None => false,
    })
}

fn read(file: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(file) {
        Ok(content) => Ok(Some(content)),
        // no file, or a link to none
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {}", file.display(), e)),
    }
}

/// Add to the end of the file, making it if need be.  A link is followed.
fn append(file: &Path, bytes: &[u8], new: bool) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("{}: {}", file.display(), e);
    let mut f = OpenOptions::new().append(true).create(true).mode(0o644).open(file).map_err(fail)?;
    f.write_all(bytes).map_err(fail)?;
    if new && crate::config::euid() == 0 {
        // made by root in someone's home (sudo): it is theirs
        if let Some(dir) = file.parent().and_then(|d| fs::metadata(d).ok()).filter(|d| d.uid() != 0) {
            let _ = chown(file, Some(dir.uid()), Some(dir.gid()));
        }
    }
    Ok(())
}

/// Give the file new content in one step: readers see the old file or the
/// new one.  A link stays a link; owner and mode stay what they were.
fn replace(file: &Path, bytes: &[u8]) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("{}: {}", file.display(), e);
    let target = fs::canonicalize(file).map_err(fail)?;
    let meta = fs::metadata(&target).map_err(fail)?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", target.display()));
    }
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = target.with_file_name(format!(".{}.{}.{}.tmp", name, NAME, std::process::id()));
    let staged = (|| -> std::io::Result<()> {
        let mut f = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(meta.mode() & 0o7777))?;
        let made = fs::metadata(&tmp)?;
        if made.uid() != meta.uid() || made.gid() != meta.gid() {
            chown(&tmp, Some(meta.uid()), Some(meta.gid()))?;
        }
        fs::rename(&tmp, &target)
    })();
    match staged {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            if e.kind() == ErrorKind::PermissionDenied {
                // a file we may write in a directory we may not: write it where it is
                return fs::write(&target, bytes).map_err(fail);
            }
            Err(fail(e))
        }
    }
}

fn regular(file: &Path) -> Result<(), String> {
    match fs::metadata(file) {
        Ok(m) if !m.is_file() => Err(format!("{} is not a regular file", file.display())),
        _ => Ok(()),
    }
}

/// What `install` would do to `file`, without doing it.
pub fn plan_install(file: &Path, block: &str) -> Result<(Done, Change), String> {
    regular(file)?;
    Ok(match read(file)? {
        None => (Done::Created, Change::Append(block.as_bytes().to_vec())),
        Some(content) => match add(&content, block)? {
            Change::Nothing => (Done::AlreadyThere, Change::Nothing),
            change @ Change::Append(_) => (Done::Added, change),
            change @ Change::Rewrite(_) => (Done::Updated, change),
        },
    })
}

/// What `remove` would do to `file`, without doing it.
pub fn plan_remove(file: &Path) -> Result<(Done, Change), String> {
    regular(file)?;
    Ok(match read(file)? {
        None => (Done::NotThere, Change::Nothing),
        Some(content) => match take_out(&content)? {
            Change::Nothing => (Done::NotThere, Change::Nothing),
            change => (Done::Removed, change),
        },
    })
}

/// Do to `file` what was planned for it.
pub fn apply(file: &Path, plan: (Done, Change)) -> Result<Done, String> {
    let (done, change) = plan;
    match change {
        Change::Nothing => {}
        Change::Append(bytes) => append(file, &bytes, done == Done::Created)?,
        Change::Rewrite(bytes) => replace(file, &bytes)?,
    }
    Ok(done)
}

/// Put the marked lines into `file`, or bring them up to date.
pub fn install(file: &Path, block: &str) -> Result<Done, String> {
    apply(file, plan_install(file, block)?)
}

/// Take the marked lines out of `file`.
pub fn remove(file: &Path) -> Result<Done, String> {
    apply(file, plan_remove(file)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines() -> String {
        block(&Program::OnPath)
    }

    fn after(change: Change, content: &[u8]) -> Vec<u8> {
        match change {
            Change::Append(bytes) => [content, &bytes].concat(),
            Change::Rewrite(bytes) => bytes,
            Change::Nothing => content.to_vec(),
        }
    }

    #[test]
    fn the_lines() {
        assert_eq!(
            block(&Program::OnPath),
            "# >>> cpcmd-autocomplete >>>\n\
             # Completion for cpcmd in interactive bash.  Added by \"cpcmd-autocomplete install\";\n\
             # \"cpcmd-autocomplete remove\" takes these lines out again.\n\
             case $- in *i*)\n    \
             if [ -n \"${BASH_VERSION-}\" ] && command -v cpcmd-autocomplete >/dev/null 2>&1; then\n        \
             eval \"$(cpcmd-autocomplete bash)\"\n    \
             fi ;;\n\
             esac\n\
             # <<< cpcmd-autocomplete <<<\n"
        );
        let at = block(&Program::At(PathBuf::from("/opt/my tools/cpcmd-autocomplete")));
        assert!(at.contains("    if [ -n \"${BASH_VERSION-}\" ] && [ -x '/opt/my tools/cpcmd-autocomplete' ]; then\n"));
        assert!(at.contains("        CPCMD_AUTOCOMPLETE_BIN='/opt/my tools/cpcmd-autocomplete'\n"));
        assert!(at.contains("        eval \"$(\"$CPCMD_AUTOCOMPLETE_BIN\" bash)\"\n"));
        // nothing that only bash understands: ~/.profile is read by sh as well
        for text in [block(&Program::OnPath), at] {
            assert!(!text.contains("[["), "{}", text);
        }
        assert_eq!(shell_word("/usr/bin/cpcmd-autocomplete"), "/usr/bin/cpcmd-autocomplete");
        assert_eq!(shell_word("it's"), "'it'\\''s'");
        assert_eq!(shell_word(""), "''");
    }

    #[test]
    fn install_then_remove_gives_the_file_back() {
        let b = lines();
        for original in ["", "alias ll='ls -l'\n", "a\n\nb\n", "a\n\n", "\n", "export X=1\r\nPS1='$ '\n", "\u{e9}\n"] {
            let installed = after(add(original.as_bytes(), &b).unwrap(), original.as_bytes());
            assert!(installed.starts_with(original.as_bytes()), "{:?}", original);
            assert!(installed.ends_with(b.as_bytes()));
            // a second install changes nothing
            assert_eq!(add(&installed, &b).unwrap(), Change::Nothing);
            let removed = after(take_out(&installed).unwrap(), &installed);
            assert_eq!(String::from_utf8_lossy(&removed), original);
            assert_eq!(take_out(&removed).unwrap(), Change::Nothing);
        }
        // a last line without its newline gets one
        let installed = after(add(b"PS1='$ '", &b).unwrap(), b"PS1='$ '");
        assert_eq!(installed, format!("PS1='$ '\n\n{}", b).into_bytes());
        assert_eq!(after(take_out(&installed).unwrap(), &installed), b"PS1='$ '\n");
    }

    #[test]
    fn only_the_marked_lines_change() {
        let b = lines();
        let old = format!("{}\nold line one\nold line two\n{}\n", BEGIN, END);
        // brought up to date where they stand
        let file = format!("first\n\n{}\nlast\n", old);
        assert_eq!(add(file.as_bytes(), &b).unwrap(), Change::Rewrite(format!("first\n\n{}\nlast\n", b).into_bytes()));
        assert_eq!(take_out(file.as_bytes()).unwrap(), Change::Rewrite(b"first\n\nlast\n".to_vec()));
        // a second copy goes; indentation and CR on the markers are tolerated
        let twice = format!("a\n\n{}b\n\n  {}\r\nx\n{}  \nc\n", b, BEGIN, END);
        assert_eq!(add(twice.as_bytes(), &b).unwrap(), Change::Rewrite(format!("a\n\n{}b\nc\n", b).into_bytes()));
        assert_eq!(take_out(twice.as_bytes()).unwrap(), Change::Rewrite(b"a\nb\nc\n".to_vec()));
        // text that only resembles a marker is left alone
        let near = "# >>> cpcmd-autocomplete >>> (mine)\necho # <<< cpcmd-autocomplete <<<\n";
        assert_eq!(take_out(near.as_bytes()).unwrap(), Change::Nothing);
        assert!(matches!(add(near.as_bytes(), &b).unwrap(), Change::Append(_)));
        // an end without a start is just a line
        assert_eq!(take_out(format!("{}\nx\n", END).as_bytes()).unwrap(), Change::Nothing);
    }

    #[test]
    fn a_start_without_an_end_is_refused() {
        let broken = format!("a\n{}\nif true; then\n", BEGIN);
        let why = add(broken.as_bytes(), &lines()).unwrap_err();
        assert!(why.starts_with("line 2 starts the cpcmd-autocomplete lines, but nothing ends them"), "{}", why);
        assert!(take_out(broken.as_bytes()).is_err());
    }

    #[test]
    fn which_files_read_bashrc() {
        for yes in [
            ". ~/.bashrc",
            "source ~/.bashrc\n",
            "[ -f ~/.bashrc ] && . ~/.bashrc",
            "# .bash_profile\n\nif [ -f ~/.bashrc ]; then\n\t. ~/.bashrc\nfi\n",
            "if [ -n \"$BASH_VERSION\" ]; then\n    if [ -f \"$HOME/.bashrc\" ]; then\n\t. \"$HOME/.bashrc\"\n    fi\nfi\n",
            "test -r \"${HOME}/.bashrc\" && source \"${HOME}/.bashrc\"; export X=1",
            "[[ -f ~/.bashrc ]] && { . ~/.bashrc; }",
            "(source '/home/sam/.bashrc')",
            ". .bashrc   # relative, from the home directory",
            "export EDITOR=vi\r\n. ~/.bashrc\r\n",
        ] {
            assert!(reads_bashrc(yes.as_bytes()), "{:?}", yes);
        }
        for no in [
            "",
            "export EDITOR=vi\n",
            "# . ~/.bashrc",
            "   # source ~/.bashrc",
            "export PATH=$PATH:~/bin   # . ~/.bashrc used to be here",
            "alias rc='vi ~/.bashrc'",
            "[ -f ~/.bashrc ] && echo there",
            ". /etc/bashrc",
            ". ~/.bashrc.local",
            "source ~/.profile",
            "cat ~/.bashrc",
        ] {
            assert!(!reads_bashrc(no.as_bytes()), "{:?}", no);
        }
    }

    #[test]
    fn the_login_file() {
        let home = scratch("login");
        // none: ~/.profile is the one to make
        assert_eq!(login(&home).unwrap(), Login::Missing(home.join(".profile")));
        assert_eq!(startup_files(&home), [".bashrc", ".bash_profile", ".bash_login", ".profile"].map(|n| home.join(n)));
        // bash reads the first there is of the three, whatever the others say
        fs::write(home.join(".profile"), "export EDITOR=vi\n").unwrap();
        assert_eq!(login(&home).unwrap(), Login::Own(home.join(".profile")));
        fs::write(home.join(".bash_login"), ". ~/.bashrc\n").unwrap();
        assert_eq!(login(&home).unwrap(), Login::ThroughBashrc(home.join(".bash_login")));
        fs::write(home.join(".bash_profile"), "umask 022\n").unwrap();
        assert_eq!(login(&home).unwrap(), Login::Own(home.join(".bash_profile")));
        fs::write(home.join(".bash_profile"), "[ -f ~/.bashrc ] && . ~/.bashrc\n").unwrap();
        assert_eq!(login(&home).unwrap(), Login::ThroughBashrc(home.join(".bash_profile")));
        // a link to nothing is no file
        fs::remove_file(home.join(".bash_profile")).unwrap();
        std::os::unix::fs::symlink("gone", home.join(".bash_profile")).unwrap();
        assert_eq!(login(&home).unwrap(), Login::ThroughBashrc(home.join(".bash_login")));

        assert!(!has_lines(&home.join(".bashrc")).unwrap());
        install(&home.join(".bashrc"), &lines()).unwrap();
        assert!(has_lines(&home.join(".bashrc")).unwrap());
        assert!(!has_lines(&home.join(".profile")).unwrap());
        let _ = fs::remove_dir_all(&home);
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cpcmd-test-install-{}-{}", tag, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn files() {
        let dir = scratch("files");
        let rc = dir.join(".bashrc");
        let b = lines();

        // no file yet
        assert_eq!(plan_remove(&rc).unwrap().0, Done::NotThere);
        assert_eq!(install(&rc, &b).unwrap(), Done::Created);
        assert_eq!(fs::read_to_string(&rc).unwrap(), b);
        assert_eq!(install(&rc, &b).unwrap(), Done::AlreadyThere);
        assert_eq!(remove(&rc).unwrap(), Done::Removed);
        assert_eq!(fs::read_to_string(&rc).unwrap(), "");
        assert_eq!(remove(&rc).unwrap(), Done::NotThere);

        // an existing file keeps its content and its mode
        fs::write(&rc, "alias ll='ls -l'\n").unwrap();
        fs::set_permissions(&rc, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(install(&rc, &b).unwrap(), Done::Added);
        assert_eq!(fs::read_to_string(&rc).unwrap(), format!("alias ll='ls -l'\n\n{}", b));
        let other = block(&Program::At(PathBuf::from("/opt/x/cpcmd-autocomplete")));
        assert_eq!(install(&rc, &other).unwrap(), Done::Updated);
        assert_eq!(fs::read_to_string(&rc).unwrap(), format!("alias ll='ls -l'\n\n{}", other));
        assert_eq!(fs::metadata(&rc).unwrap().mode() & 0o7777, 0o600);
        assert_eq!(remove(&rc).unwrap(), Done::Removed);
        assert_eq!(fs::read_to_string(&rc).unwrap(), "alias ll='ls -l'\n");
        assert_eq!(fs::metadata(&rc).unwrap().mode() & 0o7777, 0o600);
        // nothing of ours is left beside it
        let names: Vec<String> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names, [".bashrc"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_link_stays_a_link() {
        let dir = scratch("link");
        fs::create_dir_all(dir.join("dotfiles")).unwrap();
        let real = dir.join("dotfiles/bashrc");
        let rc = dir.join(".bashrc");
        fs::write(&real, "PS1='$ '\n").unwrap();
        std::os::unix::fs::symlink("dotfiles/bashrc", &rc).unwrap();
        let b = lines();
        assert_eq!(install(&rc, &b).unwrap(), Done::Added);
        let other = block(&Program::At(PathBuf::from("/opt/x/cpcmd-autocomplete")));
        assert_eq!(install(&rc, &other).unwrap(), Done::Updated);
        assert!(fs::symlink_metadata(&rc).unwrap().file_type().is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), format!("PS1='$ '\n\n{}", other));
        assert_eq!(remove(&rc).unwrap(), Done::Removed);
        assert!(fs::symlink_metadata(&rc).unwrap().file_type().is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), "PS1='$ '\n");

        // a link to nothing: the file is made where the link points
        let dangling = dir.join(".bashrc2");
        std::os::unix::fs::symlink("dotfiles/missing", &dangling).unwrap();
        assert_eq!(install(&dangling, &b).unwrap(), Done::Created);
        assert_eq!(fs::read_to_string(dir.join("dotfiles/missing")).unwrap(), b);

        // not a file at all
        assert!(install(&dir.join("dotfiles"), &b).unwrap_err().ends_with("is not a regular file"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_file_is_left_as_it_is() {
        let dir = scratch("broken");
        let rc = dir.join(".bashrc");
        let broken = format!("a\n{}\nif true; then\n", BEGIN);
        fs::write(&rc, &broken).unwrap();
        assert!(install(&rc, &lines()).is_err());
        assert!(remove(&rc).is_err());
        assert_eq!(fs::read_to_string(&rc).unwrap(), broken);
        let _ = fs::remove_dir_all(&dir);
    }
}
