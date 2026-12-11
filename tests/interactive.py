#!/usr/bin/env python3
"""Drive a real interactive bash through a pty and check what TAB does."""
import os, pty, re, select, sys, time, fcntl, termios, struct

env = dict(os.environ, TERM="xterm", PS1="$ ", HISTFILE="/dev/null", INPUTRC="/dev/null")
pid, fd = pty.fork()
if pid == 0:
    os.execvpe("bash", ["bash", "--norc", "--noprofile", "-i"], env)
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 50, 110, 0, 0))

def read(wait=0.35):
    out = b""
    end = time.time() + wait
    while True:
        r, _, _ = select.select([fd], [], [], max(0, end - time.time()))
        if not r:
            break
        try:
            out += os.read(fd, 65536)
        except OSError:
            break
        end = max(end, time.time() + 0.08)
    return out.decode("utf-8", "replace")

def send(s, wait=0.35):
    os.write(fd, s.encode())
    return read(wait)

ANSI = re.compile(r"\x1b\[[0-9;?]*[A-Za-z]|\x1b[78=>]|\x07")
def clean(s):
    return ANSI.sub("", s).replace("\r", "")

setup = r'''
bind 'set bell-style none'
bind 'set completion-query-items 500'
bind 'set page-completions off'
bind -x '"\C-xd": printf "\nLINE=[%s] POINT=%s\n" "$READLINE_LINE" "$READLINE_POINT"'
bind '"\C-n": menu-complete'
source <(cpcmd-autocomplete bash)
complete -p cpcmd beacon cpcmd-autocomplete
'''
print("\n".join(l for l in clean(send(setup, 1.0)).splitlines() if l.startswith("complete -F")))

fails = 0
def line_now():
    out = clean(send("\x18d", 0.3))
    m = re.search(r"LINE=\[(.*)\] POINT=(\d+)", out)
    return (m.group(1), int(m.group(2))) if m else (None, None)

def case(name, keys, want, show=False, want_point=None, screen=None):
    global fails
    send("\x01\x0b", 0.15)                 # clear the line
    out = ""
    for k in keys:
        out += send(k, 0.45 if "\t" in k or "\x0e" in k else 0.12)
    got, point = line_now()
    ok = got == want and (want_point is None or point == want_point)
    scr = clean(out)
    if screen is not None and screen not in scr:
        ok = False
    if not ok:
        fails += 1
    print("%s %-44s -> [%s]%s" % ("ok  " if ok else "FAIL", name, got, "" if ok else "   expected [%s]" % want))
    if show or not ok:
        for l in scr.strip("\n").split("\n"):
            print("        | " + l)

