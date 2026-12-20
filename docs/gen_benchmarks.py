"""Draws docs/benchmarks.svg, the README's benchmark: python3 docs/gen_benchmarks.py.

Symfony's worker against crab-worker, both on RabbitMQ, in two graphs: speed, then the share of a
small VM that each takes, CPU and memory on one scale (bench/vm.json, from bench/vm.py). Every bar
carries its value, so colour is never alone; light and dark follow the reader's theme.
"""

import json
from pathlib import Path

DOCS = Path(__file__).parent
# RabbitMQ, 2,000 messages waiting 20 ms, concurrency 64 (docs/benchmarks.md): PHP, then Rust.
SPEED = (381, 2740)
SERIES = [("PHP", "Symfony, 64 processes"), ("Rust", "crab-worker, 64 tasks")]

WIDTH, HEIGHT = 960, 330
PANEL_WIDTH = WIDTH / 2
PAD = 24
TOP = 154
ROOM = 130  # right of the bars, for their values


def bar(x, y, width, height, series):
    """A bar anchored on the left, its data end rounded (4 px)."""
    width = max(3.0, width)
    radius = min(4.0, width / 2)
    return (
        f'<path class="s{series}" d="M{x:.1f},{y} h{width - radius:.1f} '
        f"a{radius},{radius} 0 0 1 {radius},{radius} v{height - 2 * radius} "
        f'a{radius},{radius} 0 0 1 -{radius},{radius} h-{width - radius:.1f} z"/>'
    )


def panel(index, title, headline, note, label_width, groups, height, gap):
    """One graph; each group is a label and, per worker, the share of the width and its text."""
    x0 = index * PANEL_WIDTH + PAD
    left = x0 + label_width
    room = PANEL_WIDTH - 2 * PAD - label_width - ROOM
    parts = [
        f'<text class="title" x="{x0}" y="66">{title}</text>',
        f'<text class="hero" x="{x0}" y="104">{headline}</text>',
        f'<text class="note" x="{x0}" y="128">{note}</text>',
    ]
    y = TOP
    for label, bars in groups:
        if label:
            parts.append(f'<text class="label" x="{left - 12}" y="{y + height + 5}" text-anchor="end">{label}</text>')
        for series, (share, text) in enumerate(bars):
            width = max(3.0, room * share)
            name = f"{SERIES[series][0]}" if not label else ""
            if name:
                parts.append(
                    f'<text class="label" x="{left - 12}" y="{y + height / 2 + 5}" text-anchor="end">{name}</text>'
                )
            parts.append(bar(left, y, width, height, series))
            emphasis = " strong" if series == 1 else ""
            parts.append(
                f'<text class="value{emphasis}" x="{left + width + 8:.1f}" y="{y + height / 2 + 5}">{text}</text>'
            )
            y += height + gap
        y += 18 - gap
    parts.append(f'<line class="axis" x1="{left}" x2="{left}" y1="{TOP - 6}" y2="{y - 12}"/>')
    return parts


def legend():
    parts, x = [], PAD
    for series, (name, detail) in enumerate(SERIES):
        parts.append(f'<rect class="s{series}" x="{x}" y="18" width="14" height="14" rx="3"/>')
        parts.append(f'<text class="note" x="{x + 22}" y="30"><tspan class="strong">{name}</tspan> · {detail}</text>')
        x += 260
    parts.append(f'<text class="strong" x="{WIDTH - PAD}" y="30" text-anchor="end">Both on RabbitMQ</text>')
    return parts


def main():
    result = json.loads((DOCS.parent / "bench" / "vm.json").read_text())
    setup, workers = result["setup"], result["workers"]
    if setup.get("transport") != "amqp":
        raise SystemExit("bench/vm.json is not from RabbitMQ: python3 bench/vm.py")
    cpu = [worker["cpu_average"] for worker in workers]
    memory = [worker["memory_peak"] for worker in workers]
    size = setup["memory"] * 1024
    # One scale for both measures: the longest bar fills the panel.
    longest = max(*cpu, *(100 * mb / size for mb in memory))
    body = [
        f'<rect class="card" x="0.5" y="0.5" width="{WIDTH - 1}" height="{HEIGHT - 1}" rx="8"/>',
        f'<line class="rule" x1="{PANEL_WIDTH}" x2="{PANEL_WIDTH}" y1="52" y2="{HEIGHT - 48}"/>',
        *legend(),
        *panel(
            0,
            "Speed",
            f"{SPEED[1] / SPEED[0]:.0f}&#215; faster",
            "messages handled per second, start-up included",
            48,
            [("", [(value / max(SPEED), f"{value:,} msg/s") for value in SPEED])],
            42,
            8,
        ),
        *panel(
            1,
            "CPU and memory",
            f"{cpu[0] / cpu[1]:.0f}&#215; less CPU, {memory[0] / memory[1]:.0f}&#215; less memory",
            f"share of a small VM: {setup['cpus']} vCPUs, {setup['memory']} GB",
            76,
            [
                ("CPU", [(value / longest, f"{value:.0f} %") for value in cpu]),
                (
                    "Memory",
                    [
                        (100 * mb / size / longest, f"{100 * mb / size:.{0 if mb > 100 else 1}f} % · {mb:,.0f} MB")
                        for mb in memory
                    ],
                ),
            ],
            22,
            2,
        ),
        f'<text class="tick" x="{PAD}" y="{HEIGHT - 16}">Speed: 2,000 messages, each waiting 20 ms. CPU and memory: '
        f"{setup['rate']} messages per second, each waiting {setup['wait']} ms, in a container limited to the "
        "VM&#8217;s size.</text>",
    ]
    style = """
    text { font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Helvetica, Arial, sans-serif;
           font-size: 13px; fill: #1f2328; }
    .title { font-size: 12px; font-weight: 600; fill: #656d76; letter-spacing: .8px; }
    .hero { font-size: 26px; font-weight: 700; }
    .note, .value { fill: #656d76; }
    .tick { font-size: 12px; fill: #656d76; }
    .label, .strong { font-weight: 600; fill: #1f2328; }
    .value { font-variant-numeric: tabular-nums; }
    .card { fill: none; stroke: #d8dee4; }
    .axis, .rule { stroke: #d8dee4; stroke-width: 1; }
    .s0 { fill: #6a63c4; } .s1 { fill: #ce422b; }
    @media (prefers-color-scheme: dark) {
      text, .label, .strong { fill: #e6edf3; }
      .title, .note, .value, .tick { fill: #8b949e; }
      .value.strong { fill: #e6edf3; }
      .card, .axis, .rule { stroke: #30363d; }
      .s0 { fill: #8f88e6; } .s1 { fill: #e0603f; }
    }"""
    label = "; ".join(
        f"{name}: {speed:,} messages per second, {cpu_share:.0f} % of the CPU, {mb:,.0f} MB"
        for (name, _), speed, cpu_share, mb in zip(SERIES, SPEED, cpu, memory, strict=True)
    )
    (DOCS / "benchmarks.svg").write_text(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {HEIGHT}" width="{WIDTH}" '
        f'height="{HEIGHT}" role="img" aria-label="On RabbitMQ. {label}">\n'
        f"<style>{style}\n</style>\n" + "\n".join(body) + "\n</svg>\n"
    )
    print(label)


if __name__ == "__main__":
    main()
