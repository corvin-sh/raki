# HueRaki Makefile
#
# Common entry points for building, testing, and installing the `raki` CLI.
# Installation is user-scoped only — no system-wide targets.

# Build environment: cap parallel jobs for the shared box and use sccache only
# when it is on PATH. Callers may override either variable.
export CARGO_BUILD_JOBS ?= 7
export RUSTC_WRAPPER ?= $(shell command -v sccache)

CARGO        ?= cargo
RUSTC        ?= rustc
GH           ?= gh
CLI_CRATE    := hueraki-cli
BIN_NAME     := raki
RELEASE_BIN  := target/release/$(BIN_NAME)
DEBUG_BIN    := target/debug/$(BIN_NAME)
# Source prereqs for $(RELEASE_BIN) / $(DEBUG_BIN) (DEFER-RAKI-MAKEFILE-STALE):
# without these, the binary targets had NO file deps, so `make build` looked
# up-to-date to Make on every source edit and only succeeded because cargo's
# internal staleness check re-ran inside the recipe. Listing the source files
# here makes the Makefile honest about staleness — a touch of any `.rs` or
# Cargo.toml correctly re-triggers the recipe; an unchanged tree is a no-op
# (the recipe is not invoked at all, so cargo isn't even consulted).
# Non-recursive glob: every crate is single-file (one src/lib.rs or src/main.rs) by repo convention; revisit if a crate goes multi-file.
RUST_SOURCES := $(wildcard crates/*/src/*.rs) $(wildcard crates/*/tests/*.rs) $(wildcard crates/*/Cargo.toml) Cargo.toml Cargo.lock
EXAMPLE      := docs/examples/checkout.reqspec
EXAMPLE_NEXT := docs/examples/checkout-next.reqspec
GH_REPO      ?= corvin-sh/raki
RELEASE      ?= latest
PREFIX       ?= $(HOME)/.cargo
BIN_DIR      := $(PREFIX)/bin
# $(call sq,TEXT): TEXT as one single-quoted shell word. Each single quote in
# it is written '\'' , so a double quote, a single quote, a backquote, $(...)
# or a space in PREFIX stays literal text of that one word and runs nothing.
# make splits a recipe at a newline, where no quoting helps, so a TEXT that
# holds one is refused. make itself expands a $(...) given on its command
# line before this sees it; a literal one is written $$(...).
define nl


endef
sq = $(if $(findstring $(nl),$(1)),$(error a newline in PREFIX is not supported),'$(subst ','\'',$(1))')
UNAME_S      := $(shell uname -s)
UNAME_M      := $(shell uname -m)
DETECTED_TARGET := unsupported
ifeq ($(UNAME_S),Darwin)
  ifeq ($(UNAME_M),arm64)
    DETECTED_TARGET := aarch64-apple-darwin
  else ifeq ($(UNAME_M),x86_64)
    DETECTED_TARGET := x86_64-apple-darwin
  endif
else ifeq ($(UNAME_S),Linux)
  ifeq ($(UNAME_M),x86_64)
    DETECTED_TARGET := x86_64-unknown-linux-gnu
  else ifeq ($(UNAME_M),aarch64)
    DETECTED_TARGET := aarch64-unknown-linux-gnu
  else ifeq ($(UNAME_M),arm64)
    DETECTED_TARGET := aarch64-unknown-linux-gnu
  endif
endif
TARGET       ?= $(DETECTED_TARGET)
ARCHIVE      := hueraki-$(TARGET).tar.gz
DOWNLOAD_DIR := .release-bin

GIT          ?= git
# `make raki-gate`: the self-spec, the store it is checked against, and the
# file that holds the lowest count of implemented invariants allowed.
SPEC         ?= raki.reqspec
STORE        ?= .hueraki/store
RATCHET_BASELINE := .hueraki/ratchet.baseline
GIT_REMOTE   ?= origin
GIT_BRANCH   ?= main

.PHONY: all help build build-debug release test test-fast lint help-lint doc-lint lint-fix check fmt fmt-check clippy \
        run doc clean install install-bin install-source uninstall update examples plugin-test raki-gate verify export-public ci dev-setup print-build-env

all: build

