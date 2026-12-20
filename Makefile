# Needs uv (https://docs.astral.sh/uv) for ast-grep and ruff, which it downloads by itself.
AST_GREP = uvx --from ast-grep-cli@0.51.4 ast-grep

.PHONY: help fix lint test

help: ## This list
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F ':.*## ' '{printf "  make %-6s %s\n", $$1, $$2}'

fix: ## Rewrite the code in the project's style: Yoda conditions, clippy, formatting
	$(AST_GREP) scan --update-all
	cargo clippy --fix --allow-dirty --allow-staged --all-targets --all-features
	cargo fmt
	cargo fmt --manifest-path template/Cargo.toml
	uvx ruff format .

lint: ## Check the style, without changing anything
	$(AST_GREP) scan
	cargo fmt --check
	cargo fmt --check --manifest-path template/Cargo.toml
	cargo clippy --all-targets --all-features -- -D warnings
	uvx ruff check .
	uvx ruff format --check .

test: ## Tests that need no server
	cargo test
