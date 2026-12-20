# examples/bench.rs in a container, to run it under the same limits as PHP: bench/vm.py.
FROM rust:1-slim-trixie AS build
RUN apt-get update && apt-get install -y --no-install-recommends build-essential cmake pkg-config
WORKDIR /src
COPY . .
RUN cargo build --release --example bench

FROM debian:trixie-slim
COPY --from=build /src/target/release/examples/bench /usr/local/bin/bench
ENTRYPOINT ["bench"]