T = "\t"
WWW = os.environ["WWW"]                  # a directory holding html/ and "my site/"
case("module",                ["cpcmd adm", T], "cpcmd admin:")
case("function after colon",  ["cpcmd admin:add", T], "cpcmd admin:add-site ")
case("module then function",  ["cpcmd adm", T, "ge", T], "cpcmd admin:get-domains ")
case("ambiguous: list w/ descriptions", ["cpcmd admin:a", T, T], "cpcmd admin:a", show=True, screen="(Create a new site)")
case("legacy underscore name", ["cpcmd admin_get", T], "cpcmd admin_get_domains ")
case("no match leaves the line alone", ["cpcmd zz", T], "cpcmd zz")
case("option",                ["cpcmd --out", T], "cpcmd --output=")
case("option value after =",  ["cpcmd --out", T, "j", T], "cpcmd --output=json ")
case("-o value",              ["cpcmd -o y", T], "cpcmd -o yaml ")
case("account commands",      ["cpcmd wordpress:i", T], "cpcmd wordpress:install ")
case("path",                  ["cpcmd file:stat " + WWW + "/h", T], "cpcmd file:stat " + WWW + "/html/")
case("path with a space",     ["cpcmd file:stat " + WWW + "/m", T], "cpcmd file:stat " + WWW + "/my\\ site/")
case("file gets a space",     ["cpcmd file:stat " + WWW + "/html/i", T], "cpcmd file:stat " + WWW + "/html/index.php ")
case("double-quoted path",    ['cpcmd file:stat "' + WWW + '/h', T], 'cpcmd file:stat "' + WWW + '/html/')
case("double-quoted, then file", ['cpcmd file:stat "' + WWW + '/h', T, "w", T], 'cpcmd file:stat "' + WWW + '/html/wp-config.php" ')
case("single-quoted command", ["cpcmd 'adm", T], "cpcmd 'admin:")
case("single-quoted, finish", ["cpcmd 'adm", T, "get", T], "cpcmd 'admin:get-domains' ")
case("database names (API)",  ["cpcmd mysql:delete-database example_s", T], "cpcmd mysql:delete-database example_shop ")
case("database with a space", ["cpcmd mysql:delete-database example\\ ", T], "cpcmd mysql:delete-database example\\ test ")
case("scope names",           ["cpcmd scope:set dns.", T], "cpcmd scope:set dns.default-provider")
case("bool argument",         ["cpcmd file:delete /x t", T], "cpcmd file:delete /x true ")
case("env prefix",            ["DEBUG=1 cpcmd adm", T], "DEBUG=1 cpcmd admin:")
case("after a pipe",          ["echo x | cpcmd si", T], "echo x | cpcmd site:ip-address ")
case("no context options",    ["cpcmd -d", T], "cpcmd -d")
case("misc:list-commands filter", ["cpcmd misc:list-commands rampart:u", T], "cpcmd misc:list-commands rampart:unban ")
case("menu-complete has no descriptions", ["cpcmd admin:a", "\x0e"], "cpcmd admin:activate-site ")
case("menu-complete on modules", ["cpcmd a", "\x0e"], "cpcmd admin:")
case("mid-line completion",   ["cpcmd --out admin:get-domains", "\x02" * 18, T], "cpcmd --output= admin:get-domains", want_point=15)
case("hint, then keep typing", ["cpcmd wordpress:install example.com / ", T, "'[ssl:true]'"],
     "cpcmd wordpress:install example.com / '[ssl:true]'", show=True, screen="argument 3 (--opts=): array $opts = []")
case("hint mid-line keeps cursor", ["cpcmd admin:get-domains  -o json", "\x02" * 8, T, "X"],
     "cpcmd admin:get-domains X -o json", show=True, want_point=25)
case("unknown command",       ["cpcmd nope:x ", T], "cpcmd nope:x ", screen="not in the cached command list")

# Beacon's command line, and this program's own
case("beacon: command",        ["beacon ex", T], "beacon exec ")
case("beacon: module",         ["beacon exec comm", T], "beacon exec common_")
case("beacon: service",        ["beacon exec common_w", T], "beacon exec common_whoami ")
case("beacon: alias, one TAB per stage", ["beacon e adm", T, "get", T], "beacon e admin_get_domains ")
case("beacon: colon spelling", ["beacon exec common:who", T], "beacon exec common:whoami ")
case("beacon: option",         ["beacon exec --form", T], "beacon exec --format=")
case("beacon: option value",   ["beacon exec --form", T, "j", T], "beacon exec --format=json ")
case("beacon: argument",       ["beacon exec mysql_delete_database example_s", T], "beacon exec mysql_delete_database example_shop ")
case("beacon: argument after an option", ["beacon exec --format=json scope_get cp.c", T], "beacon exec --format=json scope_get cp.config ")
case("beacon: show",           ["beacon show misc_cp", T], "beacon show misc_cp_version ")
case("beacon: hint uses its spelling", ["beacon exec admin_add_site example.com ", T], "beacon exec admin_add_site example.com ",
     screen="admin_add_site <domain> <admin> [opts]")
case("cpcmd: underscores kept", ["cpcmd common_get_s", T], "cpcmd common_get_service_value ")
case("cpcmd: its own options", ["cpcmd --form", T, "j", T], "cpcmd --format=json ")
case("cpcmd: --dry-run",       ["cpcmd --dry", T], "cpcmd --dry-run ")
case("cpcmd: --color and its values", ["cpcmd --col", T, "a", T], "cpcmd --color=auto ")
case("cpcmd: argument after an option", ["cpcmd --format=json scope:get cp.c", T], "cpcmd --format=json scope:get cp.config ")
case("cpcmd-autocomplete: subcommand", ["cpcmd-autocomplete sta", T], "cpcmd-autocomplete status ")
case("cpcmd-autocomplete: info takes a command", ["cpcmd-autocomplete info wordpress:i", T], "cpcmd-autocomplete info wordpress:install ")
case("cpcmd-autocomplete: refresh takes nothing", ["cpcmd-autocomplete refresh -", T], "cpcmd-autocomplete refresh -")

