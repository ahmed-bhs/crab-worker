# Put this folder at the root of the Symfony or Laravel project: the worker and crab-worker
# read its .env files themselves. The include is for the tests (DATABASE_URL).
export CRAB_WORKER_APP_DIR ?= ..
-include ../.env ../.env.local
export

.PHONY: help run check test test-db lint stats peek fixtures symfony-stats symfony-failed

help: ## This list
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F ':.*## ' '{printf "  make %-16s %s\n", $$1, $$2}'

run: ## Start the worker (Ctrl+C stops it cleanly)
	cargo run --release

check: ## Check the configuration: queue, serializer, database...
	crab-worker check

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

fixtures: ## Save the next messages as test fixtures: tests/contract.rs checks them
	crab-worker peek 20 --save tests/fixtures

symfony-stats: ## The same counts, seen by Symfony
	cd .. && bin/console messenger:stats

symfony-failed: ## Messages in Symfony's failure transport
	cd .. && bin/console messenger:failed:show
