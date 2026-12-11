#!/usr/bin/env bash
# End-to-end checks in a throwaway sandbox: cpcmd, the completion broker and
# the bash function, against a mock panel socket and a mock of the panel's
# own cpcmd.  Needs python3 (test harness only).
#
# The broker asks over the socket when run by an account and through the
# panel's cpcmd when run by root or another uid under 1000, so a run as each
# covers both.
#
#   tests/run.sh [directory holding cpcmd and cpcmd-autocomplete]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
bindir=$(readlink -f "${1:-$here/../target/release}")
[[ -x $bindir/cpcmd && -x $bindir/cpcmd-autocomplete ]] || { echo "build first: cargo build --release" >&2; exit 2; }

box=$(mktemp -d)
uid=$(id -u)
own_index=catalog.admin   # the caller's index
((uid == 0)) || own_index=catalog.self.$uid
route=socket              # how the completion broker asks the panel as this uid
((uid >= 1000)) || route=cpcmd
panel_pid=
trap '[[ -n $panel_pid ]] && kill "$panel_pid" 2>/dev/null; rm -rf "$box"' EXIT
# files to complete paths against, as the account would see its own
www=$box/www
mkdir -p "$www/html" "$www/my site" "$box/bin" "$box/copy" "$box/native"
touch "$www"/html/{index.php,wp-config.php}
cp "$bindir/cpcmd" "$bindir/cpcmd-autocomplete" "$box/bin/"
cp "$bindir/cpcmd-autocomplete" "$box/copy/"   # the broker somewhere PATH does not lead
# the panel's own cpcmd: later on PATH than this project's program of the same name
printf '#!/bin/sh\nexec "%s/mock-cpcmd" "$@"\n' "$here" > "$box/native/cpcmd"; chmod +x "$box/native/cpcmd"

export PATH=$box/bin:$box/native:$PATH
export CPCMD_SOCKET=$box/panel.sock
export CPCMD_CACHE_DIR=$box/cache
export CPCMD_RULES=$box/no-rules
export MOCK_LOG=$box/backend.log
export MOCK_CONF=$box/mock.conf
: > "$MOCK_CONF"; : > "$MOCK_LOG"
fail=0
ok()  { printf 'ok   %s\n' "$1"; }
bad() { printf 'FAIL %s\n' "$1"; fail=1; }
check() { # label, got, want
    if [[ $2 == "$3" ]]; then ok "$1"; else bad "$1"; printf '       got:  %q\n       want: %q\n' "$2" "$3"; fi
}
calls() { grep -c "^$1 " "$MOCK_LOG" || true; }

start_panel() {
    "$here/mock-panel" "$CPCMD_SOCKET" > "$box/panel.out" 2>&1 &
    panel_pid=$!
    for _ in {1..50}; do grep -q ready "$box/panel.out" 2>/dev/null && return; sleep 0.1; done
    echo "mock panel did not start" >&2; exit 2
}
stop_panel() { kill "$panel_pid" 2>/dev/null; wait "$panel_pid" 2>/dev/null || true; panel_pid=; }
tab() { cpcmd-autocomplete complete "${3:-cpcmd}" "$1" "${2:-9}"; }
logged() { grep -c -F -x -- "$1" "$MOCK_LOG" || true; }
refused() { # label, expected message (a pattern), command line: exit 1 with that on stderr
    local got rc
    got=$(eval "$3" 2>&1) && rc=0 || rc=$?
    # shellcheck disable=SC2053  # $2 is a pattern
    if [[ $rc == 1 && $got == $2 ]]; then ok "$1"; else bad "$1"; printf '       got:  %s\n       want: %s\n' "$rc $got" "1 $2"; fi
}
start_panel

echo "== index build against every output shape the parser accepts"
shapes="grouped flat colon prefixed"
[[ $route == cpcmd ]] && shapes+=" yaml"   # the panel's cpcmd answering in YAML all the same
for shape in $shapes; do
    for info in bulk permodule single none; do
        rm -rf "$box/cache"
        printf 'MOCK_SHAPE=%s\nMOCK_INFO=%s\n' "$shape" "$info" > "$MOCK_CONF"
        : > "$MOCK_LOG"
        cpcmd-autocomplete refresh >/dev/null 2>&1
        got=$(tab 'cpcmd admin:add' | sed -n 2p)
        sig=0; cpcmd-autocomplete info admin:add-site | grep -q '1\. string \$domain' && sig=1
        want_sig=1; [[ $info == none ]] && want_sig=0
        if [[ $got == add-site && $sig == "$want_sig" && $(calls $route) -gt 0 ]]; then
            ok "list=$shape info=$info"
        else
            bad "list=$shape info=$info (got '$got', signature $sig, $(calls $route) $route calls)"
        fi
    done
done
: > "$MOCK_CONF"

echo "== cpcmd asks over the socket; the broker too, except for callers the socket refuses"
rm -rf "$box/cache"; : > "$MOCK_LOG"
if [[ $route == socket ]]; then
    check "an account: refresh asks over the socket" "$(cpcmd-autocomplete refresh 2>&1 >/dev/null | head -1)" \
        "indexing the API as the current user over $CPCMD_SOCKET ..."
    check "  ... two requests for the index, none through the panel's cpcmd though it is on PATH" "$(calls socket)/$(calls cpcmd)" "2/0"
    check "status says which" "$(cpcmd-autocomplete status | sed -n '1,3p')" "socket:      $CPCMD_SOCKET (present)
requests:    over the socket
cache dir:   $box/cache"
else
    check "uid $uid is under 1000: refresh asks through the panel's own cpcmd" "$(cpcmd-autocomplete refresh 2>&1 >/dev/null | head -1)" \
        "indexing the API as admin through $box/native/cpcmd ..."
    check "  ... two requests for the index, none over the socket" "$(calls cpcmd)/$(calls socket)" "2/0"
    check "  ... each asking for JSON" "$(sort -u "$MOCK_LOG" | tr '\n' '|')" "cpcmd -o json misc:command-info|cpcmd -o json misc:list-commands|"
    check "status says which, and why" "$(cpcmd-autocomplete status | sed -n '1,3p')" "socket:      $CPCMD_SOCKET (present)
