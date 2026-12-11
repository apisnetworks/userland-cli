#!/usr/bin/env bash
# Compare the Rust port with Beacon's PHP, input by input.
#
#   tests/parity.sh /path/to/beacon-checkout [path/to/cpcmd]
#
# 1. argument parsing   EvalCommand::parseArgs  vs  beacon::parse_arg
# 2. output formats     Formatter\{Php,Json,Bash}  vs  beacon::render
# 3. whole requests     parseArgs + LocalClient + Formatter  vs  cpcmd,
#                       both talking to tests/mock-panel
# 4. the panel's ArgumentParsingTest, on the Rust parser and on Beacon's
# 5. YAML output        Symfony\Component\Yaml\Yaml::dump  vs  yaml::dump
#
# Step 3 needs Beacon's LocalClient.php: either in the checkout
# (src/apisnetworks/Beacon/LocalClient.php) or named by $LOCALCLIENT.
# Step 5 needs a checkout of https://github.com/symfony/yaml that runs on
# the installed php, named by $SYMFONY_YAML; without it the step is skipped.
# Needs php (7.4+) and python3.  Nothing from Beacon or Symfony is installed
# or run apart from the class files named above and the Yaml component's own.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
beacon=${1:?usage: parity.sh /path/to/beacon-checkout [cpcmd]}
bin=$(readlink -f "${2:-$here/../target/release/cpcmd}")
[[ -f $beacon/src/apisnetworks/Beacon/Commands/EvalCommand.php ]] || { echo "$beacon is not a Beacon checkout" >&2; exit 2; }
[[ -x $bin ]] || { echo "build first: cargo build --release" >&2; exit 2; }
command -v php >/dev/null || { echo "php not found" >&2; exit 2; }

box=$(mktemp -d)
panel_pid=
trap '[[ -n $panel_pid ]] && kill "$panel_pid" 2>/dev/null; rm -rf "$box"' EXIT
fail=0

compare() { # label, reference file, candidate file, record separator, [skip-pattern]
    python3 - "$@" <<'PY' || fail=1
import sys
label, ref, cand, sep = sys.argv[1:5]
sep = b"\0" if sep == "nul" else b"\n"
a = open(ref, "rb").read().split(sep)
b = open(cand, "rb").read().split(sep)
bad = [i for i in range(max(len(a), len(b))) if (a[i] if i < len(a) else None) != (b[i] if i < len(b) else None)]
print("%s %-28s %d records, %d differ" % ("ok  " if not bad else "FAIL", label, max(len(a), len(b)) - 1, len(bad)))
for i in bad[:5]:
    print("     #%d  php : %r\n          rust: %r" % (i, a[i][:160] if i < len(a) else None, b[i][:160] if i < len(b) else None))
sys.exit(1 if bad else 0)
PY
}

echo "== argument parsing"
python3 "$here/parity/corpus.py" args > "$box/args"
php "$here/parity/args.php" "$beacon" < "$box/args" > "$box/args.php"
"$bin" __parse-args < "$box/args" > "$box/args.rs"
compare "parseArgs" "$box/args.php" "$box/args.rs" nl

echo "== output formats"
# Top-level null is left out for bash: Beacon's formatter throws on it.
python3 "$here/parity/corpus.py" values > "$box/values"
grep -vx null "$box/values" > "$box/values.bash"
for f in php json bash; do
    in=$box/values; [[ $f == bash ]] && in=$box/values.bash
    php "$here/parity/format.php" "$beacon" "$f" < "$in" > "$box/fmt.$f.php"
    "$bin" __format "$f" < "$in" > "$box/fmt.$f.rs"
    compare "--format=$f" "$box/fmt.$f.php" "$box/fmt.$f.rs" nul
done

client=${LOCALCLIENT:-$beacon/src/apisnetworks/Beacon/LocalClient.php}
if [[ ! -f $client ]]; then
    echo "== whole requests: skipped (no LocalClient.php; set LOCALCLIENT=/path/to/LocalClient.php)"
