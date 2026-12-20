#!/usr/bin/env bash
# Laravel and crab-worker on the same queues, for real: Laravel dispatches, Rust handles;
# Rust fails a job, Laravel lists it; Rust sends, Laravel handles. On Redis and the database.
#
#   docker compose up -d postgres redis && tests/interop/laravel.sh
set -euo pipefail
cd "$(dirname "$0")/../.."

image=crab-worker-interop-laravel
docker build -q -t "$image" tests/interop/laravel >/dev/null
cargo build -q --example laravel --bin crab-worker

redis_container=$(docker compose ps -q redis)
network=$(docker inspect -f '{{range $name, $_ := .NetworkSettings.Networks}}{{$name}}{{end}}' "$redis_container")

# Laravel's .env, as seen from its container and from this machine.
shared=(APP_NAME=Laravel DB_CONNECTION=pgsql DB_PORT=5432 DB_DATABASE=laravel DB_USERNAME=postgres
        DB_PASSWORD=postgres REDIS_PORT=6379 REDIS_PASSWORD=null)
artisan() {
    local env=()
    for variable in "${shared[@]}" DB_HOST=postgres REDIS_HOST=redis LOG_CHANNEL=stderr "QUEUE_CONNECTION=$driver"; do
        env+=(-e "$variable")
    done
    docker run --rm --network "$network" "${env[@]}" "$image" php artisan "$@"
}
rust() {
    env "${shared[@]}" DB_HOST=127.0.0.1 REDIS_HOST=127.0.0.1 "QUEUE_CONNECTION=$driver" "$@"
}
fail() { echo "FAIL: $*" >&2; exit 1; }

until docker compose exec -T postgres pg_isready -qU postgres; do sleep 1; done
docker compose exec -T -e PGOPTIONS='-c client_min_messages=warning' postgres psql -qU postgres -c 'DROP DATABASE IF EXISTS laravel' -c 'CREATE DATABASE laravel'
driver=database artisan migrate --force --no-interaction >/dev/null

for driver in redis database; do
    echo "== $driver"
    artisan queue:clear "$driver" --queue=rust --force >/dev/null

    rust CRAB_WORKER_DSN='laravel://?queue=rust' target/debug/crab-worker check || fail "check finds a problem in a working set-up"

    # 1. Laravel dispatches; Rust handles 1 and 2, and fails 13 for good.
    artisan crab:dispatch 1 2 13
    output=$(rust CRAB_WORKER_DSN='laravel://?queue=rust' STOP_AFTER=3 target/debug/examples/laravel 2>&1)
    echo "$output" | grep -q 'invoice for order 1 to ada@example.com: 2xA1 1xB2 = 39.00 EUR (High, due 2026-12-31T10:00:00.000000Z' \
        || fail "Rust did not decode the job: $output"
    echo "$output" | grep -q 'invoice for order 2' || fail "order 2 not handled: $output"
    echo "Rust handled Laravel's jobs"

    # 2. The failed one is in Laravel's failed_jobs.
    failed=$(artisan queue:failed)
    echo "$failed" | grep -q 'SendInvoice' || fail "queue:failed does not list the job: $failed"
    artisan queue:flush >/dev/null
    echo "Laravel lists the job Rust failed"

    # 3. Rust sends; Laravel's worker handles it.
    rust target/debug/crab-worker --dsn 'laravel://?queue=rust' send 'App\Jobs\Ping' '{"id":7,"from":"Rust","tags":["a","b"]}'
    handled=$(artisan queue:work "$driver" --queue=rust --once --stop-when-empty 2>&1)
    echo "$handled" | grep -q 'PHP handled Ping 7 from Rust' || fail "Laravel did not handle the job: $handled"
    echo "Laravel handled the job Rust sent"
done
echo "OK"
