#!/usr/bin/env python3
"""Run a command with its output on a terminal and print what it wrote, with
escape characters shown as \\e so the result can be compared as text.

    onterminal.py COMMAND [ARGS...]
"""
import os, pty, sys

pid, fd = pty.fork()
if pid == 0:
    os.execvp(sys.argv[1], sys.argv[1:])
out = b""
while True:
    try:
        chunk = os.read(fd, 65536)
    except OSError:
        break
    if not chunk:
        break
    out += chunk
os.waitpid(pid, 0)
sys.stdout.write(out.decode("utf-8", "replace").replace("\r\n", "\n").replace("\x1b", "\\e"))