requests:    through $box/native/cpcmd: uid $uid is under 1000, and the socket serves accounts only
cache dir:   $box/cache"
    rm -rf "$box/cache"; : > "$MOCK_LOG"
    tab 'cpcmd admin:add' >/dev/null
    for _ in {1..100}; do [[ -e $box/cache/$own_index.lock ]] || break; sleep 0.1; done   # the build it started
    tab 'cpcmd mysql:delete-database example_s' >/dev/null
    check "  ... the first TAB's background build and the value lists go the same way" \
        "$(tab 'cpcmd mysql:delete-database example_s' | sed -n 2p)/$(calls socket)/$(grep -c '^cpcmd -o json mysql:list-databases$' "$MOCK_LOG")" "example_shop/0/1"
    # this project's cpcmd is never taken for the panel's, wherever a copy of it sits
    mkdir -p "$box/elsewhere"; cp "$bindir/cpcmd" "$box/elsewhere/cpcmd"
    check "a copy of this project's cpcmd earlier on PATH is passed over" "$(PATH=$box/elsewhere:$PATH cpcmd-autocomplete status | sed -n 2p)" \
        "requests:    through $box/native/cpcmd: uid $uid is under 1000, and the socket serves accounts only"
    refused "no cpcmd of the panel's anywhere: refresh says so" \
        "cpcmd-autocomplete: the panel's own cpcmd was not found (looked on PATH and in /usr/local/apnscp/bin, /usr/local/sbin)" \
        "PATH=$box/bin:$box/elsewhere:/usr/bin:/bin cpcmd-autocomplete refresh"
    check "  ... and so does status" "$(PATH=$box/bin:/usr/bin:/bin cpcmd-autocomplete status | sed -n 2p)" \
        "requests:    not possible: uid $uid is under 1000, which the socket refuses, and the panel's own cpcmd was not found (looked on PATH and in /usr/local/apnscp/bin, /usr/local/sbin)"
    mkdir -p "$box/deny"; printf '#!/bin/sh\necho "ERROR   : access denied" >&2\nexit 1\n' > "$box/deny/cpcmd"; chmod +x "$box/deny/cpcmd"
    refused "the panel's cpcmd failing: its first line is reported" \
        "*cpcmd-autocomplete: misc:list-commands failed (exit 1): ERROR   : access denied" "PATH=$box/bin:$box/deny:/usr/bin:/bin cpcmd-autocomplete refresh"
    : > "$MOCK_LOG"
    check "cpcmd itself asks over the socket whoever runs it" "$(cpcmd common:whoami)/$(calls socket)/$(calls cpcmd)" "admin/1/0"
    if ((uid == 0)); then   # an account in the same run: the socket
        chmod o+x "$box"; chmod 666 "$CPCMD_SOCKET"; mkdir "$box/acct"; chown 65534:65534 "$box/acct"
        : > "$MOCK_LOG"
        got=$(setpriv --reuid=65534 --regid=65534 --clear-groups env HOME="$box/acct" CPCMD_CACHE_DIR="$box/acct/cache" cpcmd-autocomplete refresh 2>&1 | head -1)
        check "an account (uid 65534) in the same place is served over the socket" "$got/$(calls socket)/$(calls cpcmd)" \
            "indexing the API as the current user over $CPCMD_SOCKET .../2/0"
        chmod o-x "$box"
    fi
    cpcmd-autocomplete refresh >/dev/null 2>&1
fi
# settings and options this program used to have: none of them is read now
printf '#!/bin/sh\necho started >> "%s/trap.log"\necho admin\n' "$box" > "$box/trap"; chmod +x "$box/trap"
: > "$MOCK_LOG"
check "CPCMD_CPCMD, CPCMD_TRANSPORT, CPCMD_SOCKET_MIN_UID are not settings any more" \
    "$(CPCMD_CPCMD=$box/trap CPCMD_TRANSPORT=cpcmd CPCMD_SOCKET_MIN_UID=4000000000 cpcmd common:whoami)/$(calls socket)/$([[ -e $box/trap.log ]] && echo started || echo 'nothing started')" \
    "admin/1/nothing started"
rm -rf "$box/cache"; : > "$MOCK_LOG"
CPCMD_CPCMD=$box/trap CPCMD_TRANSPORT=cpcmd CPCMD_SOCKET_MIN_UID=4000000000 CPCMD_SCOPE=exact CPCMD_VIRTBASE=$box CPCMD_DOMAINMAP=$box/trap \
    cpcmd-autocomplete refresh >/dev/null 2>&1
check "  ... nor for the completion broker" "$(calls $route)/$([[ -e $box/trap.log ]] && echo started || echo 'nothing started')/$(ls "$box/cache" | grep -c '^catalog\.')" "2/nothing started/1"
for o in "-d example.com" "-dexample.com" "--domain=example.com" "-u sam" "--user sam" "-i json" "-l" "--list-commands" "-r 'echo 1;'" "-x" "--debug" "--interactive"; do
    first=${o%% *}; first=${first%%=*}; [[ $first == -d?* ]] && first=-d
    refused "cpcmd $o is refused" "cpcmd: unknown option $first (cpcmd --help lists them)" "cpcmd $o common:whoami"
done
check "  ... and none of them reached the panel" "$(grep -c -v 'misc[_:]' "$MOCK_LOG" || true)" "0"
for f in cli serialize var_dump print; do
    refused "-o $f is not a format" "cpcmd: unknown output format $f (it is one of yaml, json, php, bash)" "cpcmd -o $f common:whoami"
done
refused "cpcmd-autocomplete refresh takes no -d" 'cpcmd-autocomplete: refresh: unexpected argument "-d" (it takes none)' "cpcmd-autocomplete refresh -d example.com"
refused "  ... nor does list" "cpcmd-autocomplete: list: it takes one pattern, such as 'mysql:*', and no options" "cpcmd-autocomplete list -d example.com 'mysql:*'"
refused "  ... nor info" "cpcmd-autocomplete: info: it takes one command, such as file:copy, and no options" "cpcmd-autocomplete info -d example.com file:copy"
check "the options are not offered either" "$(tab 'cpcmd -' 63 | sed 1d | awk '{print $1}' | tr '\n' ' ')" "--color= --dry-run --format= --help --output= --socket= --version -o "
check "  ... and -o offers this program's formats" "$(tab 'cpcmd -o ' 63 | sed 1d | tr '\n' ' ')" "bash json php yaml "
stop_panel   # leaves the socket file behind with nobody listening
refused "a socket nobody listens on: an error" "cpcmd: Cannot connect to $CPCMD_SOCKET: *" "cpcmd common:whoami"
if [[ $route == socket ]]; then
    refused "  ... for refresh as well" "*Cannot connect to $CPCMD_SOCKET: *" "cpcmd-autocomplete refresh"
