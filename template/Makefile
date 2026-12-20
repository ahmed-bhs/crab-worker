# The worker reads Symfony's own .env: put this folder at the root of the Symfony project.
-include ../.env ../.env.local
export

.PHONY: help run test test-db lint stats peek symfony-stats symfony-failed

help: ## This list
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F ':.*## ' '{printf "  make %-16s %s\n", $$1, $$2}'

run: ## Start the worker (Ctrl+C stops it cleanly)
	cargo run --release

test: ## Handler tests, no broker or database needed
	cargo test

test-db: ## Also the handlers that use the database (DATABASE_URL)
	cargo test -- --include-ignored

lint: ## Format check and clippy
	cargo fmt --check
	cargo clippy --all-targets -- -D warnings

stats: ## Messages ready, delayed and in progress on the Rust transport
	crab-worker stats

peek: ## The next 10 messages, without consuming them
	crab-worker peek 10

symfony-stats: ## The same counts, seen by Symfony
	cd .. && bin/console messenger:stats

symfony-failed: ## Messages in Symfony's failure transport
	cd .. && bin/console messenger:failed:show
