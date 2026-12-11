# Normally built through packaging/build-rpm.sh, which takes Version and
# License from Cargo.toml and passes pkg_release.  It also builds on its
# own:  rpmbuild -ba panel-userland-cli.spec  with Source0 in SOURCES.

# Cargo's release profile strips the binary; nothing is left for debuginfo.
%global debug_package %{nil}

# rpmbuild --without check skips the unit tests
%bcond_without check

Name:           panel-userland-cli
Version:        0.17.0
Release:        %{?pkg_release}%{!?pkg_release:1}%{?dist}
Summary:        ApisCP API commands and bash completion over the panel socket

License:        MIT
Source0:        %{name}-%{version}.tar.gz

# No crates are needed: the program uses only the Rust standard library.
BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  gcc
Requires:       bash-completion
Requires(pre):  grep

# Called api-runtime before 0.12.0 and platform-userland-cli from 0.13.0 to
# 0.15.0.
Provides:       api-runtime = %{version}-%{release}
Obsoletes:      api-runtime < 0.12.0
Provides:       platform-userland-cli = %{version}-%{release}
Obsoletes:      platform-userland-cli < 0.16.0

%description
Two programs for ApisCP's API, for use inside an account's filesystem:

cpcmd runs an API command and prints the result, as YAML by default.
Arguments are given by position or as --name=value.  The request goes to
the panel over its local socket (/.socket/panel.sock), and the panel
answers as the calling user.  The panel's messages are printed under the
label of their class, coloured on a terminal.

cpcmd-autocomplete completes cpcmd and beacon command lines in bash,
including argument names and their values, from a cached index of the API
that it builds over the same socket.  For root and other callers under uid
1000, whom the socket refuses, it builds the index through the panel's own
cpcmd.  The package installs the completion for all users;
"cpcmd-autocomplete install" adds it to one user's bash startup files where
that does not reach.

%prep
%autosetup

%build
cargo build --release --locked --offline

%install
install -d -m 0755 %{buildroot}%{_bindir}
install -p -m 0755 target/release/cpcmd target/release/cpcmd-autocomplete %{buildroot}%{_bindir}/
install -D -p -m 0644 completions/cpcmd.bash \
    %{buildroot}%{_datadir}/bash-completion/completions/cpcmd
for c in beacon cpcmd-autocomplete; do
    ln -s cpcmd %{buildroot}%{_datadir}/bash-completion/completions/$c
done
# site-wide argument rules go here (see rules.example)
install -d -m 0755 %{buildroot}%{_sysconfdir}/cpcmd
# root's index of the API; the program insists on a directory only root can write
install -d -m 0700 %{buildroot}%{_localstatedir}/cache/cpcmd

%check
%if %{with check}
cargo test --release --locked --offline
%endif

%pre
# First install: a cpcmd already at this path that is not this program would
# be lost.  A link is replaced, since what it points to stays where it is; a
# file stops the install (unless it is this program, put there by "make
# install").
if [ "$1" -eq 1 ]; then
    old=%{_bindir}/cpcmd
    if [ -L "$old" ]; then
        echo "%{name}: replacing the link $old -> $(readlink -f "$old")" >&2
    elif [ -e "$old" ] && ! grep -aq 'cpcmd-autocomplete info COMMAND' "$old"; then
        echo "%{name}: $old exists and is not this program; move it aside and install again" >&2
        exit 1
    fi
fi

%postun
# On removal (not upgrade) drop the cache: it only holds data rebuilt on demand.
if [ "$1" -eq 0 ]; then
    rm -rf %{_localstatedir}/cache/cpcmd
fi

%files
%license LICENSE
%doc README.md rules.example
%{_bindir}/cpcmd
%{_bindir}/cpcmd-autocomplete
%{_datadir}/bash-completion/completions/cpcmd
%{_datadir}/bash-completion/completions/beacon
%{_datadir}/bash-completion/completions/cpcmd-autocomplete
%dir %{_sysconfdir}/cpcmd
%dir %attr(0700,root,root) %{_localstatedir}/cache/cpcmd

%changelog
