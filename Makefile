.DEFAULT_GOAL := help
.PHONY: help setup check conventions private-check test-plugin fmt fmt-check lint test build test-macos bash bindings app app-signed release test-shell snapshots eval

help: ## Show the available targets
	@awk 'BEGIN {FS = ":.*?## "; printf "Usage: make <target>\n\nTargets:\n"} \
	/^[a-zA-Z_-]+:.*?## / {printf "  %-12s %s\n", $$1, $$2}' $(MAKEFILE_LIST)

setup: ## Copy the repository's git hooks into this clone (once per clone, and when they change)
	scripts/hooks.sh install

check: conventions private-check test-plugin fmt-check lint test ## Run every check that Linux CI runs, cheapest first
	@scripts/hooks.sh check

conventions: ## Check rule files, crate rules, the test layout, emoji and plan identifiers
	scripts/check-conventions.sh

# This repository is public, so nothing private may be committed (AGENTS.md §9).
private-check: ## Check for private addresses and paths, broken links and the changelog's shape, in every commit not yet on main too
	scripts/check-private.sh
	@if git rev-parse --quiet --verify 'origin/main^{commit}' >/dev/null; then \
	  echo scripts/check-private.sh --history origin/main $(HISTORY_HEAD); \
	  scripts/check-private.sh --history origin/main $(HISTORY_HEAD); fi

# The Stream Deck plugin is plain JavaScript that Stream Deck's Node.js 24 runs (decision 0026), so
# its tests run under Node.js 24 with Node's own test runner and no package.
test-plugin: ## Run the Stream Deck plugin's tests under Node.js 24
	@major=$$(node -p 'process.versions.node.split(".")[0]' 2>/dev/null || echo none); \
	if [ "$$major" != 24 ]; then echo "make test-plugin needs Node.js 24 (found: $$major)" >&2; exit 1; fi
	cd plugins/stream-deck && node --test 'test/*.test.mjs'

fmt: ## Format the Rust workspace in place
	cargo fmt --all

fmt-check: ## Check the Rust workspace's formatting without changing files
	cargo fmt --all --check

# --locked turns a stale Cargo.lock into an error instead of a silent rewrite.
lint: ## Run clippy on every target, with warnings denied
	cargo clippy --workspace --all-targets --locked -- -D warnings

test: ## Run the workspace tests
	cargo test --workspace --locked

build: ## Build the workspace
	cargo build --workspace --locked

# The macos:: filter selects the ignored tests in macos modules, which leaves quarantined tests
# out. --tests keeps doctests out: with --ignored, cargo would also compile and run doctests marked
# `ignore`.
test-macos: ## Run the ignored tests in macos modules (macOS only)
	@if [ "$$(uname -s)" != Darwin ]; then echo "make test-macos runs only on macOS" >&2; exit 1; fi
	cargo test --workspace --locked --tests -- --ignored macos::

# The macOS shell (decision 0007). The bindings are generated from the app crate on every build
# and never committed; the bundle is assembled by xcodebuild around the Rust executables; signing
# is a separate, bounded step with the owner's identity, because CI never holds it.
MACOS_ONLY = if [ "$$(uname -s)" != Darwin ]; then echo "$@ runs only on macOS" >&2; exit 1; fi
XCODEBUILD = xcodebuild -quiet -derivedDataPath "$(CURDIR)/apps/macos/build/DerivedData"

# The bundled Bash (decision 0006): the pinned release built from source into target/bash/dist,
# with its license and corresponding source beside it. It downloads the sources once, so it never
# runs in `make check` or CI; `make app` copies the result into the bundle when it is there.
bash: ## Build the pinned Bash with its license and source into target/bash/dist (macOS only)
	@$(MACOS_ONLY)
	scripts/build-bash.sh

bindings: ## Generate the shell's Swift bindings and XCFramework from the app crate (macOS only)
	@$(MACOS_ONLY)
	scripts/macos-bindings.sh

app: bindings ## Build apps/macos/build/Overcoil.app around the Rust executables, unsigned (macOS only)
	cargo build --workspace --locked
	scripts/pack-stream-deck.sh
	$(XCODEBUILD) -project apps/macos/Overcoil.xcodeproj -scheme Overcoil -configuration Debug \
		CONFIGURATION_BUILD_DIR="$(CURDIR)/apps/macos/build" build
	scripts/forget-builds.sh "$(CURDIR)/apps/macos/build/Overcoil.app"
	@echo "built apps/macos/build/Overcoil.app"