help:
	@echo "HueRaki — make targets"
	@echo ""
	@echo "  build            Build the raki CLI in release mode"
	@echo "  build-debug      Build the raki CLI in debug mode"
	@echo "  release          Alias for build"
	@echo "  test             Run the workspace test suite"
	@echo "  check            cargo check across the workspace"
	@echo "  fmt              Format the workspace with rustfmt"
	@echo "  fmt-check        Verify formatting without writing"
	@echo "  clippy           Run clippy with warnings denied"
	@echo "  lint             fmt-check + clippy + help-lint"
	@echo "  help-lint        fail when raki help, usage or output text names a banned word"
	@echo "  doc              Build rustdoc for the workspace"
	@echo "  run ARGS=...     Run raki via cargo (e.g. make run ARGS='check $(EXAMPLE)')"
	@echo "  examples         Run every CLI gate against docs/examples"
	@echo "  print-build-env  Print CARGO_BUILD_JOBS and the RUSTC_WRAPPER in use"
	@echo "  plugin-test      Build raki, then run every plugin/tests/*.sh smoke script"
	@echo "  raki-gate        Strict coverage of every claim of SPEC (raki.reqspec) against STORE, then the implemented-invariant ratchet"
	@echo "  verify           ci, then doc-lint, then raki-gate, then the strict coverage with --require-test, then raki conflicts on SPEC,"
	@echo "                   then the unclaimed-code check, then the self-tests of scripts/public-check.sh and scripts/raki-checkout.sh (where present), then tools/export-public-selftest.sh (export of HEAD, leak guard, verify of the export)"
	@echo "  export-public COMMIT=... TARGET=... [NAMES=...] (default \$$HOME/.config/publish-guard/names.txt; missing = exit 2)"
	@echo "                   Build the public export of COMMIT in the empty directory TARGET, run the leak guard and make verify there; never pushes"
	@echo "  install          Build and install raki from the checkout into PREFIX/bin (default ~/.cargo/bin)"
	@echo "  install-source   Alias of install"
	@echo "  install-bin      Download a raki release binary into PREFIX/bin instead (needs gh and a published release)"
	@echo "  uninstall        cargo uninstall raki from the root PREFIX (default ~/.cargo)"
	@echo "  update           git pull --ff-only + reinstall raki"
	@echo "  clean            cargo clean"
	@echo "  ci               fmt-check + clippy + test + plugin-test"

build release: $(RELEASE_BIN)

$(RELEASE_BIN): $(RUST_SOURCES)
	$(CARGO) build --release -p $(CLI_CRATE) --locked

build-debug: $(DEBUG_BIN)

$(DEBUG_BIN): $(RUST_SOURCES)
	$(CARGO) build -p $(CLI_CRATE)

test:
	$(CARGO) nextest run --workspace --locked
	$(CARGO) test --workspace --locked --doc

check:
	$(CARGO) check --workspace --locked

fmt:
	$(CARGO) fmt --all

fmt-check:
	$(CARGO) fmt --all -- --check

clippy:
	$(CARGO) clippy --workspace --all-targets --locked -- -D warnings

lint: fmt-check clippy help-lint doc-lint

# Public docs: no removed command or flag in docs/ (outside reports, adr and
# history), with a self-test that the check bites, and every relative .md link
# and #anchor of the core reference pages resolves.
doc-lint:
	@sh tools/check-removed-names-selftest.sh > /dev/null
	@sh tools/check-removed-names.sh
	@sh tools/check-doc-links-selftest.sh > /dev/null
	@sh tools/check-doc-links.sh
	@sh tools/check-refs-selftest.sh > /dev/null
	@[ ! -f tools/gen-publish-names.sh ] || sh tools/gen-publish-names-selftest.sh > /dev/null

# Fail when the help, usage-error or example output of raki names an internal
# id or a retired jargon word; the topic list is read from `raki help`. The
# self-test proves the lint bites on an injected banned word.
help-lint:
	@$(CARGO) build -q -p hueraki-cli --locked
	@RAKI_BIN=./$(DEBUG_BIN) sh tools/check-help-surface-selftest.sh > /dev/null
	@sh tools/check-help-surface.sh ./$(DEBUG_BIN)

doc:
	$(CARGO) doc --workspace --no-deps

run:
	$(CARGO) run -p $(CLI_CRATE) -- $(ARGS)

