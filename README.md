# platform-userland-cli

ApisCP's API from the shell, as two small Rust programs that run inside an
account's own filesystem:

- **`cpcmd`** runs an API command and prints the result, as YAML by default.
  Arguments go by position or by name.
- **`cpcmd-autocomplete`** completes `cpcmd` and `beacon` command lines in
  bash.

Both ask the panel over its local socket, and the panel answers as the user
who runs them.

```
$ cpcmd common:get-load
1: '0.04'
5: '0.01'
15: '0.00'
$ cpcmd -o json common:get-load
{"1":"0.04","5":"0.01","15":"0.00"}

$ cpcmd file:copy /var/www/html /var/www/backup true true false 1
$ cpcmd file:copy --source=/var/www/html --dest=/var/www/backup --depth=1

$ cpcmd wordpress:<TAB><TAB>
fortify  (Restrict write access)    install  (Install WordPress into a pre-existing location)   ...
$ cpcmd wordpress:install --<TAB><TAB>
--hostname=  (string $hostname  -- domain or subdomain)
--opts=      (array $opts = [])
--path=      (string $path = ''  -- optional path under hostname)
$ cpcmd mysql:delete-database <TAB><TAB>
example\ test  example_shop  example_wp
$ cpcmd aliases:add-domain example.com <TAB>
aliases:add-domain <domain> <path>  -> bool
  argument 2 (--path=): string $path  -- document root
  Add an addon domain
```

## How they talk to the panel

```
cpcmd COMMAND ARGS… ──────────────────────────────────────────► /.socket/panel.sock

TAB ─► short bash function ─► cpcmd-autocomplete complete …   reads a cached index, ~2 ms
                                │ index missing, older than a day, or older than the panel's start?
                                └─► detached copy of itself: cpcmd-autocomplete refresh
                                      misc:list-commands, misc:command-info ──► /.socket/panel.sock
```

Requests go to the backend over its local socket, using the protocol of
Beacon's `LocalClient`: one request per connection, a line of JSON each way.

```
→ {"cmd":"common_get_load","args":[]}
← {"return":{"1":"0.04","5":"0.01","15":"0.00"},"error":false,"messages":[]}
```

- **The socket is the only route.** The panel takes identity from the
  calling process, so there is no key, and a request always runs as whoever
  started the program. There is no option to act as another account, and no
  other program is started: without a socket, both programs say so and stop.
- **TAB never contacts the panel.** `cpcmd-autocomplete` answers from a flat
  index file. A stale index is still used while a detached process rebuilds
  it, which takes two socket requests.
- **bash does almost nothing.** It passes `COMP_LINE` to the broker and
  copies the answer into `COMPREPLY`: one fork+exec per TAB.
- **No dependencies.** Only the Rust standard library.

Measured in the build container against the mock panel in `tests/`:

