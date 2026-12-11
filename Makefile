PREFIX      ?= /usr/local
BINDIR      ?= $(PREFIX)/bin
# bash-completion loads files from here on first use of the command.
COMPLETIONS ?= /usr/share/bash-completion/completions
CARGO       ?= cargo
PROGRAMS    := cpcmd cpcmd-autocomplete
OUT         := target/release
HOST        := $(shell rustc -vV 2>/dev/null | sed -n 's/^host: //p')

.PHONY: build static test check cliparser parity rpm srpm install uninstall clean

build:
	$(CARGO) build --release

# Self-contained binaries: nothing for the dynamic loader to do at start-up
# (about 0.4 ms less per TAB) and no glibc version to match, so they can be
# built on one machine and copied to the panel.  Needs the static C library
# (glibc-static on RHEL-likes); the musl target is an alternative:
#   cargo build --release --target x86_64-unknown-linux-musl
static:
	RUSTFLAGS="-C target-feature=+crt-static" $(CARGO) build --release --target $(HOST)
	mkdir -p $(OUT) && cp $(addprefix target/$(HOST)/release/,$(PROGRAMS)) $(OUT)/

test:
	$(CARGO) test --release

# End-to-end run against tests/mock-panel and tests/mock-cpcmd (stand-ins
# for the panel's socket and its own cpcmd) in a temporary directory (needs
# python3).  The completion asks over the socket when an account runs it and
# through the panel's cpcmd when root does, so run it as each.
check: build
	tests/run.sh $(OUT)

# The panel's ArgumentParsingTest, run as it is against the Rust parser, and
# its collapse() against the port (needs php 8.1+).  Other test files can be
# given to tests/cliparser.sh.
cliparser: build
	CPCMD_BIN=$(OUT)/cpcmd tests/cliparser.sh

# Byte-for-byte comparison with Beacon's PHP, and of the YAML output with
# Symfony's (needs php, a Beacon checkout and, for YAML, one of symfony/yaml):
#   make parity BEACON=/path/to/beacon [LOCALCLIENT=/path/to/LocalClient.php]
#               [SYMFONY_YAML=/path/to/symfony-yaml]
parity: build
	@test -n "$(BEACON)" || { echo "usage: make parity BEACON=/path/to/beacon-checkout [SYMFONY_YAML=/path/to/symfony-yaml]" >&2; exit 2; }
	LOCALCLIENT="$(LOCALCLIENT)" SYMFONY_YAML="$(SYMFONY_YAML)" tests/parity.sh "$(BEACON)" $(OUT)/cpcmd

# Binary and source RPMs in ./dist (needs rpm-build, cargo, gcc).
# packaging/build-rpm.sh --help lists the options, e.g. --release N.
rpm:
	packaging/build-rpm.sh

srpm:
	packaging/build-rpm.sh --srpm

# A cpcmd already at $(BINDIR) that is not this program would be lost.  A
# link is replaced (what it points to stays where it is); a file is left
# alone unless it is an earlier build of this program or FORCE=1 is given.
install:
	@for p in $(PROGRAMS); do test -x $(OUT)/$$p || { echo "run 'make build' (or 'make static') first" >&2; exit 1; }; done
	@old=$(DESTDIR)$(BINDIR)/cpcmd; \
	if [ -L "$$old" ]; then \
		echo "replacing the link $$old -> $$(readlink -f "$$old")"; \
	elif [ -e "$$old" ] && [ -z "$(FORCE)" ] && ! grep -aq 'cpcmd-autocomplete info COMMAND' "$$old"; then \
		echo "$$old exists and is not this program." >&2; \
		echo "Move it aside, or install over it with: make install FORCE=1" >&2; \
		exit 1; \
	fi
	install -d $(DESTDIR)$(BINDIR) $(DESTDIR)$(COMPLETIONS)
	install -m755 $(addprefix $(OUT)/,$(PROGRAMS)) $(DESTDIR)$(BINDIR)/
	install -m644 completions/cpcmd.bash $(DESTDIR)$(COMPLETIONS)/cpcmd
	for c in beacon cpcmd-autocomplete; do ln -sf cpcmd $(DESTDIR)$(COMPLETIONS)/$$c; done
	@echo "installed; open a new shell, or: source <(cpcmd-autocomplete bash)"

uninstall:
	@old=$(DESTDIR)$(BINDIR)/cpcmd; \
	if [ -e "$$old" ] && ! grep -aq 'cpcmd-autocomplete info COMMAND' "$$old"; then \
		echo "leaving $$old alone: it is not this program" >&2; \
	else \
		rm -f "$$old"; \
	fi
	rm -f $(DESTDIR)$(BINDIR)/cpcmd-autocomplete
	rm -f $(addprefix $(DESTDIR)$(COMPLETIONS)/,cpcmd beacon cpcmd-autocomplete)

clean:
	$(CARGO) clean