else
    check "  ... which uid $uid does not need for refresh" "$(cpcmd-autocomplete refresh 2>/dev/null | grep -c '^2041 commands')" "1"
fi
rm -f "$CPCMD_SOCKET"
refused "no socket at all: an error" "cpcmd: Cannot connect to $CPCMD_SOCKET: *" "cpcmd common:whoami"
check "  ... and status says so" "$(cpcmd-autocomplete status | head -1)" "socket:      $CPCMD_SOCKET (not present)"
[[ ! -e $box/trap.log ]] && ok "  ... nothing else was started in its place" || bad "something ran the trap: $(cat "$box/trap.log")"
start_panel

echo "== cold start: first TAB builds the index, later TABs ask nobody"
rm -rf "$box/cache"; : > "$MOCK_LOG"
echo 'MOCK_DELAY=0.2' > "$MOCK_CONF"
check "first TAB completes" "$(tab 'cpcmd admin:get' | sed -n 2p)" "get-domains"
: > "$MOCK_CONF"
for _ in {1..50}; do [[ -e $box/cache/$own_index.lock ]] || break; sleep 0.1; done
check "index built with two requests" "$(calls $route)" "2"
for _ in {1..200}; do tab 'cpcmd admin:add-site ' >/dev/null; done
check "200 completions, no further requests" "$(calls socket)/$(calls cpcmd)" "$([[ $route == socket ]] && echo 2/0 || echo 0/2)"
check "a value list is fetched the same way" "$(tab 'cpcmd scope:set net.' | sed -n 2p)" "net.hostname"
check "  ... by one request for the scopes" "$(grep -c -e '^socket scope_list ' -e '^cpcmd -o json scope:list$' "$MOCK_LOG")/$(calls $route)" "1/3"

echo "== cpcmd: commands over the socket"
check "a string is printed as it is" "$(cpcmd common_get_uptime)" "25 days 10 mins"
check "an array is printed as YAML" "$(cpcmd common_get_load)" $'1: \'0.04\'\n5: \'0.01\'\n15: \'0.00\''
check "  ... ending its last line" "$(cpcmd common_get_load | tail -c 1 | od -An -c | tr -d ' ')" '\n'
check "nested arrays fold at depth 2" "$(cpcmd test_types | sed -n '/^list:/,/^empty:/p')" $'list:\n  - 1\n  - two\n  - [3, 4]\nmap:\n  k: v\n  \'n\': { deep: [true] }\nempty: {  }'
check "YAML_INLINE moves the fold" "$(YAML_INLINE=1 cpcmd test_types | sed -n '/^list:/,/^empty:/p')" $'list: [1, two, [3, 4]]\nmap: { k: v, \'n\': { deep: [true] } }\nempty: {  }'
check "scalars: number, true, false, null" "$(cpcmd test_scalar int)|$(cpcmd test_scalar float)|$(cpcmd test_scalar "'true'")|$(cpcmd test_scalar "'false'")|$(cpcmd test_scalar "'null'")|" "42|1.5|1|||"
check "-o yaml is YAML throughout" "$(cpcmd -o yaml common_get_uptime)|$(cpcmd -o yaml test_scalar "'true'")|$(cpcmd -o yaml test_scalar "'null'")|$(cpcmd --format=yaml test_scalar empty)" "'25 days 10 mins'|true|null|''"
check "php format"        "$(cpcmd -o php common_get_load)" $'Array\n(\n    [1] => 0.04\n    [5] => 0.01\n    [15] => 0.00\n)'
check "json format"       "$(cpcmd --format=json common_get_load)" '{"1":"0.04","5":"0.01","15":"0.00"}'
check "-o json is the same" "$(cpcmd -o json common_get_load)" '{"1":"0.04","5":"0.01","15":"0.00"}'
check "bash format"       "$(cpcmd --format=bash common_get_load)" "(['1']='0.04' ['5']='0.01' ['15']='0.00')"
echo 'MOCK_PARAMS=php7' > "$MOCK_CONF"
check "the record in the ApisCP documentation, as printed there" "$(cpcmd misc:i admin:collect | sed 1d)" "parameters:
  - 'Parameter #0 [ <optional> array or NULL \$params = Array ]'
  - 'Parameter #1 [ <optional> array or NULL \$query = NULL ]'
  - 'Parameter #2 [ <optional> array \$sites = Array ]'
min: 0
max: 3
return: array
signature: 'admin_collect([array \$params,[array \$query,[array \$sites]]])'"
: > "$MOCK_CONF"
refused "--format and -o are one option" "cpcmd: --format and -o are the same option; give one" "cpcmd -o json --format=yaml common:whoami"
declare -A load="$(cpcmd -o bash common_get_load)"
check "bash format populates an array" "${load[5]}" "0.01"
check "module:function-name accepted" "$(cpcmd common:get-uptime)" "25 days 10 mins"
check "arguments are typed" "$(cpcmd --format=json test_echo null true 12 '[a,b]' '[k:v]' "'null'")" '[null,true,12,["a","b"],{"k":"v"},"null"]'
check "options stop at the command" "$(cpcmd -o json test_echo -o -d x --help)" '["-o","-d","x","--help"]'
check "-- before the command" "$(cpcmd -o json -- test_echo -5)" '[-5]'
got=$(cpcmd exec common_whoami 2>&1) && rc=0 || rc=$?
check "no exec word: the first word is the command" "$rc $got" "1 ERROR: exec: command does not exist"
check "warnings go to stderr" "$(cpcmd test_warn 2>&1 >/dev/null | head -1)" "WARNING: disk is nearly full"
check "  ... and the result still prints" "$(cpcmd test_warn 2>/dev/null)" "done"
got=$(cpcmd test_fail 2>&1) && rc=0 || rc=$?
check "failure: exit status"  "$rc" "1"
check "failure: messages"     "$got" $'WARNING: about to fail\nERROR: first error\nERROR: second error'
echo 'MOCK_DELAY=3' > "$MOCK_CONF"
got=$(CPCMD_TIMEOUT=1 cpcmd common_whoami 2>&1) && rc=0 || rc=$?
: > "$MOCK_CONF"
check "timeout" "$rc $got" "1 cpcmd: Timed out waiting on panel"
cpcmd >/dev/null 2>&1 && rc=0 || rc=$?
check "no command: usage, exit 2" "$rc" "2"
check "--help is this program's own, whatever follows" "$(cpcmd --help | head -1)|$(cpcmd --help file:stat | head -1)|$(cpcmd -h | head -1)" \
    "cpcmd - run an ApisCP API command|cpcmd - run an ApisCP API command|cpcmd - run an ApisCP API command"
