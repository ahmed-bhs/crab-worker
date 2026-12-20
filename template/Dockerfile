# The worker alone, without Rust or PHP: docker build -t my-worker worker/
FROM rust:1-slim-bookworm AS build
WORKDIR /worker
COPY . .
# The versions of Cargo.lock, or an error if it is out of date.
RUN cargo build --release --locked

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=build /worker/target/release/worker /usr/local/bin/worker
USER nobody
# The exec form: the worker itself receives SIGTERM, not a shell.
ENTRYPOINT ["/usr/local/bin/worker"]
