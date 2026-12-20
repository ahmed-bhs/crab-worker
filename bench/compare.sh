#!/bin/sh
# Same messages, same handler, consumed by Symfony's messenger:consume and by crab-worker.
#
#   docker compose up -d && docker compose --profile bench build php
#   cargo build --release --example bench
#   bench/compare.sh
#
# Prints: transport, worker, concurrency, handler wait, messages, seconds, msg/s, peak memory (MB).
set -eu
export LC_ALL=C
cd "$(dirname "$0")/.."
bench=target/release/examples/bench

row() { awk -v t="$1" -v w="$2" -v c="$3" -v ms="$4" -v n="$5" -v s="$6" -v mb="$7" \
  'BEGIN { printf "%-6s %-15s %4s %6s ms %7s %8.2f s %9.0f msg/s %6s MB\n", t, w, c, ms, n, s, n / s, mb }'; }

php() { # transport messages concurrency wait
  $bench fill "$1" "$2" > /dev/null
  set -- "$@" $(docker compose run --rm --no-deps -e WAIT_MS="$4" php \
    measure php bin/console messenger:consume "$1" --limit="$2" --concurrency="$3" 2> /dev/null | tail -1)
  row "$1" "Symfony 8.2" "$3" "$4" "$2" "$5" "$6"
}

rust() { # transport messages concurrency wait
  $bench fill "$1" "$2" > /dev/null
  set -- "$@" $( { /usr/bin/time -f "%e %M" $bench consume "$1" "$2" "$3" "$4" > /dev/null; } 2>&1 | tail -1)
  row "$1" "crab-worker" "$3" "$4" "$2" "$5" "$(( $6 / 1024 ))"
}

for transport in redis amqp; do
  # The handler does nothing: the cost of the worker itself.
  php  "$transport" 20000 1  0
  rust "$transport" 20000 1  0
  php  "$transport" 20000 64 0
  rust "$transport" 20000 64 0
  # The handler waits 20 ms, like an API call.
  php  "$transport" 2000 1  20
  php  "$transport" 2000 64 20
  rust "$transport" 2000 64 20
done