examples: build
	@RELEASE_BIN="$(RELEASE_BIN)" EXAMPLE="$(EXAMPLE)" EXAMPLE_NEXT="$(EXAMPLE_NEXT)" \
	  sh tools/run-examples.sh
	@RELEASE_BIN="$(RELEASE_BIN)" sh tools/check-tutorial.sh
	@RELEASE_BIN="$(RELEASE_BIN)" sh tools/check-tutorial-selftest.sh

# Smoke scripts of the Claude Code plugin in plugin/ (one per skill). Each
# script gets RAKI as the absolute path of the freshly built release binary and
# must exit 0; the first failing script fails the target.
plugin-test: build
	@set -e; for t in plugin/tests/*.sh; do \
	  [ -e "$$t" ] || { echo "plugin-test: no plugin/tests/*.sh found" >&2; exit 1; }; \
	  echo "== $$t"; \
	  RAKI="$(CURDIR)/$(RELEASE_BIN)" sh "$$t"; \
	done

# The spec gate of this repository, run with the raki of the working tree.
# 1. Strict closure: every claim of $(SPEC) has an implemented invariant in
#    $(STORE) and every lineage span of it is fresh.
# 2. Ratchet: the store holds at least as many implemented invariants as the
#    integer in $(RATCHET_BASELINE). The count is `summary.invariants` of
#    `raki invariant list --format json` (#179), not a count of text lines. Raise the baseline when invariants are
#    added; the gate fails when the count falls below it.
raki-gate: build
	$(RELEASE_BIN) check --coverage --strict --store $(STORE) --spec $(SPEC) --all-claims
	@set -e; \
	base=$$(tr -d '[:space:]' < $(RATCHET_BASELINE)); \
	case "$$base" in ''|*[!0-9]*) echo "raki-gate: $(RATCHET_BASELINE) does not hold an integer" >&2; exit 1 ;; esac; \
	json=$$($(RELEASE_BIN) invariant list --status implemented --store $(STORE) --format json); \
	count=$$(printf '%s\n' "$$json" | sed -n 's/.*"summary":{[^}]*"invariants":\([0-9][0-9]*\).*/\1/p'); \
	case "$$count" in ''|*[!0-9]*) echo "raki-gate: no summary.invariants count in the JSON of invariant list" >&2; exit 1 ;; esac; \
	if [ "$$count" -lt "$$base" ]; then \
	  echo "raki-gate: ratchet: $$count implemented invariants in $(STORE), baseline $$base ($(RATCHET_BASELINE))" >&2; \
	  exit 1; \
	fi; \
	echo "raki-gate: ratchet ok: $$count implemented invariants, baseline $$base"

# The full local verification, in order; it stops at the first failure.
# 1. `make ci`. 2. `make raki-gate`. 3. The strict closure of raki-gate again
# with --require-test: every claim of $(SPEC) also has a test span.
# 4. `raki conflicts` on $(SPEC). 5. `sh tools/unclaimed-check.sh`: every
# unclaimed public item is on the approved allow-list and no entry is stale.
# 6. The self-tests of scripts/public-check.sh and scripts/raki-checkout.sh,
# passed over where those files do not exist (an export has no scripts/).
# 7. `sh tools/export-public-selftest.sh`: the public export of HEAD builds in
# a temporary directory, passes the leak guard and its own `make verify`, and
# the guard fails on a planted home path and a planted private name. Inside
# an export, or a clone of one (no .git, or no tools/export-denylist.txt), this
# step prints that it is skipped.
verify:
	$(MAKE) ci
	$(MAKE) doc-lint
	$(MAKE) raki-gate
	$(RELEASE_BIN) check --coverage --strict --store $(STORE) --spec $(SPEC) --all-claims --require-test
	$(RELEASE_BIN) conflicts $(SPEC)
	sh tools/unclaimed-check.sh
	@[ ! -f scripts/public-check.sh ] || bash scripts/public-check-selftest.sh scripts/public-check.sh
	@[ ! -f scripts/raki-checkout.sh ] || bash scripts/raki-checkout-selftest.sh scripts/raki-checkout.sh
	sh tools/export-public-selftest.sh

