#!/usr/bin/env python3
"""Start an interactive bash the ordinary way (it reads $HOME/.bashrc), or
with "login" as a login shell (it reads $HOME/.bash_profile, .bash_login or
.profile, as ssh gives one), type "cpcmd adm" and TAB, and print what the
terminal showed for that line.

    rcshell.py HOME_DIRECTORY [login]
"""
import os, pty, re, select, sys, time

env = dict(os.environ, HOME=sys.argv[1], TERM="xterm", PS1="$ ", HISTFILE="/dev/null", INPUTRC="/dev/null")
env.pop("PROMPT_COMMAND", None)
pid, fd = pty.fork()
if pid == 0:
    how = ["-l", "-i"] if sys.argv[2:] == ["login"] else ["--noprofile", "-i"]
    os.execvpe("bash", ["bash"] + how, env)

def read(wait):
    out, end = b"", time.time() + wait
    while True:
        r, _, _ = select.select([fd], [], [], max(0, end - time.time()))
        if not r:
            break
        try:
            out += os.read(fd, 65536)
        except OSError:
            break
        end = max(end, time.time() + 0.1)
    return out.decode("utf-8", "replace")

read(1.0)                                  # start-up, ~/.bashrc
os.write(fd, b"bind 'set bell-style none'\nPS1='$ '\n")
read(0.4)
os.write(fd, b"cpcmd adm\t")
shown = read(1.0)
os.write(fd, b"\x01\x0bexit\n")
text = re.sub(r"\x1b\[[0-9;?]*[A-Za-z]|\x07|\r", "", shown)
print(text.strip().split("\n")[-1])
