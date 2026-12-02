.DEFAULT_GOAL := help

.PHONY: help
help:  ## show this help
	@printf "Usage:\n\tmake [target]\n\nTargets:\n"
	@grep -h "##" $(MAKEFILE_LIST) | sed -E -n 's/^([^:[:space:]]+):[^#]+## (.*)/\t\1:- \2/p' | column -t -s ':'

DEBUG_BIN := target/debug/tdz

.PHONY: build
build: target/debug/tdz ## build tdz binary

$(DEBUG_BIN): $(shell find src -name '*.rs')
	cargo build

.PHONY: test
test: ## run tests
	cargo test

.PHONY: bench
bench: ## run parser benchmarks
	cargo bench --features testutils

ARGS ?= --help

.PHONY: debug
debug: $(DEBUG_BIN) ## run binary in gdb
	rust-gdb --args $(DEBUG_BIN) $(ARGS)

.PHONY: flamegraph
flamegraph: ## profile todo parsing and generate flamegraph
	CARGO_PROFILE_RELEASE_DEBUG=true cargo flamegraph --example profile_parser --features testutils