# Build the public export (tools/export-public.sh): `git archive` of COMMIT
# with the paths of tools/export-include.txt into the empty directory TARGET,
# then the leak guard, then `make verify` there. NAMES is the
# private-names file, kept outside the repository; without NAMES the tool
# uses PUBLISH_GUARD_NAMES, then $HOME/.config/publish-guard/names.txt. A
# missing, unreadable or empty names file fails the export with exit 2.
# Nothing is pushed.
# TARGET is also the platform triple of `make install-bin`, which has a
# default, so it counts here only when given on the command line.
export-public:
	@sh tools/export-public.sh "$(COMMIT)" "$(if $(filter command line,$(origin TARGET)),$(TARGET))" $(if $(NAMES),"$(NAMES)")

# Build the code of this checkout, on whatever branch, and install it under
# PREFIX (the binary is $(PREFIX)/bin/raki). Nothing is downloaded.
install:
	$(CARGO) install --path crates/$(CLI_CRATE) --locked --force --root $(call sq,$(PREFIX))

# Alias of `install`, kept for callers of the old name (`make update`).
install-source: install

# Download a release binary instead of building. Nothing calls this target.
install-bin:
	@if [ "$(TARGET)" = "unsupported" ]; then \
	  echo "Unsupported platform: $$(uname -s)-$$(uname -m)"; \
	  exit 1; \
	fi
	@rm -rf "$(DOWNLOAD_DIR)"
	@mkdir -p "$(DOWNLOAD_DIR)" $(call sq,$(BIN_DIR))
	@if [ "$(RELEASE)" = "latest" ]; then \
	  $(GH) release download --repo "$(GH_REPO)" --pattern "$(ARCHIVE)" --dir "$(DOWNLOAD_DIR)" || exit 1; \
	else \
	  $(GH) release download "$(RELEASE)" --repo "$(GH_REPO)" --pattern "$(ARCHIVE)" --dir "$(DOWNLOAD_DIR)" || exit 1; \
	fi
	tar -xzf "$(DOWNLOAD_DIR)/$(ARCHIVE)" -C "$(DOWNLOAD_DIR)"
	install -m 0755 "$(DOWNLOAD_DIR)/$(BIN_NAME)" $(call sq,$(BIN_DIR)/$(BIN_NAME))
	@printf 'Installed %s to %s\n' $(BIN_NAME) $(call sq,$(BIN_DIR))

# Uninstall from the root `make install` installs into: PREFIX, not the root
# cargo would pick from CARGO_INSTALL_ROOT or CARGO_HOME.
uninstall:
	-$(CARGO) uninstall $(CLI_CRATE) --root $(call sq,$(PREFIX))
	-rm -f $(call sq,$(BIN_DIR)/$(BIN_NAME))

update:
	@if [ -n "$$($(GIT) status --porcelain)" ]; then \
		echo "error: working tree is dirty; commit or stash before 'make update'" >&2; \
		exit 1; \
	fi
	$(GIT) pull --ff-only $(GIT_REMOTE) $(GIT_BRANCH)
	$(MAKE) install-source
	@echo "raki updated to $$($(GIT) rev-parse --short HEAD)"

clean:
	$(CARGO) clean

# Fast loop: nextest only, no doctests.
test-fast:
	$(CARGO) nextest run --workspace --locked

# Auto-fix style locally so lints get corrected, not left to block `make lint`.
lint-fix:
	$(CARGO) clippy --fix --all-targets --locked --allow-dirty --allow-staged $(CARGO_FEAT_ARGS)
	$(CARGO) fmt

# sccache needs no repo config: the Makefile picks it up automatically when it
# is on PATH (RUSTC_WRAPPER above). This target only checks the tools.
dev-setup:
	@command -v sccache >/dev/null 2>&1 && echo "[dev-setup] sccache found; make uses it automatically." || echo "[dev-setup] optional: install sccache (pacman -S sccache / brew install sccache); make picks it up automatically."
	@command -v cargo-nextest >/dev/null 2>&1 || echo "[dev-setup] tip: cargo install cargo-nextest (or brew) for make test/test-fast."

print-build-env:
	@echo "CARGO_BUILD_JOBS=$(CARGO_BUILD_JOBS)"
	@echo "RUSTC_WRAPPER=$(if $(RUSTC_WRAPPER),$(RUSTC_WRAPPER),none)"

ci: fmt-check clippy test plugin-test