app-signed: app ## Build Overcoil.app and sign it with OC_SIGN_IDENTITY (macOS only)
	scripts/sign-app.sh apps/macos/build/Overcoil.app

# The release a person installs (ARCHITECTURE.md sections 2.3 and 2.4): release executables, the pinned
# Bash, every executable signed with OC_SIGN_IDENTITY and a secure timestamp and checked against
# scripts/signing-team, notarized under the profile OC_NOTARY_PROFILE names and stapled (decision
# 0047), packaged with the install and uninstall scripts in dist/Overcoil-<commit>/ beside
# dist/Overcoil-<version>.zip and its SHA-256. NOTARIZE=no builds it without notarizing, with
# either certificate. It needs `make bash` first and never installs anything.
release: ## Build, sign, notarize and package the release in dist/ with OC_SIGN_IDENTITY and OC_NOTARY_PROFILE, or NOTARIZE=no (macOS only)
	@$(MACOS_ONLY)
	scripts/build-release.sh $(if $(filter no,$(NOTARIZE)),--no-notarize)

test-shell: bindings ## Run the shell package's tests; nothing appears on screen (macOS only)
	cd apps/macos/OvercoilShell && $(XCODEBUILD) -scheme OvercoilShell -destination platform=macOS test \
		-skip-testing:OvercoilShellSnapshots

# Every surface of the engine app drawn offscreen to apps/macos/build/snapshots/ for review. The
# app crate's tests record each surface's state from the core over its fake runtime into
# target/tmp/screen-states; the snapshot target draws them with no window and lists the images in
# index.json. It makes images rather than checking behavior, so neither `make check` nor CI runs it.
snapshots: bindings ## Draw every engine surface offscreen to apps/macos/build/snapshots/ (macOS only)
	rm -rf target/tmp/screen-states
	cargo test -p overcoil-app --locked --tests
	cd apps/macos/OvercoilShell && $(XCODEBUILD) -scheme OvercoilShell -destination platform=macOS test \
		-only-testing:OvercoilShellSnapshots
	@echo "drew the surfaces into apps/macos/build/snapshots (index.json lists them)"

# The authoring evaluation against a real agent (spec/testing/authoring-eval.md). It starts the
# agent command the person names, which may call a model, so nothing in `make check` or CI runs
# it. The agent command is taken unexpanded and single-quoted, so its `$` and quotes reach the
# shell as written; the other variables reach the recipe through the environment.
export EVAL_CLIENT EVAL_ROOT EVAL_OUT EVAL_TRIALS EVAL_LABEL EVAL_MODEL EVAL_TASKS EVAL_TIME_LIMIT
eval: ## Run the authoring evaluation against an agent (EVAL_AGENT_COMMAND, EVAL_CLIENT, EVAL_ROOT)
	@agent='$(subst ','\'',$(value EVAL_AGENT_COMMAND))'; \
	if [ -z "$$agent" ] || [ -z "$$EVAL_CLIENT" ] || [ -z "$$EVAL_ROOT" ]; then \
		echo "make eval needs EVAL_AGENT_COMMAND, EVAL_CLIENT and EVAL_ROOT (spec/testing/authoring-eval.md)" >&2; \
		exit 1; \
	fi; \
	set -- live --agent-command "$$agent" --client "$$EVAL_CLIENT" --root "$$EVAL_ROOT" \
		--out "$${EVAL_OUT:-target/eval}"; \
	if [ -n "$$EVAL_TRIALS" ]; then set -- "$$@" --trials "$$EVAL_TRIALS"; fi; \
	if [ -n "$$EVAL_LABEL" ]; then set -- "$$@" --label "$$EVAL_LABEL"; fi; \
	if [ -n "$$EVAL_MODEL" ]; then set -- "$$@" --model "$$EVAL_MODEL"; fi; \
	if [ -n "$$EVAL_TIME_LIMIT" ]; then set -- "$$@" --time-limit "$$EVAL_TIME_LIMIT"; fi; \
	for task in $$EVAL_TASKS; do set -- "$$@" --task "$$task"; done; \
	cargo run --quiet --locked -p overcoil-cli --bin overcoil-eval -- "$$@"