check "  ... and names every message class with its colour" "$(cpcmd --help | grep -c -E '^  (SUCCESS|INFO|WARNING|ERROR|FATAL, EXCEPTION|REPORT, DEPRECATED|DEBUG) ')" "7"
got=$(cpcmd-autocomplete exec common_whoami 2>&1) && rc=0 || rc=$?
check "cpcmd-autocomplete runs no commands" "$rc" "1"
check "info prints the signature" "$(cpcmd-autocomplete info admin:add-site | sed -n 3p)" "  signature: admin_add_site(string \$domain,string \$admin,[array \$opts])"
check "  ... and the parameters with their defaults" "$(cpcmd-autocomplete info admin:add-site | sed -n 6p)" "   3. array \$opts = []  (optional)  -- service options"
check "  ... and the argument names" "$(cpcmd-autocomplete info admin:add-site | tail -1)" "  by name: --domain= --admin= --opts="

echo "== named arguments"
same() { # label, positional command line, named command line: same request, same answer
    local label=$1 a b la lb; shift
    : > "$MOCK_LOG"; a=$(eval "$1" 2>&1); la=$(grep -v command_info "$MOCK_LOG" | grep -v command-info)
    : > "$MOCK_LOG"; b=$(eval "$2" 2>&1); lb=$(grep -v command_info "$MOCK_LOG" | grep -v command-info)
    if [[ -n $la && $la == "$lb" && $a == "$b" ]]; then ok "$label"; else
        bad "$label"; printf '       positional: %s | %s\n       named:      %s | %s\n' "$la" "$a" "$lb" "$b"; fi
}
same "wordpress:install: --opts and --hostname, path skipped" \
    "cpcmd wordpress:install example.com '' '[empty:1]'" \
    "cpcmd wordpress:install --opts='[empty:1]' --hostname=example.com"
same "admin:kill-site --site" \
    "cpcmd admin:kill-site site12" \
    "cpcmd admin:kill-site --site=site12"
same "file:copy: three defaults filled in before --depth" \
    "cpcmd file:copy /var/www/html /var/www/backup true true false 1" \
    "cpcmd file:copy --source=/var/www/html --dest=/var/www/backup --depth=1"
same "positions and names mixed, in any order" \
    "cpcmd file:copy /a /b true false" \
    "cpcmd file:copy --recursive=false /a --dest=/b"
check "--dry-run prints the positional line" \
    "$(cpcmd --dry-run file:copy --source=/var/www/html --dest=/var/www/backup --depth=1)" \
    "cpcmd file:copy /var/www/html /var/www/backup true true false 1"
check "  ... quoted for the shell" \
    "$(cpcmd --dry-run wordpress:install --opts='[empty:1]' --hostname=example.com)" \
    "cpcmd wordpress:install example.com '' '[empty:1]'"
: > "$MOCK_LOG"
cpcmd --dry-run admin:kill-site --site=site12 >/dev/null
check "  ... and runs nothing" "$(grep -c kill "$MOCK_LOG" || true)" "0"
check "defaults go over the socket as values" "$(cpcmd -o json test:named --a=x --last=1)" '["x","",[],null,10,1.5,"max","12",false,1]'
check "  ... and print as words that read back the same" "$(eval "$(cpcmd --dry-run test:named --a=x --last=1 | sed 's/^cpcmd /cpcmd -o json /')")" \
    '["x","",[],null,10,1.5,"max","12",false,1]'
check "nothing is sent past the last value given" "$(cpcmd -o json test:named --a=x --b=y)" '["x","y"]'
check "underscore command name, name in another case" "$(cpcmd -o json test_named --a=x --B=y)" '["x","y"]'
check "values are typed like positional ones" "$(cpcmd -o json test:named x --opts='[k:v]' --n=null --count=3)" '["x","",{"k":"v"},null,3]'
check "a bare -- ends names" "$(cpcmd -o json test:named --b=y -- --a=x)" '["--a=x","y"]'
check "  ... and is not sent" "$(cpcmd -o json test:echo -- --a=1 --)" '["--a=1","--"]'
check "  ... as it does before the command" "$(cpcmd -o json -- test:named --a=1 --)" '["--a=1","--"]'
check "a bare --flag is a positional value" "$(cpcmd -o json test:echo --flag)" '["--flag"]'
check "  ... taking the next position" "$(cpcmd -o json test:named x --flag)" '["x","--flag"]'
check "  ... also among names" "$(cpcmd -o json test:named --b=y --flag)" '["--flag","y"]'
check "  ... and in what --dry-run prints" "$(cpcmd --dry-run test:named --opts='[]' --flag --n)" "cpcmd test:named --flag --n '[]'"
check "  ... as are -x and --=v" "$(cpcmd -o json test:echo -x --=v --5=6)" '["-x","--=v","--5=6"]'
: > "$MOCK_LOG"
refused "unknown name, with a suggestion" \
    'cpcmd: test:named has no parameter named "cuont" (did you mean --count?); it takes --a, --b, --opts, --n, --count, --ratio, --mode, --digits, --flag, --last, --const, --tail' \
    "cpcmd test:named --a=x --cuont=3"
refused "name given twice" 'cpcmd: test:named: --b is given twice' "cpcmd test:named --a=x --b=1 --b=2"
refused "position and name for one parameter" 'cpcmd: test:named: $a is given twice, as argument 1 and as --a' "cpcmd test:named x --a=y"
refused "required argument missing" 'cpcmd: test:named: missing required argument $a (argument 1 or --a=...)' "cpcmd test:named --b=y"
refused "a default that is a constant cannot be filled in" \
    'cpcmd: test:named: $const cannot be left out here: its default (self::KEEP) is not a plain value; give --const=... as well' \
    "cpcmd test:named --a=x --tail=1"
refused "a command without parameters" 'cpcmd: common:whoami has no parameter named "x": it takes no named arguments' "cpcmd common:whoami --x=1"
refused "a command the panel does not have" \
    'cpcmd: named arguments need the signature of nope:missing: the panel knows no such command' "cpcmd nope:missing --x=1"
check "a refused line sends no command" "$(grep -c -v command_info "$MOCK_LOG" || true)" "0"

