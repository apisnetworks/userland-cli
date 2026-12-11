#!/usr/bin/env bash
# Build the panel-userland-cli RPMs (binary and source) from this tree.
#
#   packaging/build-rpm.sh [options] [-- extra rpmbuild options]
#
#   -r, --release N    package release number (default: 1)
#   -o, --output DIR   where the RPMs are put (default: ./dist)
#   -s, --srpm         build only the source RPM, e.g. to hand to mock
#       --no-check     skip the unit tests in %check
#   -h, --help         show this text
#
# Needs rpm-build and, for the binary package, cargo and gcc:
#
#   dnf install rpm-build cargo gcc
#
# The spec asks for the distribution's cargo and rust packages.  To build
# with a toolchain installed some other way (rustup), add:  -- --nodeps
#
# Version and License come from Cargo.toml, so the spec never has to be
# edited for a release.  The source archive is this working tree as it
# stands, committed or not, without build output.
set -euo pipefail

usage() { sed -n '2,/^set -euo/{/^set -euo/d;s/^# \{0,1\}//;p}' "${BASH_SOURCE[0]}"; }
die() { echo "build-rpm: $*" >&2; exit 1; }

export TMPDIR=/var/tmp
top=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
release=1
output=$top/dist
mode=-ba
extra=()
while (($#)); do
    case $1 in
        -r|--release) release=${2:?--release needs a number}; shift 2 ;;
        --release=*)  release=${1#*=}; shift ;;
        -o|--output)  output=${2:?--output needs a directory}; shift 2 ;;
        --output=*)   output=${1#*=}; shift ;;
        -s|--srpm)    mode=-bs; shift ;;
        --no-check)   extra+=(--without check); shift ;;
        -h|--help)    usage; exit 0 ;;
        --)           shift; extra+=("$@"); break ;;
        *)            die "unknown option $1 (try --help)" ;;
    esac
done
[[ $release =~ ^[0-9A-Za-z._]+$ ]] || die "release '$release' may hold only letters, digits, '.' and '_'"

# name / version / license from the [package] table of Cargo.toml
field() { sed -n '/^\[package\]/,/^\[/{s/^'"$1"' *= *"\(.*\)" *$/\1/p}' "$top/Cargo.toml" | head -n 1; }
name=$(field name)
version=$(field version)
license=$(field license)
[[ -n $name && -n $version ]] || die "cannot read name and version from Cargo.toml"
spec=$top/packaging/$name.spec
[[ -f $spec ]] || die "$spec is missing"
command -v rpmbuild >/dev/null || die "rpmbuild not found (dnf install rpm-build)"
if [[ $mode == -ba ]]; then
    command -v cargo >/dev/null || die "cargo not found (dnf install cargo)"
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work"/{BUILD,BUILDROOT,RPMS,SOURCES,SPECS,SRPMS}

# Source archive: the tree under NAME-VERSION/, minus build output and VCS data.
tar -C "$top" --exclude-vcs --exclude=./target --exclude=./dist --exclude='__pycache__' \
    --owner=0 --group=0 --numeric-owner --sort=name \
    --transform "s,^\.,$name-$version," \
    -czf "$work/SOURCES/$name-$version.tar.gz" .

# The spec, with Version and License taken from Cargo.toml and a changelog
# entry for this build.
subst=(-e "s/^Version:.*/Version:        $version/")
if [[ -n $license ]]; then
    subst+=(-e "s|^License:.*|License:        $(sed 's/[&|\\]/\\&/g' <<<"$license")|")
fi
sed "${subst[@]}" "$spec" > "$work/SPECS/$name.spec"
packager=${RPM_PACKAGER:-}
if [[ -z $packager ]] && git -C "$top" rev-parse --git-dir >/dev/null 2>&1; then
    packager="$(git -C "$top" config user.name || true) <$(git -C "$top" config user.email || true)>"
    [[ $packager == " <>" ]] && packager=
fi
: "${packager:=$(id -un) <$(id -un)@$(hostname -f 2>/dev/null || hostname)>}"
origin="the source tree"
if git -C "$top" rev-parse --git-dir >/dev/null 2>&1; then
    origin="commit $(git -C "$top" describe --always --dirty)"
fi
{
    printf '* %s %s - %s-%s\n' "$(LC_ALL=C date '+%a %b %d %Y')" "$packager" "$version" "$release"
    printf -- '- Built from %s\n' "$origin"
} >> "$work/SPECS/$name.spec"

defines=(--define "_topdir $work" --define "pkg_release $release")

echo "building $name $version-$release ($([[ $mode == -bs ]] && echo source RPM only || echo binary and source RPM))"
rpmbuild "${defines[@]}" ${extra[@]+"${extra[@]}"} "$mode" "$work/SPECS/$name.spec"

mkdir -p "$output"
shopt -s nullglob
built=("$work"/RPMS/*/*.rpm "$work"/SRPMS/*.rpm)
((${#built[@]})) || die "rpmbuild produced no packages"
cp -f "${built[@]}" "$output/"
echo
for f in "${built[@]}"; do echo "  $output/$(basename "$f")"; done
