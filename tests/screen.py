#!/usr/bin/env python3
"""Check that the hint redraw leaves the screen where readline thinks it is.

A minimal terminal model interprets everything bash writes; after each case
the row under the cursor must read "<prompt><line>" and the cursor must sit
at prompt width + readline's point.
"""
import os, pty, pwd, re, select, sys, time, fcntl, termios, struct

COLS = 60
class Term:
    def __init__(self, cols):
        self.cols, self.rows, self.r, self.c, self.saved, self.wrap = cols, {}, 0, 0, (0, 0), False
    def row(self, r):
        return self.rows.setdefault(r, [" "] * self.cols)
    def put(self, ch):
        if self.wrap:
            self.r, self.c, self.wrap = self.r + 1, 0, False
        self.row(self.r)[self.c] = ch
        if self.c == self.cols - 1: self.wrap = True
        else: self.c += 1
    def feed(self, s):
        i = 0
        while i < len(s):
            ch = s[i]
            if ch == "\x1b":
                if s[i+1:i+2] == "[":
                    m = re.match(r"\x1b\[([0-9;?]*)([A-Za-z@])", s[i:])
                    arg, op = m.group(1), m.group(2)
                    n = int(arg) if arg.isdigit() else 1
                    self.wrap = False
                    if op == "C": self.c = min(self.cols - 1, self.c + n)
                    elif op == "D": self.c = max(0, self.c - n)
                    elif op == "A": self.r -= n
                    elif op == "B": self.r += n
                    elif op == "G": self.c = n - 1
                    elif op == "K":
                        row = self.row(self.r); row[self.c:] = [" "] * (self.cols - self.c)
                    elif op == "@":
                        row = self.row(self.r); row[self.c:self.c] = [" "] * n; del row[self.cols:]
                    elif op == "P":
                        row = self.row(self.r); del row[self.c:self.c + n]; row += [" "] * n
                    i += len(m.group(0)); continue
                if s[i+1:i+2] == "7": self.saved = (self.r, self.c); i += 2; continue
                if s[i+1:i+2] == "8": self.r, self.c = self.saved; self.wrap = False; i += 2; continue
                i += 2; continue
            if ch == "\r": self.c, self.wrap = 0, False
            elif ch == "\n": self.r += 1; self.wrap = False
            elif ch == "\b": self.c = max(0, self.c - 1); self.wrap = False
            elif ch >= " ": self.put(ch)
            i += 1
    def text(self, r): return "".join(self.row(r)).rstrip()

def run(ps1, ps1_visible):
    env = dict(os.environ, TERM="xterm", PS1=ps1, HISTFILE="/dev/null", INPUTRC="/dev/null", USER="root")
    pid, fd = pty.fork()
    if pid == 0:
        os.execvpe("bash", ["bash", "--norc", "--noprofile", "-i"], env)
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 40, COLS, 0, 0))
    term = Term(COLS)
    def send(s, wait=0.3):
        os.write(fd, s.encode())
        end = time.time() + wait
        while True:
            r, _, _ = select.select([fd], [], [], max(0, end - time.time()))
            if not r: break
            term.feed(os.read(fd, 65536).decode("utf-8", "replace")); end = max(end, time.time() + 0.08)
    send("bind 'set bell-style none'; bind 'set enable-bracketed-paste off'; source <(cpcmd-autocomplete bash)\n", 0.8)
    send("bind -x '\"\\C-xd\": echo \"$READLINE_LINE|$READLINE_POINT\" > $CPCMD_CACHE_DIR/line'\n", 0.4)
    bad = 0
    def check(name, keys):
        nonlocal bad
        send("\x01\x0b", 0.15)
        for k in keys: send(k, 0.4 if k == "\t" else 0.1)
        send("\x18d", 0.25)
        line, point = open(os.environ["CPCMD_CACHE_DIR"] + "/line").read().rstrip("\n").rsplit("|", 1)
        want = ps1_visible + line
        # the logical line may wrap over several screen rows ending at the cursor's row
        nrows = (len(want) + COLS - 1) // COLS if want else 1
        last = term.r + ((len(want) - 1) // COLS - (len(ps1_visible) + int(point)) // COLS if len(want) else 0)
        shown = "".join("".join(term.row(r)) for r in range(last - nrows + 1, last + 1)).rstrip()
        cur = (term.r - (last - nrows + 1)) * COLS + term.c
        ok = shown == want.rstrip() and cur == len(ps1_visible) + int(point)
        bad += not ok
        print("%s %-34s cursor=%d want=%d" % ("ok  " if ok else "FAIL", name, cur, len(ps1_visible) + int(point)))
        if not ok:
            print("   screen: %r\n   want:   %r" % (shown, want))
    T = "\t"
    check("hint at end of line", ["cpcmd admin:get-domains ", T])
    check("hint, then type", ["cpcmd admin:get-domains ", T, "abc"])
    check("hint, type, backspace", ["cpcmd admin:get-domains ", T, "abc", "\x7f\x7f"])
    check("hint mid-line", ["cpcmd admin:get-domains  -o json", "\x02" * 8, T])
    check("hint mid-line, then type", ["cpcmd admin:get-domains  -o json", "\x02" * 8, T, "XY"])
    check("hint mid-line, then end-of-line", ["cpcmd admin:get-domains  -o json", "\x02" * 8, T, "\x05", "!"])
    check("two hints in a row", ["cpcmd admin:get-domains ", T, T, "z"])
    check("hint on a wrapped line", ["cpcmd --color=auto --format=yaml wordpress:install example.com /wp-content-dir ", T, "x"])
    check("hint mid-line on a wrapped line", ["cpcmd --color=auto --format=yaml wordpress:install example.com /wp-content-dir   -o json", "\x02" * 8, T, "x"])
    check("completion after a hint", ["cpcmd admin:get-domains ", T, "\x01\x0b", "cpcmd adm", T, "get", T])
    os.write(fd, b"\x01\x0bexit\n")
    return bad

bad = run("$ ", "$ ")
print("-- coloured prompt with non-printing markers")
# \u and \$ as bash expands them for whoever runs this
user, mark = pwd.getpwuid(os.geteuid()).pw_name, "#" if os.geteuid() == 0 else "$"
bad += run(r"\[\e[32m\]\u@box\[\e[0m\]:\$ ", "%s@box:%s " % (user, mark))
print("-- two-line prompt")
bad += run(r"[\u]\n> ", "> ")
print("\n%d failure(s)" % bad)
sys.exit(1 if bad else 0)