echo "== where the signature for named arguments comes from"
cpcmd-autocomplete refresh >/dev/null 2>&1
: > "$MOCK_LOG"
cpcmd admin:kill-site --site=site12 >/dev/null
check "a current index: no extra request" "$(calls socket)" "1"
touch -d '1 hour ago' "$box/cache/$own_index"   # now older than the panel's socket
: > "$MOCK_LOG"
cpcmd admin:kill-site --site=site12 >/dev/null
check "index older than the panel's start: the panel is asked" "$(grep -c '^socket misc_command_info \["admin:kill-site"\]' "$MOCK_LOG")/$(calls socket)" "1/2"
: > "$MOCK_LOG"
cpcmd admin:kill-site --site=site12 >/dev/null
check "  ... once; the answer is kept" "$(calls socket)" "1"
tab 'cpcmd admin:kill' >/dev/null
for _ in {1..50}; do [[ $box/cache/$own_index -nt $CPCMD_SOCKET ]] && break; sleep 0.1; done
[[ $box/cache/$own_index -nt $CPCMD_SOCKET ]] && ok "  ... and the next TAB rebuilds the index" || bad "index not rebuilt after the panel restarted"
rm -rf "$box/cache"; : > "$MOCK_LOG"
cpcmd file:copy --source=/a --dest=/b >/dev/null
check "no index at all: the panel is asked for that one command" "$(grep -c '^socket misc_command_info \["file:copy"\]' "$MOCK_LOG")/$(calls socket)" "1/2"
cpcmd file:copy --source=/a --dest=/b >/dev/null
check "  ... once" "$(calls socket)" "3"
for params in php7 source; do
    rm -rf "$box/cache"; echo "MOCK_PARAMS=$params" > "$MOCK_CONF"
    cpcmd-autocomplete refresh >/dev/null 2>&1
    want="   3. array \$opts = []  (optional)  -- service options"
    [[ $params == php7 ]] && want="   3. array \$opts = Array  (optional)  -- service options"
    check "parameters described the '$params' way: index" "$(cpcmd-autocomplete info admin:add-site | sed -n 6p)" "$want"
    check "  ... names and plain defaults" "$(cpcmd -o json test:named --a=x --b=y)|$(cpcmd -o json admin:kill-site --site=site12)" '["x","y"]|["site12"]'
    got=$(cpcmd -o json test:named --a=x --count=3 2>&1) || true
    want='["x","",[],null,3]'
    [[ $params == php7 ]] && want='cpcmd: test:named: $opts cannot be left out here: its default (Array) is not a plain value; give --opts=... as well'
    check "  ... a skipped array default" "$got" "$want"
    check "  ... given, the rest is filled in" "$(cpcmd -o json test:named --a=x --opts='[]' --count=3)" '["x","",[],null,3]'
done
: > "$MOCK_CONF"
for imode in keyed single none; do
    rm -rf "$box/cache"; echo "MOCK_INFO=$imode" > "$MOCK_CONF"
    got=$(cpcmd -o json test:named --a=x --count=2 2>&1) || true
    want='["x","",[],null,2]'; [[ $imode == none ]] && want='cpcmd: named arguments need the signature of test:named: misc_command_info failed: misc_command_info: filter required'
    check "panel answers command-info in the '$imode' way" "$got" "$want"
done
: > "$MOCK_CONF"
rm -rf "$box/cache"
cpcmd-autocomplete refresh >/dev/null 2>&1

echo "== --color: the labels of the panel's messages"
E=$'\e'
check "--color=yes over the socket: each class its colour, DEBUG faint as a line" "$(cpcmd --color=yes test_warn 2>&1 >/dev/null)" \
    "$E[33mWARNING:$E[0m disk is nearly full
