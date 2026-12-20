"""CPU and memory of one worker on a small VM, PHP then Rust, under the same steady load.

    docker compose up -d rabbitmq
    docker build -t crab-worker-bench-php bench/php
    docker build -t crab-worker-bench-rust -f bench/rust/Dockerfile .
    python3 bench/vm.py && python3 docs/gen_benchmarks.py

Each worker runs alone in a container limited to the VM's size; the broker runs outside of it. Figures
come from the container's cgroup (v2), so memory shared between PHP processes counts once, and
memory is what `docker stats` shows: current usage without the inactive file cache.
"""

import argparse
import json
import subprocess
import time
from pathlib import Path

ROOT = Path(__file__).parent.parent
PERIOD = 0.5
BOOT = 10  # seconds left out of the CPU average: PHP starts its processes when the load comes
BROKERS = ["-e", "REDIS_URL=redis://redis:6379", "-e", "AMQP_URI=amqp://guest:guest@rabbitmq:5672/%2f"]


def run(*command):
    return subprocess.run(command, cwd=ROOT, check=True, capture_output=True, text=True).stdout.strip()


def counters(cgroup):
    """CPU seconds used so far, and memory in use, in MB."""
    cpu = dict(line.split() for line in (cgroup / "cpu.stat").read_text().splitlines())
    memory = dict(line.split() for line in (cgroup / "memory.stat").read_text().splitlines())
    used = int((cgroup / "memory.current").read_text()) - int(memory["inactive_file"])
    return int(cpu["usage_usec"]) / 1e6, used / 2**20


def measure(name, image, command, network, args):
    rust = [
        "docker",
        "run",
        "--rm",
        "--network",
        network,
        *BROKERS,
        "crab-worker-bench-rust",
    ]
    run(*rust, "fill", args.transport, "0")
    container = run(
        "docker", "run", "-d", "--network", network, f"--cpus={args.cpus}", f"--memory={args.memory}g",
        f"--memory-swap={args.memory}g", "-e", f"WAIT_MS={args.wait}", *BROKERS,
        image, *command,
    )  # fmt: skip
    samples = []
    try:
        cgroup = next(Path("/sys/fs/cgroup").rglob(f"docker-{container}.scope"))
        start = last = time.monotonic()
        cpu_before, _ = counters(cgroup)
        feeder = None
        while True:
            time.sleep(PERIOD)
            now = time.monotonic()
            if feeder is None and now - start >= args.warmup:
                feeder = subprocess.Popen([*rust, "feed", args.transport, str(args.messages), str(args.rate)])
            try:
                cpu, memory = counters(cgroup)
            except OSError:
                break  # every message handled: the container is gone
            samples.append(
                {
                    "t": round(now - start, 2),
                    "cpu": round(100 * (cpu - cpu_before) / (now - last) / args.cpus, 2),
                    "mb": round(memory, 1),
                }
            )
            cpu_before, last = cpu, now
            if now - start > args.timeout:
                raise SystemExit(f"{name} did not handle {args.messages} messages in {args.timeout} s")
        if feeder is None or feeder.wait() != 0:
            raise SystemExit(f"{name} stopped before the load:\n{run('docker', 'logs', container)}")
        code = run("docker", "inspect", "-f", "{{.State.ExitCode}} {{.State.OOMKilled}}", container)
        if code != "0 false":
            raise SystemExit(f"{name} failed ({code}):\n{run('docker', 'logs', container)}")
    finally:
        run("docker", "rm", "-f", container)
    load = [s for s in samples if args.warmup + BOOT <= s["t"] <= args.warmup + args.messages / args.rate]
    return {
        "name": name,
        "cpu_average": round(sum(s["cpu"] for s in load) / len(load), 2),
        "memory_peak": max(s["mb"] for s in samples),
        "seconds": samples[-1]["t"],
        "samples": samples,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--transport", choices=["amqp", "redis"], default="amqp")
    parser.add_argument("--cpus", type=int, default=2)
    parser.add_argument("--memory", type=int, default=4, help="GB")
    parser.add_argument("--rate", type=int, default=100, help="messages per second")
    parser.add_argument("--messages", type=int, default=6000)
    parser.add_argument("--wait", type=int, default=300, help="what the handler waits, in ms")
    parser.add_argument("--concurrency", type=int, default=64)
    parser.add_argument("--warmup", type=int, default=10, help="idle seconds before the load")
    parser.add_argument("--timeout", type=int, default=400)
    args = parser.parse_args()

    service = {"amqp": "rabbitmq", "redis": "redis"}[args.transport]
    broker = run("docker", "compose", "ps", "-q", service)
    networks = run(
        "docker", "inspect", "-f", "{{range $name, $_ := .NetworkSettings.Networks}}{{$name}} {{end}}", broker
    )
    network = networks.split()[0]
    php = ["php", "bin/console", "messenger:consume", args.transport, f"--limit={args.messages}"]
    php.append(f"--concurrency={args.concurrency}")
    rust = ["consume", args.transport, str(args.messages), str(args.concurrency), str(args.wait)]

    results = [
        measure("PHP", "crab-worker-bench-php", php, network, args),
        measure("Rust", "crab-worker-bench-rust", rust, network, args),
    ]
    (ROOT / "bench" / "vm.json").write_text(json.dumps({"setup": vars(args), "workers": results}) + "\n")
    for result in results:
        print(
            f"{result['name']:<5} CPU {result['cpu_average']:>6} % of the VM   peak memory "
            f"{result['memory_peak']:>7} MB   done after {result['seconds']} s"
        )


if __name__ == "__main__":
    main()
