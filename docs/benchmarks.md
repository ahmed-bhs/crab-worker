# Benchmarks

<img src="benchmarks.svg" alt="On RabbitMQ, PHP against crab-worker: speed, then CPU and memory on a small VM" width="100%">

Same messages, same handler, one worker each, on a 16-core laptop with the brokers from
`docker-compose.yml`. Symfony 8.2 runs `messenger:consume` with opcache, in prod mode; its
`--concurrency` starts one PHP process per slot. Times include the worker's start-up, which weighs
more on PHP in short runs: it boots a kernel per process.

Memory is the peak of the worker alone, not of Redis or RabbitMQ. For PHP it is the container's
(cgroup), so memory its processes share counts once; for crab-worker, the process's peak RSS.

**The handler waits 20 ms, like an API call** (2,000 messages):

| Transport | Worker                      | Time   | Throughput  | Memory   |
|-----------|-----------------------------|-------:|------------:|---------:|
| Redis     | Symfony, 1 process          | 43.5 s |    46 msg/s |    24 MB |
| Redis     | Symfony, `--concurrency=64` |  5.0 s |   402 msg/s | 1,086 MB |
| Redis     | crab-worker, 64             |  0.8 s | 2,632 msg/s |     6 MB |
| RabbitMQ  | Symfony, 1 process          | 42.6 s |    47 msg/s |    24 MB |
| RabbitMQ  | Symfony, `--concurrency=64` |  5.3 s |   381 msg/s | 1,087 MB |
| RabbitMQ  | crab-worker, 64             |  0.7 s | 2,740 msg/s |    16 MB |

**The handler does nothing**, which measures the worker itself (20,000 messages):

| Transport | Worker                      | Throughput   | Memory   |
|-----------|-----------------------------|-------------:|---------:|
| Redis     | Symfony, 1 process          |  3,079 msg/s |    24 MB |
| Redis     | crab-worker, 1              |  5,510 msg/s |     6 MB |
| Redis     | Symfony, `--concurrency=64` |  1,523 msg/s | 1,084 MB |
| Redis     | crab-worker, 64             | 25,000 msg/s |     7 MB |
| RabbitMQ  | Symfony, 1 process          |  2,435 msg/s |    24 MB |
| RabbitMQ  | crab-worker, 1              |  8,889 msg/s |    16 MB |
| RabbitMQ  | Symfony, `--concurrency=64` |  1,225 msg/s | 1,086 MB |
| RabbitMQ  | crab-worker, 64             | 62,500 msg/s |    17 MB |

One message at a time, a single PHP process is light and often enough. The gap opens with
concurrency: Symfony pays a process per slot, crab-worker a few kilobytes per task.

Compare on your machine:

```bash
docker compose up -d && docker compose --profile bench build php
cargo build --release --example bench
bench/compare.sh
```

PostgreSQL alone, for crab-worker: about 350 msg/s at concurrency 1 and 2,200 msg/s at 64.

crab-worker alone, any transport:

```bash
docker compose up -d
cargo run --release --example bench -- redis 20000 64        # transport, messages, concurrency
cargo run --release --example bench -- postgres 20000 64 300  # ...and a 300 ms handler
```

The bench fills the transport, then times one worker until every message is handled and
acknowledged.

## On a small VM

<img src="vm.svg" alt="CPU and memory over time on a simulated VM, PHP against crab-worker" width="100%">

Both workers get the same steady load from RabbitMQ, 100 messages per second for 40 seconds, each
waiting 300 ms on an API. The peak at the start is PHP booting its 64 processes; the CPU average
leaves it out. The VM is simulated: a container limited to 2 vCPUs and 4 GB, with the broker outside
of it. The laptop ran on battery, its CPU slowed down: read the CPU figures against each other.

| Broker   | Worker                      | CPU, average | Memory, peak |
|----------|-----------------------------|-------------:|-------------:|
| RabbitMQ | Symfony, `--concurrency=64` |         21 % |     1,093 MB |
| RabbitMQ | crab-worker, 64             |          4 % |        12 MB |
| Redis    | Symfony, `--concurrency=64` |         16 % |     1,118 MB |
| Redis    | crab-worker, 64             |          3 % |         4 MB |

The Redis rows come from another run, of a minute: compare the two workers on one broker, not the
brokers.

To measure on your own server, with Docker (Linux, cgroup v2):

```bash
docker compose up -d rabbitmq
docker build -t crab-worker-bench-php bench/php
docker build -t crab-worker-bench-rust -f bench/rust/Dockerfile .
python3 bench/vm.py --cpus 2 --memory 4     # also --transport, --rate, --wait, --concurrency
python3 docs/gen_vm.py                      # redraws docs/vm.svg
```