$E[34mINFO:$E[0m fyi
$E[2;34mDEPRECATED:$E[0m old call
$E[2mDEBUG: dbg$E[0m"
got=$(cpcmd --color=yes test_fail 2>&1) && rc=0 || rc=$?
check "errors in red" "$rc $got" "1 $E[33mWARNING:$E[0m about to fail
$E[31mERROR:$E[0m first error
$E[31mERROR:$E[0m second error"
check "every class that is not an error: SUCCESS green, DEPRECATED and REPORT a fainter INFO" "$(cpcmd --color=yes test_messages 2>&1 >/dev/null)" \
    "$E[32mSUCCESS:$E[0m all set
$E[34mINFO:$E[0m fyi
$E[33mWARNING:$E[0m disk is nearly full
$E[2;34mDEPRECATED:$E[0m old call
$E[2;34mREPORT:$E[0m sent to the administrator
$E[2mDEBUG: took 3 ms$E[0m"
got=$(cpcmd --color=yes test_fatal 2>&1) && rc=0 || rc=$?
check "FATAL in bright bold red" "$rc $got" "1 $E[31mERROR:$E[0m first error
$E[1;91mFATAL:$E[0m out of memory"
got=$(cpcmd --color=yes test_exception 2>&1) && rc=0 || rc=$?
check "a success message on a failed call is still SUCCESS; EXCEPTION is coloured as FATAL, line by line" "$rc $got" "1 $E[32mSUCCESS:$E[0m first step done
$E[1;91mEXCEPTION:$E[0m RuntimeException: boom
$E[1;91mEXCEPTION:$E[0m   at step two
$E[2;34mREPORT:$E[0m bug report filed"
got=$(cpcmd test_exception 2>&1) && rc=0 || rc=$?
check "the same without colour: each message under its own label" "$rc $got" "1 SUCCESS: first step done
EXCEPTION: RuntimeException: boom
EXCEPTION:   at step two
REPORT: bug report filed"
check "a message of no known class is shown as an error, the call's result stands" "$(cpcmd test_odd 2>&1)" "ERROR: neither one thing nor another
done"
got=$(cpcmd --color=yes test_report 2>&1) && rc=0 || rc=$?
check "a report is not an error: a call that fails with nothing else says so itself" "$rc $got" "1 $E[2;34mREPORT:$E[0m sent to the administrator
$E[31mERROR:$E[0m test_report failed"
check "the result itself is not coloured" "$(cpcmd --color=yes test_warn 2>/dev/null)" "done"
check "--color alone is yes" "$(cpcmd --color test_warn 2>&1 >/dev/null | head -1)" "$E[33mWARNING:$E[0m disk is nearly full"
check "--color=no" "$(cpcmd --color=no test_warn 2>&1 >/dev/null | head -1)" "WARNING: disk is nearly full"
check "auto, not on a terminal: plain" "$(cpcmd test_warn 2>&1 >/dev/null | head -1)|$(cpcmd --color=auto test_fail 2>&1 | tail -1)" "WARNING: disk is nearly full|ERROR: second error"
check "auto, on a terminal: coloured" "$(python3 "$here/onterminal.py" cpcmd test_warn | head -2)" '\e[33mWARNING:\e[0m disk is nearly full
\e[34mINFO:\e[0m fyi'
check "  ... unless NO_COLOR is set" "$(NO_COLOR=1 python3 "$here/onterminal.py" cpcmd test_warn | head -1)" "WARNING: disk is nearly full"
check "  ... or the terminal is dumb" "$(TERM=dumb python3 "$here/onterminal.py" cpcmd test_warn | head -1)" "WARNING: disk is nearly full"
check "  ... or --color=no says so" "$(python3 "$here/onterminal.py" cpcmd --color=no test_warn | head -1)" "WARNING: disk is nearly full"
check "  ... and --color=yes overrides NO_COLOR" "$(NO_COLOR=1 python3 "$here/onterminal.py" cpcmd --color=yes test_warn | head -1)" '\e[33mWARNING:\e[0m disk is nearly full'
got=$(cpcmd --color=maybe common:whoami 2>&1) && rc=0 || rc=$?
check "a value it does not know" "$rc $got" '1 cpcmd: --color takes auto, yes, no, not "maybe"'
check "the option completes" "$(tab 'cpcmd --col' | sed -n 2p)|$(tab 'cpcmd --color=' 63 | sed 1d | tr '\n' ' ')|$(tab 'cpcmd --color=y' | sed -n 2p)" "--color=|auto no yes |yes"

echo "== the result on stdout, every message on stderr"
streams() { # a command's exit status, its stdout and its stderr, each on its own
    local rc=0
    "$@" > "$box/stdout" 2> "$box/stderr" || rc=$?
    printf 'exit %s\nstdout: %s\nstderr: %s' "$rc" "$(< "$box/stdout")" "$(< "$box/stderr")"
}
every_class="SUCCESS: all set
INFO: fyi
WARNING: disk is nearly full
DEPRECATED: old call
REPORT: sent to the administrator
DEBUG: took 3 ms"
check "over the socket, a call that succeeds" "$(streams cpcmd test_messages)" "exit 0
stdout: done
stderr: $every_class"
check "  ... in each format" "$(for f in yaml json php bash; do printf '%s|' "$(cpcmd -o $f test_messages 2>/dev/null)"; done)" 'done|"done"|done|done|'
check "  ... with colour: none of it on stdout" "$(streams cpcmd --color=yes test_messages | sed -n 1,3p | cat -v)" "exit 0
stdout: done
stderr: ^[[32mSUCCESS:^[[0m all set"
check "  ... a message of no class" "$(streams cpcmd test_odd)" "exit 0
stdout: done
stderr: ERROR: neither one thing nor another"
check "a call that fails: nothing on stdout" "$(streams cpcmd test_fail)" "exit 1
stdout: 
stderr: WARNING: about to fail
ERROR: first error
ERROR: second error"
check "  ... fatal" "$(streams cpcmd test_fatal)" "exit 1
stdout: 
stderr: ERROR: first error
FATAL: out of memory"
check "  ... an exception" "$(streams cpcmd test_exception)" "exit 1
stdout: 
stderr: SUCCESS: first step done
EXCEPTION: RuntimeException: boom
EXCEPTION:   at step two
REPORT: bug report filed"
check "  ... without a word from the panel" "$(streams cpcmd test_fail_bare)" "exit 1
stdout: 
stderr: ERROR: test_fail_bare failed"
check "stderr thrown away: the result alone, to the byte" "$(cpcmd test_messages 2>/dev/null | od -An -c | tr -s ' ')" ' d o n e \n'
check "stdout thrown away: the messages alone" "$(cpcmd test_messages 2>&1 >/dev/null)" "$every_class"
check "this program's own complaints: an option" "$(streams cpcmd --color=maybe common:whoami)" 'exit 1
stdout: 
stderr: cpcmd: --color takes auto, yes, no, not "maybe"'
check "  ... a name the command does not have" "$(streams cpcmd test_named --nosuch=1 | sed -n 1,2p)|$(wc -l < "$box/stderr")" "exit 1
stdout: |1"
check "  ... no panel to ask" "$(CPCMD_SOCKET=$box/nowhere.sock streams cpcmd common:whoami | sed -n 1,2p)|$(wc -l < "$box/stderr")" "exit 1
stdout: |1"

echo "== install and remove: the completion in the user's bash startup files"
home=$box/home; mkdir -p "$home"
rc=$home/.bashrc
inst() { HOME=$home cpcmd-autocomplete "$@" 2>&1; }
rule() { HOME=$home bash "$@" 2>/dev/null || true; }   # what a bash started this way knows about cpcmd
# a new terminal or "su user" is bash -i; ssh, "su -" and "sudo -i" are login shells
plain() { rule -i -c 'complete -p cpcmd 2>&1' | grep -c '^complete -F _cpcmd_autocomplete cpcmd$' || true; }
login() { rule -l -i -c 'complete -p cpcmd 2>&1' | grep -c '^complete -F _cpcmd_autocomplete cpcmd$' || true; }
check "install --dry-run shows the lines" "$(inst install --dry-run | sed -n '1,2p;5,9p')" "would create $rc with these lines:
# >>> cpcmd-autocomplete >>>
case \$- in *i*)
    if [ -n \"\${BASH_VERSION-}\" ] && command -v cpcmd-autocomplete >/dev/null 2>&1; then
        eval \"\$(cpcmd-autocomplete bash)\"
    fi ;;
esac"
check "  ... and what it would do for login shells" "$(inst install --dry-run | tail -1)" \
    "would create $home/.profile with the same lines: a login shell (ssh, su -) reads that file, not ~/.bashrc"
check "  ... and writes nothing" "$(ls -A "$home" | wc -l | tr -d ' ')" "0"
check "no startup files: install makes ~/.bashrc, and ~/.profile for login shells" "$(inst install)" "created $rc with the completion for interactive shells
created $home/.profile with it as well: a login shell (ssh, su -) reads that file, not ~/.bashrc
open a new shell, or: source $rc"
check "  ... an interactive bash now has the rule, and so has a login shell" "$(plain)/$(login)" "1/1"
check "a bash that is not interactive does not, even reading the files" \
    "$(rule -c 'source ~/.bashrc; source ~/.profile; declare -F _cpcmd_autocomplete >/dev/null && echo loaded || echo "not loaded"')" "not loaded"
check "the lines are plain sh: another shell reads ~/.profile without complaint" "$(HOME=$home sh -c '. "$HOME/.profile" && echo fine' 2>&1)|$(HOME=$home sh -i -c '. "$HOME/.profile" && echo fine' 2>&1 | tail -1)" "fine|fine"
check "TAB completes in a shell started the ordinary way" "$(python3 "$here/rcshell.py" "$home")" 'cpcmd admin:'
check "  ... and in a login shell" "$(python3 "$here/rcshell.py" "$home" login)" 'cpcmd admin:'
before=$(cat "$rc" "$home/.profile")
check "a second install changes nothing" "$(inst install)|$([[ $(cat "$rc" "$home/.profile") == "$before" ]] && echo same)" \
    "$rc already has the completion; nothing changed
$home/.profile already has the completion; nothing changed|same"
check "remove takes the lines out of both" "$(inst remove)|$(wc -c < "$rc" | tr -d ' ')/$(wc -c < "$home/.profile" | tr -d ' ')" \
    "took the completion out of $rc
took the completion out of $home/.profile
shells that are open keep it until they exit, or: complete -r cpcmd beacon cpcmd-autocomplete|0/0"
check "  ... and the rule is gone from both kinds of shell" "$(plain)/$(login)" "0/0"
check "  ... TAB is bash's own again" "$(python3 "$here/rcshell.py" "$home")" 'cpcmd adm'
check "a second remove has nothing to do" "$(inst remove)" "no cpcmd-autocomplete lines in $rc or in a login file; nothing to remove"
rm -f "$home/.profile"

# the usual skeleton: ~/.bash_profile reads ~/.bashrc, so the lines there reach a login shell
printf '%s\n' '# .bash_profile' 'if [ -f ~/.bashrc ]; then' '	. ~/.bashrc' 'fi' > "$home/.bash_profile"; cp -p "$home/.bash_profile" "$box/profile.orig"
printf '%s\n' '# my settings' "alias ll='ls -l'" '' 'export EDITOR=vi' > "$rc"; chmod 600 "$rc"; cp -p "$rc" "$box/bashrc.orig"
check "a login file that reads ~/.bashrc is left alone" "$(inst install | sed -n 1,2p)|$(cmp -s "$home/.bash_profile" "$box/profile.orig" && echo untouched)" \
    "added the completion for interactive shells to $rc
a login shell (ssh, su -) gets it through $home/.bash_profile, which reads ~/.bashrc|untouched"
check "  ... the existing ~/.bashrc gets the lines at its end" "$(head -4 "$rc" | cmp -s - "$box/bashrc.orig" && echo kept)|$(tail -1 "$rc")" "kept|# <<< cpcmd-autocomplete <<<"
check "  ... and both kinds of shell have the rule, with the user's own settings" "$(plain)/$(login)/$(rule -l -i -c 'alias ll')" "1/1/alias ll='ls -l'"
# the broker run from a place PATH does not lead to writes its full path into the lines
check "installed from elsewhere: the lines are brought up to date" "$(HOME=$home "$box/copy/cpcmd-autocomplete" install | head -1)|$(grep -c "CPCMD_AUTOCOMPLETE_BIN=$box/copy/cpcmd-autocomplete" "$rc")|$(grep -c '>>> cpcmd-autocomplete >>>' "$rc")" \
    "brought the cpcmd-autocomplete lines in $rc up to date|1|1"
check "  ... mode and place of the file's own lines kept" "$(stat -c %a "$rc")|$(head -4 "$rc" | cmp -s - "$box/bashrc.orig" && echo kept)" "600|kept"
check "  ... and they work without the program on PATH" "$(HOME=$home PATH=/usr/bin:/bin bash -l -i -c 'complete -p cpcmd; echo "$CPCMD_AUTOCOMPLETE_BIN"' 2>/dev/null)" "complete -F _cpcmd_autocomplete cpcmd
$box/copy/cpcmd-autocomplete"
inst remove >/dev/null
cmp -s "$rc" "$box/bashrc.orig" && ok "remove gives the file back byte for byte" || bad "file differs after remove: $(diff "$box/bashrc.orig" "$rc" | head -3)"
check "  ... with its mode" "$(stat -c %a "$rc")" "600"

# a login file that does not read ~/.bashrc gets the lines itself
printf '%s\n' '# .bash_profile' 'export EDITOR=vi' '# . ~/.bashrc used to be here' > "$home/.bash_profile"; cp -p "$home/.bash_profile" "$box/profile.orig"
check "a login file that does not read ~/.bashrc gets the lines too" "$(inst install | sed -n 1,2p)" \
    "added the completion for interactive shells to $rc
added it to $home/.bash_profile as well: a login shell (ssh, su -) reads that file, which does not read ~/.bashrc"
check "  ... and both kinds of shell have the rule" "$(plain)/$(login)" "1/1"
check "  ... no ~/.profile is made beside it" "$([[ -e $home/.profile ]] && echo made || echo none)" "none"
inst remove >/dev/null
cmp -s "$rc" "$box/bashrc.orig" && cmp -s "$home/.bash_profile" "$box/profile.orig" && ok "remove gives both files back byte for byte" || bad "files differ after remove"
# once the user makes it read ~/.bashrc, lines of ours in it are kept current but not added
inst install >/dev/null; printf '. ~/.bashrc\n' >> "$home/.bash_profile"
check "  ... lines already in a login file stay current when it comes to read ~/.bashrc" \
    "$(HOME=$home "$box/copy/cpcmd-autocomplete" install | sed -n 1,2p)|$(grep -c "CPCMD_AUTOCOMPLETE_BIN=$box/copy" "$home/.bash_profile")" \
    "brought the cpcmd-autocomplete lines in $rc up to date
brought the cpcmd-autocomplete lines in $home/.bash_profile up to date|1"
inst remove >/dev/null
rm -f "$home/.bash_profile"

# bash reads ~/.profile when there is neither ~/.bash_profile nor ~/.bash_login
printf '%s\n' 'PATH=$PATH:$HOME/bin' > "$home/.profile"
check "~/.profile as the login file" "$(inst install | sed -n 2p)|$(plain)/$(login)|$(HOME=$home sh -c '. "$HOME/.profile" && echo fine' 2>&1)" \
    "added it to $home/.profile as well: a login shell (ssh, su -) reads that file, which does not read ~/.bashrc|1/1|fine"
inst remove >/dev/null
check "  ... given back as it was" "$(cat "$home/.profile")" 'PATH=$PATH:$HOME/bin'
rm -f "$home/.profile"; printf '%s\n' '. ~/.bashrc' > "$home/.bash_profile"   # for what follows: only ~/.bashrc is written

if ((uid == 0)); then   # as with sudo: root working on someone else's file
    chown 65534:65534 "$rc"; inst install >/dev/null; HOME=$home "$box/copy/cpcmd-autocomplete" install >/dev/null; inst remove >/dev/null
    check "root leaves the file with its owner" "$(stat -c %u:%g "$rc")" "65534:65534"
    chown "$uid" "$rc"
fi
mkdir -p "$home/dotfiles"; mv "$rc" "$home/dotfiles/bashrc"; ln -s dotfiles/bashrc "$rc"
inst install >/dev/null; HOME=$home "$box/copy/cpcmd-autocomplete" install >/dev/null; inst remove >/dev/null
[[ -L $rc ]] && cmp -s "$home/dotfiles/bashrc" "$box/bashrc.orig" && ok "a linked ~/.bashrc stays a link, its target edited" || bad "link handling: $(ls -l "$rc")"
check "-f names one file, and only that one is written" "$(inst install -f "$home/other.sh")|$(grep -c 'cpcmd-autocomplete bash' "$home/other.sh")|$(grep -c 'cpcmd-autocomplete' "$home/dotfiles/bashrc" || true)" \
    "created $home/other.sh with the completion for interactive shells
open a new shell, or: source $home/other.sh|1|0"
check "  ... and taken out again" "$(inst remove --file="$home/other.sh" | head -1)" "took the completion out of $home/other.sh"
printf '%s\n' 'x=1' '# >>> cpcmd-autocomplete >>>' 'if true; then' > "$home/broken.sh"; cp "$home/broken.sh" "$box/broken.orig"
got=$(inst install -f "$home/broken.sh") && rc_=0 || rc_=$?
[[ $rc_ == 1 && $got == *"line 2 starts the cpcmd-autocomplete lines, but nothing ends them"* ]] && cmp -s "$home/broken.sh" "$box/broken.orig" \
    && ok "a start marker without its end: refused, file untouched" || bad "broken markers: $rc_ $got"
# a broken login file stops install before it writes anything, ~/.bashrc included
cp "$home/broken.sh" "$home/.bash_profile"; cp "$home/dotfiles/bashrc" "$box/bashrc.before"
got=$(inst install) && rc_=0 || rc_=$?
[[ $rc_ == 1 && $got == *"nothing ends them"* ]] && cmp -s "$home/dotfiles/bashrc" "$box/bashrc.before" \
    && ok "  ... in the login file: nothing is written anywhere" || bad "broken login file: $rc_ $got"
inst install -f "$home/dotfiles/bashrc" >/dev/null; cp "$home/dotfiles/bashrc" "$box/bashrc.before"
got=$(inst remove) && rc_=0 || rc_=$?
[[ $rc_ == 1 && $got == *"nothing ends them"* ]] && cmp -s "$home/dotfiles/bashrc" "$box/bashrc.before" \
    && ok "  ... and remove takes nothing out of any file" || bad "remove with a broken login file: $rc_ $got"
printf '%s\n' '. ~/.bashrc' > "$home/.bash_profile"; inst remove >/dev/null
got=$(inst install extra) && rc_=0 || rc_=$?
check "an unknown argument is refused" "$rc_ $got" "1 cpcmd-autocomplete: install: unknown argument \"extra\" (it takes -f FILE and --dry-run)"
check "nothing is left beside the files" "$(ls -A "$home" | tr '\n' ' ')" ".bash_profile .bashrc broken.sh dotfiles other.sh "
check "the broker completes its new commands" "$(tab 'cpcmd-autocomplete ins' 9 cpcmd-autocomplete | sed -n 2p)|$(tab 'cpcmd-autocomplete rem' 9 cpcmd-autocomplete | sed -n 2p)|$(tab 'cpcmd-autocomplete install --d' 9 cpcmd-autocomplete | sed -n 2p)" "install|remove|--dry-run"

echo "== argument values: rules, value lists and paths"
check "a value list asked of the panel" "$(tab 'cpcmd mysql:delete-database example_s' | sed -n 2p)" "example_shop"
check "  ... keys of a keyed result" "$(tab 'cpcmd mysql:set-privileges example_r' | sed -n 2p)" "example_ro"
check "paths are the caller's own files" "$(tab "cpcmd file:stat $www/" 63 | sed 1d | tr '\n' '|')" "$www/html/|$www/my\\ site/|"
check "  ... a file, with a space after it" "$(tab "cpcmd file:stat $www/html/i" | sed -n 1,2p | tr '\n' '|')" "0 -|$www/html/index.php|"
check "a hostname has no rule of its own: usage, and nothing offered" "$(tab 'cpcmd wordpress:install bl' | sed -n '1p;3p')" "3 -
  argument 1 (--hostname=): string \$hostname  -- domain or subdomain"
printf '%s\n' '*  hostname  api:common:get-service-value aliases aliases|values' '*  site  sites' 'aliases:add-domain  #2  dirs' > "$box/rules"; chmod 600 "$box/rules"
check "  ... until a rules file names a source for it" "$(CPCMD_RULES=$box/rules tab 'cpcmd wordpress:install bl' | sed -n 2p)" "blog-site.com"
check "  ... by name as well" "$(CPCMD_RULES=$box/rules tab 'cpcmd wordpress:install --hostname=sh' | sed -n 2p)" "shop.example.net"
check "directories only, where a rule asks for them" "$(CPCMD_RULES=$box/rules tab "cpcmd aliases:add-domain x.com $www/" 63 | grep -c '^/')/$(CPCMD_RULES=$box/rules tab "cpcmd aliases:add-domain x.com $www/html/" 63 | grep -c '^/' || true)" "2/0"
check "the sources that read the host's /home/virtual are gone" "$(CPCMD_RULES=$box/rules cpcmd-autocomplete rules | sed -n 1,2p)" "# $box/rules: 2 rules
#   line 2: unknown source \"sites\""
check "  ... from the built-in rules as well" "$(cpcmd-autocomplete rules | awk '!/^#/ && NF >= 3 { print $3 }' | sort -u | tr '\n' ' ')" "api:mysql:list-databases api:mysql:list-users|keys commands dirs paths scopes "

echo "== interactive bash (real readline, through a pty)"
export WWW=$www   # the tests complete paths under it
python3 "$here/interactive.py" || fail=1
echo "== hint redraw keeps the screen in step with readline"
python3 "$here/screen.py" || fail=1

((fail == 0)) && echo "ALL PASSED" || { echo "SOME CHECKS FAILED"; exit 1; }