else
    echo "== whole requests against tests/mock-panel"
    sock=$box/panel.sock
    "$here/mock-panel" "$sock" > "$box/panel.out" 2>&1 &
    panel_pid=$!
    for _ in {1..50}; do grep -q ready "$box/panel.out" 2>/dev/null && break; sleep 0.1; done
    big=$(printf 'x%.0s' {1..100000})
    n=0; bad=0
    request() { # service [args...]
        local f rc_php rc_rs
        for f in php json bash; do
            rc_php=0; rc_rs=0
            php "$here/parity/exec.php" "$beacon" "$client" "$sock" "$f" "$@" > "$box/o.php" 2> "$box/e.php" || rc_php=$?
            "$bin" --socket="$sock" --format="$f" -- "$@" > "$box/o.rs" 2> "$box/e.rs" || rc_rs=$?
            n=$((n + 1))
            if [[ $rc_php != "$rc_rs" ]] || ! cmp -s "$box/o.php" "$box/o.rs" || ! cmp -s "$box/e.php" "$box/e.rs"; then
                bad=$((bad + 1))
                echo "FAIL --format=$f ${*:0:4} (exit php=$rc_php rust=$rc_rs)"
                diff <(head -c 300 "$box/o.php"; echo; head -c 300 "$box/e.php") <(head -c 300 "$box/o.rs"; echo; head -c 300 "$box/e.rs") | head -8
            fi
        done
    }
    request common_whoami
    request common_get_uptime
    request common_get_load
    request common:get-load
    request test_types
    for s in string int float true false null zero empty; do request test_scalar "$s"; done
    request test_echo
    request test_echo null true false 12 -- -7 1.50 1e3 'plain text' "'null'" '"12"'
    request test_echo '[/tmp/a, /tmp/b]' '[imap:1,smtp:1]' '[a:[b:c],d:[1,2]]' '[]' '[a,]'
    request test_echo '[ssl:true,email:admin@example.com]' '[url:"http://x/y",t:12:30:00]' 'foo[bar]' 'x [a]'
    request test_echo 'héllo wörld' '日本語' "it's" 'a\,b' '[0:a]' '[:a]' '' ' '
    request test_echo "$big" "$big" "$big" "$big" "$big" "$big" "$big" "$big" "$big" "$big" "$big" "$big"   # over the mock's size limit
    request misc_list_commands 'admin:*'
    request misc:command-info 'wordpress:install'
    request test_warn
    request test_fail
    request test_fail_bare
    request nope_missing
    request admin_add_site
    echo "$([[ $bad == 0 ]] && echo 'ok  ' || echo FAIL) cpcmd vs LocalClient         $n requests, $bad differ"
    [[ $bad == 0 ]] || fail=1
fi

echo "== the panel's ArgumentParsingTest"
if out=$(CPCMD_BIN=$bin "$here/cliparser.sh" 2>&1); then
    echo "ok   on the Rust parser           $(grep ' tests, ' <<<"$out")"
    echo "ok   $(tail -1 <<<"$out")"
else
    echo "FAIL on the Rust parser"; sed 's/^/     /' <<<"$out"; fail=1
fi
if out=$(CPCMD_BIN=$bin REFERENCE=$beacon "$here/cliparser.sh" 2>&1); then
    echo "ok   on Beacon's PHP parser       $(tail -1 <<<"$out")"
else
    echo "FAIL on Beacon's PHP parser"; sed 's/^/     /' <<<"$out"; fail=1
fi

if [[ -z ${SYMFONY_YAML:-} ]]; then
    echo "== YAML output: skipped (set SYMFONY_YAML=/path/to/symfony-yaml-checkout)"
elif [[ ! -f $SYMFONY_YAML/Dumper.php ]]; then
    echo "== YAML output: $SYMFONY_YAML is not a checkout of symfony/yaml" >&2; fail=1
else
    echo "== YAML output"
    python3 "$here/parity/corpus.py" yaml > "$box/yaml.values"
    cat "$box/values" >> "$box/yaml.values"
    for depth in 0 1 2 3 4 10; do
        php "$here/parity/yaml.php" "$SYMFONY_YAML" "$depth" < "$box/yaml.values" > "$box/yaml.$depth.php"
        "$bin" __format "yaml:$depth" < "$box/yaml.values" > "$box/yaml.$depth.rs"
        compare "Yaml::dump, inline $depth" "$box/yaml.$depth.php" "$box/yaml.$depth.rs" nul
    done
fi

((fail == 0)) && echo "PARITY OK" || { echo "PARITY FAILED"; exit 1; }