| | |
|---|---|
| one completion, including bash's fork+exec | 1.7–1.8 ms (`/bin/true`: 1.1–1.2 ms) |
| `cpcmd common_get_load`, start to finish, printed as YAML | 1.8–2.2 ms |
| the same with a named argument (`admin:kill-site --site=site12`) | 2.2–2.5 ms |
| the same call through PHP (`LocalClient` and Beacon's formatter, no framework) | 23–25 ms, about 21 ms of it PHP start-up |
| index of 2,041 commands | 2 requests, 0.06–0.08 s |

## Install

As an RPM (needs `rpm-build`, `cargo` and `gcc`):

```sh
make rpm                                  # or: packaging/build-rpm.sh --release 2
sudo dnf install dist/platform-userland-cli-*.x86_64.rpm
```

`packaging/build-rpm.sh` builds the binary and source RPMs into `dist/`.
Version and licence are read from `Cargo.toml`. `--srpm` stops at the source
RPM, for mock. The package installs `/usr/bin/cpcmd`,
`/usr/bin/cpcmd-autocomplete` and the completion files, owns `/etc/cpcmd`
and `/var/cache/cpcmd`, requires `bash-completion`, and removes its cache
when the package is erased.

Only the package carries the name `platform-userland-cli`. It was called
`api-runtime` before 0.12.0 and `panel-userland-cli` in 0.12.0, and the RPM
replaces either. The settings, the rules and the cache are named after the
program, and their earlier names are no longer read:

- **Variables:** `CPCMD_…`. They were `API_RUNTIME_…` before 0.12.0,
  `PANEL_USERLAND_CLI_…` in 0.12.0 and `PLATFORM_USERLAND_CLI_…` in 0.13.0.
- **Rules files:** `/etc/cpcmd/rules` and `~/.config/cpcmd/rules`. Before
  0.14.0 the directory was named after the package of the time
  (`api-runtime`, `panel-userland-cli`, `platform-userland-cli`); move a
  `rules` file across.
- **Caches:** `/var/cache/cpcmd` and `~/.cache/cpcmd`. A cache directory
  under one of the earlier names can be deleted; the new one is built on the
  first TAB.

Or straight from the tree:

```sh
make build            # or: make static   (self-contained, copy them over)
sudo make install     # /usr/local/bin/{cpcmd,cpcmd-autocomplete}
                      # /usr/share/bash-completion/completions/{cpcmd,beacon,cpcmd-autocomplete}
```

If a `cpcmd` that is not this program already sits at the path being
installed to, neither installer destroys it. A symbolic link is replaced,
and what it pointed to is printed and stays where it is. A regular file
stops the install: the RPM on its first install, `make install` unless
`FORCE=1` is given. `make uninstall` leaves such a file alone.

Open a new shell. That is all where the bash-completion package is in use,
which loads the files above on first TAB.

### For one user

Where the completion is not installed for everyone, or bash-completion is
not in use, each user can switch it on for their own interactive shells:

```
$ cpcmd-autocomplete install
added the completion for interactive shells to /home/sam/.bashrc
a login shell (ssh, su -) gets it through /home/sam/.bash_profile, which reads ~/.bashrc
open a new shell, or: source /home/sam/.bashrc
$ cpcmd-autocomplete remove
took the completion out of /home/sam/.bashrc
shells that are open keep it until they exit, or: complete -r cpcmd beacon cpcmd-autocomplete
```

`install` adds these lines to the end of a startup file:

```sh
# >>> cpcmd-autocomplete >>>
# Completion for cpcmd in interactive bash.  Added by "cpcmd-autocomplete install";
# "cpcmd-autocomplete remove" takes these lines out again.
case $- in *i*)
    if [ -n "${BASH_VERSION-}" ] && command -v cpcmd-autocomplete >/dev/null 2>&1; then
        eval "$(cpcmd-autocomplete bash)"
    fi ;;
esac
# <<< cpcmd-autocomplete <<<
```

Which files get them follows from what bash reads. A shell that is
interactive but not a login shell (a new terminal, `su user`) reads
`~/.bashrc`. A login shell (ssh, `su -`, `sudo -i`) reads the first there is
of `~/.bash_profile`, `~/.bash_login` and `~/.profile`, and `~/.bashrc` only
if that file reads it.

| The home directory has | `install` writes |
|---|---|
| a login file that reads `~/.bashrc` (the usual skeleton) | `~/.bashrc` |
| a login file that does not | `~/.bashrc`, and that login file |
| no login file | `~/.bashrc`, and a new `~/.profile` |

- **"Reads `~/.bashrc`"** means a line that is not a comment has `.` or
  `source` followed by a path ending in `.bashrc`. A login file that gets
  there some other way is given the lines too; a login shell then reads them
  twice, which does no harm.
- **`~/.profile` is the file made** when there is none because it is last in
  bash's list: it keeps no other file from being read. The lines are in
  plain `sh` syntax, since other shells read that file as well.
- **Interactive bash only.** The lines do nothing in a shell that is not
  interactive (`~/.bashrc` is also read for commands run over ssh), nothing
  in a shell that is not bash, and nothing once the program is gone.
- **Only the marked lines are this program's.** `install` run again leaves
  the files alone, or brings the lines up to date where they stand; `remove`
  takes them out of every startup file that has them, with the blank line in
  front, which gives back each file as it was. No other line is touched. A
  file that `install` made is left empty, not deleted.
- **The file stays what it was.** A startup file that is a symbolic link
  stays one and its target is edited; mode and owner are kept, also when
  root runs it on someone else's file. Rewrites replace the file in one
  step.
- **`--dry-run`** prints what would be done and changes nothing. **`-f FILE`**
  names one file to write instead; no other file is looked at then.
- **If `cpcmd-autocomplete` is not on `PATH`**, the lines call it by its full
  path instead.
- **A start marker without its end marker** is not something this program
  wrote: both commands stop there, before writing to any file.

The first TAB builds the index. To build it up front and see what was found:

```sh
cpcmd-autocomplete refresh
cpcmd-autocomplete status
```

Written for bash 4.0+ (usage hints need 4.4+); tested on bash 5.2.

## cpcmd

```sh
cpcmd common:get-uptime
cpcmd -o json common:get-load
cpcmd file:delete '[/tmp/a, /tmp/b]'
cpcmd user:add-user newuser newpassword "some new user" '[imap:1,smtp:1]'
cpcmd file:set-acls /home/foo "'null'" 7
declare -A load="$(cpcmd -o bash common:get-load)"
```

Options come first, then the command, then its arguments.

- **Command names:** `module:function-name` or `module_function`.
- **Values:** `null`, `true`, numbers, `'[a,b]'` lists, `'[key:value]'`
  hashes, nesting, and `"'quoted'"` literals. The parser is a port of
  Beacon's and keeps its quirks (for example `'[a,]'` is an empty list); it
  passes the panel's own `ArgumentParsingTest`.
- **Options:** `-o`/`--output`, `--format`, `--dry-run`, `--color=WHEN`,
  `--socket=PATH`, `--help`, `--version`. Any other option is an error.
  Everything after the command belongs to the command, dashes included.
- **Result on stdout, messages on stderr.** Stdout carries the command's
  result and nothing else, so `v=$(cpcmd …)` and `cpcmd … | jq` see the
  result alone. The panel's messages go to stderr in the order it sent
  them, each under the label of its class: `SUCCESS: …`, `WARNING: …`,
  `ERROR: …`. So do this program's own complaints. A failed call exits 1
  and prints nothing on stdout.

### Colour

Each class of message has a colour, shown when stderr is a terminal:

| Class | Colour |
|---|---|
| `SUCCESS` | green |
| `INFO` | blue |
| `WARNING` | yellow |
| `ERROR` | red |
| `FATAL`, `EXCEPTION` | bright bold red |
| `REPORT`, `DEPRECATED` | faint blue: `INFO`'s colour, fainter |
| `DEBUG` | faint, the whole line |

`--color=WHEN` decides when: `auto` (the default), `yes` or `no`; `--color`
alone is `yes`. `cpcmd --help` prints the table above.

- **`auto` colours when stderr is a terminal**, and not when `NO_COLOR` is
  set or `TERM` is `dumb`. `yes` and `no` are unconditional. Piped or
  captured output is therefore unchanged unless `yes` is given.
- **The label takes the colour**, colon included; the text keeps the
  terminal's own. `DEBUG` is the exception: the whole line is faint. A
  terminal that cannot draw faint text shows `REPORT` and `DEPRECATED` in
  `INFO`'s blue.
- **The result is never coloured**, only the messages on stderr.
- **The class is the message's number**, one of `Error_Reporter`'s
  constants:

  | Number | Constant | Label |
  |---|---|---|
  | `0x00` | `E_OK` | `SUCCESS` |
  | `0x01` | `E_DEBUG` | `DEBUG` |
  | `0x02` | `E_DEPRECATED` | `DEPRECATED` |
  | `0x04` | `E_INFO` | `INFO` |
  | `0x08` | `E_WARNING` | `WARNING` |
  | `0x10` | `E_ERROR` | `ERROR` |
  | `0x20` | `E_REPORT` | `REPORT` |
  | `0x40` | `E_FATAL` | `FATAL` |
  | `0x80` | `E_EXCEPTION` | `EXCEPTION` |

  - **Errors are `E_ERROR`, `E_FATAL` and `E_EXCEPTION`.** An error is
    labelled on each of its lines; the other classes once. `E_REPORT` is
    not counted as an error, its number notwithstanding.
  - **A number that is none of these** is shown as `ERROR`.
  - **A failed call with no error among its messages** prints
    `ERROR: <command> failed`.
  - **`E_OK` differs from Beacon's `LocalClient`**, which has no name for
    `0` and so counts a success message among the errors of a failed call.
    Here it is `SUCCESS` whether the call fails or not.
  - **`REPORT` and `EXCEPTION`** are the constants' names; the panel may
    label those two differently elsewhere.

### Output

Without `-o`, the result is printed the way the panel's own `cpcmd` is
documented to print it: "in Yaml or as a string depending upon return type
complexity".

- **An array is printed as YAML**, as Symfony's Yaml component writes it,
  with an indent of 2:

  ```
  $ cpcmd misc:command-info file:delete
  doc: "/**\n * Delete a file\n *\n * @return bool\n */"
  parameters:
    - 'Parameter #0 [ <required> $file ]'
    - 'Parameter #1 [ <optional> bool $recursive = false ]'
  min: 1
  max: 2
  return: bool
  signature: 'file_delete($file,[bool $recursive])'
  ```

- **Nested arrays fold into one line below depth 2.** `YAML_INLINE` sets
  another depth, as it does for the panel's program:
  `env YAML_INLINE=4 cpcmd common:load-preferences`.
- **Anything simpler is printed as plain text**, the way PHP's `echo` writes
  it: a string as it is, a number as a number, `true` as `1`, and nothing at
  all for `false`, `null` and an empty string.

`-o FORMAT` asks for one format throughout; `--format=FORMAT` is the same
option:

| | |
|---|---|
| `yaml` | YAML for every result: `true`, `null`, `'25 days 10 mins'` |
| `json` | what PHP's `json_encode` prints |
| `php` | `print_r` |
| `bash` | an associative array literal for `declare -A` |

`json`, `php` and `bash` are Beacon's formatters, byte for byte, and end
without a newline unless stdout is a terminal; YAML and plain text end their
last line.

### Named arguments

After the command, `--name=value` gives a parameter by name instead of by
position. Each pair below is the same call:

```sh
cpcmd wordpress:install domain.com '' '[empty:1]'
cpcmd wordpress:install --opts='[empty:1]' --hostname=domain.com

cpcmd admin:kill-site site12
cpcmd admin:kill-site --site=site12

cpcmd file:copy /var/www/html /var/www/backup true true false 1
cpcmd file:copy --source=/var/www/html --dest=/var/www/backup --depth=1
```

The rules:

- **Names are the parameter names of the command's signature**, without the
  `$`. A hyphen may be typed for an underscore (`--dry-run` for `$dry_run`),
  and case is ignored where that leaves no doubt. There are no
  abbreviations. `cpcmd-autocomplete info COMMAND` lists them, and so does
  TAB after `--`.
- **Order does not matter**, and names can be mixed with positions.
  Positional values fill the parameters from the left wherever they stand on
  the line: `file:copy --recursive=false /a --dest=/b` gives `/a` to
  `$source`.
- **A parameter left out in front of one that is given is sent with its
  default**, read from the signature. Nothing is sent past the last value
  given, so the panel applies the remaining defaults itself.
- **Values are read exactly like positional ones**: `--opts='[empty:1]'` is a
  hash, `--depth=1` an integer, `--path=` an empty string.
- **Only `--name=value` is a named argument.** A word such as `--flag`, `-x`
  or `--5=6` is a positional value as it stands: `cpcmd test:echo --flag`
  sends the text `--flag`.
- **A bare `--` ends names.** What follows is taken as it stands, so
  `cpcmd test:echo -- --not=a-name` sends the text `--not=a-name`. A `--`
  in front of the command does the same for options and names together.
- **`--dry-run`** prints the positional command line the arguments resolve
  to and runs nothing:

  ```
  $ cpcmd --dry-run file:copy --source=/var/www/html --dest=/var/www/backup --depth=1
  cpcmd file:copy /var/www/html /var/www/backup true true false 1
  ```

A line that cannot be resolved is refused before anything is sent:

```
$ cpcmd file:copy --source=/a --dest=/b --depht=1
cpcmd: file:copy has no parameter named "depht" (did you mean --depth?); it takes --source, --dest, --force, --recursive, --prune, --depth
$ cpcmd file:copy --depth=1 --source=/a
cpcmd: file:copy: missing required argument $dest (argument 2 or --dest=...)
$ cpcmd file:copy /a --source=/b
cpcmd: file:copy: $source is given twice, as argument 1 and as --source
```

Also refused: a name given twice, a variadic parameter (`...$val`) given by
name, and a skipped parameter whose default cannot be reproduced. Defaults
come from the parameter descriptions the panel returns, which are PHP's own
(`Parameter #1 [ <optional> string $path = '' ]`). Those that can be filled
in are `NULL`, booleans, numbers, strings and arrays of those. Those that
cannot:

- a constant such as `self::MODE`, which has no value outside the panel;
- a string containing a backslash, which PHP versions print differently;
- on PHP up to 8.0, any array (printed as `Array`, whatever is in it) and
  any string longer than fifteen characters (printed cut short).

For those the message asks for that parameter to be given as well.

Where the signature comes from: the completion index, if it is less than a
day old and newer than the panel's socket file; otherwise the panel is asked
(`misc:command-info COMMAND`) and the answer kept on the same terms. The
check against the socket file is there because binding a name to the wrong
position would run the command with the wrong arguments: a panel that has
restarted, as it does for an update, may have a different API.
`cpcmd-autocomplete clear` drops everything that is cached.

### Compared with `beacon exec`

- **The default output is the panel `cpcmd`'s**, not Beacon's `print_r`;
  `-o php` gives that.
- **No remote transport.** `--key`, `--keyfile`, `--set` and `--endpoint`
  are Beacon's; they are not options of this program.
- **`-o bash` prints `()` for a null result**, where Beacon's formatter
  throws.
- **`--format` and other options go before the command.** After it,
  `--format=json` would be an argument named `format`.

## cpcmd-autocomplete

| Command line | Candidates |
|---|---|
| `cpcmd` command | modules, then `module:function-name`, with the first line of each command's documentation; typing `module_` gets the underscore spelling instead. The list is what the panel gives the caller. |
| `cpcmd` options | `-o --output= --format= --dry-run --color= --socket= --help --version`; `yaml json php bash` for `-o`, `--output=` and `--format=`, `auto yes no` for `--color=`, paths for `--socket=` |
| `cpcmd` arguments by position | by parameter name and type from the command's signature: paths, MySQL databases and users, scope names, `true`/`false`, and whatever a rules file adds |
| `cpcmd` arguments by name | after `-` or `--`: the names not yet given, by name or by position, each with its type, default and documentation. After `--name=`: the same values as that parameter gets by position. Once the next position has been given by name, an empty word offers the remaining names. |
| `beacon` | `exec`/`show`, their options, `--format` values, then `module_function` service names and positional arguments |
| `cpcmd-autocomplete` | its subcommands; command names for `info` and `list`; options and files for `install` and `remove` |
| anything else | no candidates; the signature and the current parameter's documentation are printed instead |

The completer reads the line the way `cpcmd` does: a named argument does not
use up a position, a positional value after names goes to the next position,
a bare `--flag` is a positional value, and after a bare `--` there are no
names.

`beacon` completions come from this machine's panel. If you point Beacon at
another server with `--endpoint`, the names offered are still the local ones.

Quoting is handled: `'admin:…'`, `"/path with spaces/…"`,
`--source="/path with spaces/…"` and backslash escapes complete correctly, as
do lines with `:` or `=` whether or not they are in `COMP_WORDBREAKS`.

Its own subcommands:

```
cpcmd-autocomplete install [-f FILE] [--dry-run] add the completion to your bash startup files
cpcmd-autocomplete remove [-f FILE] [--dry-run]  take it out again
cpcmd-autocomplete refresh                       rebuild the API index now
cpcmd-autocomplete status                        socket, index and cache state
cpcmd-autocomplete list [GLOB]                   commands from the index, e.g. list '*pass*'
cpcmd-autocomplete info COMMAND                  cached signature, parameter docs, argument names
cpcmd-autocomplete explain 'LINE'                how a command line would be completed
cpcmd-autocomplete rules                         the argument rules in effect
cpcmd-autocomplete clear                         drop all cached data
cpcmd-autocomplete bash                          print the bash completion script
```

### Argument rules

Which values fit which argument is decided by rules, first match wins. The
built-in ones:

```
<command globs>                    <argument selectors>             <sources>
scope:get,scope:set,…              #1                               scopes
misc:list-commands,…               #1                               commands
mysql:*                            db,database,dbname               api:mysql:list-databases
mysql:*                            user,username                    api:mysql:list-users|keys
file:*                             #1,path,file,src,dest,*path,…    paths
*                                  docroot,dir,directory,*dir       dirs
```

A rule applies to its parameter however the argument is written: `#2` is the
second parameter whether it is given as the second word or as `--name=`.

- **Sources:** `paths`, `dirs`, `scopes`, `commands`, `none`, `words:a,b,c`
  and `api:module:function [args…][|keys|values]`.
- **Paths are the caller's own files**, read from the filesystem the
  programs run in.
- **Nothing built in knows the account's domains or users.** A parameter
  named `$hostname` or `$user` gets the signature hint and no candidates,
  until a rule names an API call for it; `rules.example` has one for
  domains.
- **An `api:` source** runs that API call over the socket from a background
  process and caches the result for five minutes, so name read-only calls
  only. For that reason a rules file is ignored unless it is owned by root
  or you and not writable by anyone else.

Add your own in `/etc/cpcmd/rules` or `~/.config/cpcmd/rules`; see
`rules.example`.

`cpcmd-autocomplete explain 'cpcmd mysql:set-privileges bob localhost '`
shows how a line was read, which rule matched and what would be offered.

## Configuration

Environment variables, all optional.

| Variable | Default | Read by | |
|---|---|---|---|
| `YAML_INLINE` | `2` | `cpcmd` | depth at which YAML output folds nested arrays into one line |
| `NO_COLOR` | unset | `cpcmd` | set to anything: `--color=auto` does not colour |
| `CPCMD_TIMEOUT` | `300` | `cpcmd` | seconds to wait for the panel |
| `CPCMD_SOCKET` | `/.socket/panel.sock` | both | the panel's local socket |
| `CPCMD_CACHE_DIR` | `~/.cache/cpcmd` (`/var/cache/cpcmd` for root) | both | must be private to the user; `cpcmd` keeps signatures for named calls there |
| `CPCMD_TTL` | `86400` | both | seconds before the index, or a kept signature, is refreshed |
| `CPCMD_DATA_TTL` | `300` | completion | seconds before value lists are refreshed |
| `CPCMD_WAIT_MS` | `5000` | completion | longest a TAB waits for a first index |
| `CPCMD_DATA_WAIT_MS` | `1500` | completion | longest a TAB waits for a first value list |
| `CPCMD_HINTS` | `1` | completion | `0`: print nothing when there are no candidates |
| `CPCMD_DESCRIPTIONS` | `1` | completion | `0`: plain candidate lists |
| `CPCMD_DESC_MAX` | `40` | completion | longer lists are shown without descriptions |
| `CPCMD_RULES` | `~/.config/cpcmd/rules`, `/etc/cpcmd/rules` | completion | one rules file to read instead |

The index is rebuilt in the background once it is a day old, and at the
first TAB after the panel's socket file has been made anew.
`cpcmd-autocomplete refresh` does it at once.

## License

MIT; see `LICENSE`. The argument parser and the `php`, `json` and `bash`
formats are ported from [Beacon](https://github.com/apisnetworks/beacon),
and the YAML writer from the dumper of
[Symfony's Yaml component](https://github.com/symfony/yaml); both are under
the same license.
