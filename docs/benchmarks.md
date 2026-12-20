# Benchmarks

<img src="benchmarks.svg" alt="Throughput and peak memory, PHP against crab-worker, at concurrency 64" width="100%">

Same messages, same handler, one worker each, on a 16-core laptop with the brokers from
`docker-compose.yml`. Symfony 8.2 runs `messenger:consume` with opcache, in prod mode; its
`--concurrency` starts one PHP process per slot. Memory is the peak of all the worker's processes.

**The handler waits 20 ms, like an API call** (2,000 messages):

| Transport | Worker                     | Time   | Throughput  | Memory   |
|-----------|----------------------------|-------:|------------:|---------:|
| Redis     | Symfony, 1 process         | 44.4 s |    45 msg/s |    39 MB |
| Redis     | Symfony, `--concurrency=64`|  6.9 s |   291 msg/s | 2,285 MB |
| Redis     | crab-worker, 64         |  0.8 s | 2,439 msg/s |     6 MB |
| RabbitMQ  | Symfony, 1 process         | 43.0 s |    46 msg/s |    39 MB |
| RabbitMQ  | Symfony, `--concurrency=64`|  7.2 s |   278 msg/s | 2,286 MB |
| RabbitMQ  | crab-worker, 64         |  0.7 s | 2,703 msg/s |    17 MB |

**The handler does nothing**, which measures the worker itself (20,000 messages):

| Transport | Worker                     | Throughput   | Memory   |
|-----------|----------------------------|-------------:|---------:|
| Redis     | Symfony, 1 process         |  1,076 msg/s |    39 MB |
| Redis     | crab-worker, 1          |  1,235 msg/s |     5 MB |
| Redis     | Symfony, `--concurrency=64`|    870 msg/s | 2,283 MB |
| Redis     | crab-worker, 64         | 12,500 msg/s |     6 MB |
| RabbitMQ  | Symfony, 1 process         |  1,243 msg/s |    39 MB |
| RabbitMQ  | crab-worker, 1          |  1,890 msg/s |    16 MB |
| RabbitMQ  | Symfony, `--concurrency=64`|    747 msg/s | 2,285 MB |
| RabbitMQ  | crab-worker, 64         | 45,455 msg/s |    17 MB |

One message at a time, both wait on the broker's round trip and run close. The gap opens with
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
