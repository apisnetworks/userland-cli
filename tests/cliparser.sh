#!/usr/bin/env bash
# Run the panel's CLI argument-parsing tests against the Rust parser.
#
#   tests/cliparser.sh [TestFile.php ...]
#
# With no file, the bundled copy of the panel's ArgumentParsingTest is used.
# The tests are run as they are: \Opcenter\CliParser::parseArgs() is answered
# by cpcmd ($CPCMD_BIN, default: the release build)
# and TestFramework by a few assertions in tests/cliparser/.  Needs php 8.1+.
#
# collapse() is the panel's own PHP.  Afterwards the Rust port of collapse()
# is compared with it on the values of tests/parity/corpus.py (needs python3).
#
#   REFERENCE=/path/to/beacon tests/cliparser.sh
#
# answers parseArgs() with Beacon's PHP parser instead: the same tests, on
# the code the Rust parser was ported from.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
bin=$(readlink -f "${CPCMD_BIN:-$here/../target/release/cpcmd}")
[[ -x $bin ]] || { echo "build first: cargo build --release" >&2; exit 2; }
command -v php >/dev/null || { echo "php not found" >&2; exit 2; }
suites=("$@")
((${#suites[@]})) || suites=("$here/cliparser/suite/ArgumentParsingTest.php")

# The tests load "../TestFramework.php" relative to themselves, so lay them
# out under a directory that has ours one level up.
box=$(mktemp -d)
trap 'rm -rf "$box"' EXIT
mkdir "$box/suite"
cp "$here/cliparser/TestFramework.php" "$here/cliparser/CliParser.php" "$box/"
cp "${suites[@]}" "$box/suite/"
if [[ -n ${REFERENCE:-} ]]; then
    export CLIPARSER_BEACON=$REFERENCE CLIPARSER_STUBS=$here/parity/stubs.php
fi
CPCMD_BIN=$bin php "$here/cliparser/run.php" "$box"/suite/*.php

[[ -z ${REFERENCE:-} ]] || exit 0
if ! command -v python3 >/dev/null; then
    echo "collapse(): comparison skipped (python3 not found)"
    exit 0
fi
python3 "$here/parity/corpus.py" values > "$box/values"
php "$here/cliparser/collapse.php" < "$box/values" > "$box/collapse.php.out"
"$bin" __collapse < "$box/values" > "$box/collapse.rs.out"
n=$(wc -l < "$box/values")
if cmp -s "$box/collapse.php.out" "$box/collapse.rs.out"; then
    echo "collapse(): $n values, PHP and Rust agree"
else
    echo "collapse(): PHP and Rust DIFFER"
    python3 - "$box/values" "$box/collapse.php.out" "$box/collapse.rs.out" <<'PY'
import sys
values = open(sys.argv[1], encoding="utf-8").read().split("\n")
a, b = (open(f, "rb").read().split(b"\0") for f in sys.argv[2:4])
for i in [i for i in range(min(len(a), len(b))) if a[i] != b[i]][:5]:
    print("     %s\n       php : %r\n       rust: %r" % (values[i][:120], a[i][:120], b[i][:120]))
PY
    exit 1
fi
