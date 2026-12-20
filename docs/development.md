# Development

```bash
cargo test                                  # unit tests, and the consumer in memory
docker compose up -d
cargo test --all-features -- --ignored      # against real PostgreSQL, MariaDB, RabbitMQ and Redis
tests/interop/laravel.sh                    # with a real Laravel 13 on the other side
```

The source follows the same split: `src/symfony/` and `src/laravel/` read and write each
framework's format; everything else (consumer, retries, errors, `Sender`, testing) is shared.

`make fix` puts the code in the project's style, as php-cs-fixer does for PHP; `make lint` only checks it.
Conditions are in Yoda style, the constant first: `if 0 == count`. The rule is in `lint/`.

CI runs, and fails on any warning:

| Tool                     | Checks                                          |
|--------------------------|-------------------------------------------------|
| `cargo fmt`              | Rust formatting                                 |
| `cargo clippy` pedantic  | Rust lints, for every feature combination       |
| `ast-grep`               | Yoda style                                      |
| `cargo doc`              | Broken doc links                                |
| `cargo deny`             | Vulnerable crates, licenses, duplicate versions |
| MSRV build (1.88)        | The minimum Rust version still compiles         |
| `ruff`                   | Python lint and format (`docs/` generator)      |
| `actionlint`             | GitHub workflows                                |