# arguments by name
W = "cpcmd wordpress:install "
F = "cpcmd file:copy "
M = "cpcmd mysql:set-privileges "
case("names: listed with their signatures", [W + "--", T, T], W + "--", show=True, screen="--path=      (string $path = ''  -- optional path under hostname)")
case("names: completed, no space",     [W + "--ho", T], W + "--hostname=")
case("names: from a single dash",      [W + "-", T], W + "--")
case("names: value completes as that parameter", [M + "--db=example_s", T], M + "--db=example_shop ")
case("names: one TAB per stage",       [M + "--us", T, "example_r", T], M + "--user=example_ro ")
case("names: only those not given yet", [W + "--hostname=example.com --", T, T], W + "--hostname=example.com --", show=True, screen="--opts=")
case("names: given ones are not offered again", [W + "--hostname=example.com --h", T], W + "--hostname=example.com --h")
case("names: nor those given by position", [W + "example.com --p", T], W + "example.com --path=")
case("names: carried on after a named argument", [F + "--source=/a ", T, T, T], F + "--source=/a --", show=True, screen="--dest=")
case("names: path value",              [F + "--source=" + WWW + "/h", T], F + "--source=" + WWW + "/html/")
case("names: path value, then file",   [F + "--dest=" + WWW + "/html/i", T], F + "--dest=" + WWW + "/html/index.php ")
case("names: path with a space",       [F + "--dest=" + WWW + "/m", T], F + "--dest=" + WWW + "/my\\ site/")
case("names: quoted value",            [F + '--source="' + WWW + '/h', T], F + '--source="' + WWW + '/html/')
case("names: bool value",              [F + "--force=f", T], F + "--force=false ")
case("names: position after a name",   [F + "--depth=1 " + WWW + "/h", T], F + "--depth=1 " + WWW + "/html/")
case("names: second position after names", [F + "--depth=1 /a --force=true " + WWW + "/h", T], F + "--depth=1 /a --force=true " + WWW + "/html/")
case("names: hint for a value",        [F + "--depth=", T], F + "--depth=", screen="--depth: int $depth = 0  -- levels of subdirectories to copy")
case("names: hint for an unknown name", [F + "--nope=", T], F + "--nope=", screen='no parameter is named "nope"')
case("names: position already named",  [F + "--source=/a --dest=/b --force=true --recursive=true --prune=false --depth=1 x", T],
     F + "--source=/a --dest=/b --force=true --recursive=true --prune=false --depth=1 x", screen="argument 1 ($source) is already given as --source")
case("names: after --, a value again", [F + "-- --source=/v", T], F + "-- --source=/v")
case("names: none after -- before the command", ["cpcmd -- file:copy --", T], "cpcmd -- file:copy --")
case("names: hyphen for underscore",   ["cpcmd mysql:add-user --max", T], "cpcmd mysql:add-user --maxconn=")
case("names: menu-complete inserts a name", [W + "--", "\x0e"], W + "--hostname=")
case("names: mid-line",                [W + "--ho --opts=[]", "\x02" * 10, T], W + "--hostname= --opts=[]", want_point=len(W) + 11)
case("names: not offered to beacon",   ["beacon exec admin_add_site --", T], "beacon exec admin_add_site --")
case("names: a bare --flag is a value", ["cpcmd test:named --flag ", T], "cpcmd test:named --flag ", screen="argument 2 (--b=): string $b = ''")

send("COMP_WORDBREAKS=${COMP_WORDBREAKS//:}\n", 0.3)
case("':' removed from COMP_WORDBREAKS", ["cpcmd admin:add", T], "cpcmd admin:add-site ")
case("  ... module stage",    ["cpcmd adm", T], "cpcmd admin:")
case("  ... option value",    ["cpcmd --output=j", T], "cpcmd --output=json ")
send("COMP_WORDBREAKS=${COMP_WORDBREAKS//=}\n", 0.3)
case("'=' removed as well: name", [W + "--ho", T], W + "--hostname=")
case("  ... value of a name",  [M + "--db=example_s", T], M + "--db=example_shop ")
case("  ... path value",       [F + "--source=" + WWW + "/html/w", T], F + "--source=" + WWW + "/html/wp-config.php ")

print("\n%d failure(s)" % fails)
os.write(fd, b"\x01\x0bexit\n")
sys.exit(1 if fails else 0)
