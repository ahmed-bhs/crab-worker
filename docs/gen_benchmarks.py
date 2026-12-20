"""Draws docs/benchmarks.svg from the README's benchmark: python3 docs/gen_benchmarks.py.

Two panels, one measure each (no dual axis): throughput, then peak memory. PHP and Rust wear
the colours of docs/php-vs-rust.svg, made vivid enough for bars; light and dark follow the
reader's theme. Every bar carries its value, so colour is never alone.
"""

from pathlib import Path

# Handler waiting 20 ms, 2,000 messages, concurrency 64 (docs/benchmarks.md).
ROWS = [
    # transport, (php msg/s, rust msg/s), (php MB, rust MB)
    ("Redis", (402, 2632), (1086, 6)),
    ("RabbitMQ", (381, 2740), (1087, 16)),
]
SERIES = [("PHP", "Symfony, 64 processes"), ("Rust", "crab-worker, 64 tasks")]

WIDTH, HEIGHT = 960, 300
PANEL_WIDTH = WIDTH / 2
PAD = 24
LABEL_WIDTH = 96
BAR_HEIGHT, BAR_GAP, ROW_GAP = 22, 2, 20
TOP = 150


def bar(x, y, width, series):
    """A bar anchored on the left, its data end rounded (4 px)."""
    radius = min(4.0, width / 2)
    return (
        f'<path class="s{series}" d="M{x:.1f},{y} h{width - radius:.1f} '
        f"a{radius},{radius} 0 0 1 {radius},{radius} v{BAR_HEIGHT - 2 * radius} "
        f'a{radius},{radius} 0 0 1 -{radius},{radius} h-{width - radius:.1f} z"/>'
    )


def panel(index, title, headline, note, unit, values):
    x0 = index * PANEL_WIDTH + PAD
    left = x0 + LABEL_WIDTH
    room = PANEL_WIDTH - PAD - LABEL_WIDTH - 110
    top = max(max(pair) for pair in values)
    bottom = TOP + len(ROWS) * (2 * BAR_HEIGHT + BAR_GAP + ROW_GAP) - ROW_GAP
    parts = [
        f'<text class="title" x="{x0}" y="66">{title}</text>',
        f'<text class="hero" x="{x0}" y="104">{headline}</text>',
        f'<text class="note" x="{x0}" y="126">{note}</text>',
        f'<line class="axis" x1="{left}" x2="{left}" y1="{TOP - 6}" y2="{bottom + 6}"/>',
    ]
    y = TOP
    for (transport, *_), pair in zip(ROWS, values, strict=True):
        parts.append(
            f'<text class="label" x="{left - 12}" y="{y + BAR_HEIGHT + 5}" text-anchor="end">{transport}</text>'
        )
        for series, value in enumerate(pair):
            width = max(3.0, room * value / top)
            parts.append(bar(left, y, width, series))
            emphasis = " strong" if series == 1 else ""
            parts.append(f'<text class="value{emphasis}" x="{left + width + 8}" y="{y + 16}">{value:,} {unit}</text>')
            y += BAR_HEIGHT + BAR_GAP
        y += ROW_GAP - BAR_GAP
    return parts


def legend():
    parts, x = [], PAD
    for series, (name, detail) in enumerate(SERIES):
        parts.append(f'<rect class="s{series}" x="{x}" y="18" width="14" height="14" rx="3"/>')
        parts.append(f'<text class="legend" x="{x + 22}" y="30"><tspan class="strong">{name}</tspan> · {detail}</text>')
        x += 260
    return parts


def main():
    speedups = [rust / php for _, (php, rust), _ in ROWS]
    savings = [php / rust for _, _, (php, rust) in ROWS]
    body = [
        f'<rect class="card" x="0.5" y="0.5" width="{WIDTH - 1}" height="{HEIGHT - 1}" rx="8"/>',
        f'<line class="rule" x1="{PANEL_WIDTH}" x2="{PANEL_WIDTH}" y1="52" y2="{HEIGHT - 20}"/>',
        *legend(),
        *panel(
            0,
            "Throughput",
            f"{min(speedups):.1f}&#215; to {max(speedups):.1f}&#215; faster",
            "same concurrency, start-up included",
            "msg/s",
            [r[1] for r in ROWS],
        ),
        *panel(
            1,
            "Peak memory",
            f"{min(savings):.0f}&#215; to {max(savings):.0f}&#215; less memory",
            "the worker's processes only, not Redis nor RabbitMQ",
            "MB",
            [r[2] for r in ROWS],
        ),
    ]
    style = """
    text { font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Helvetica, Arial, sans-serif;
           font-size: 13px; fill: #1f2328; }
    .title { font-size: 12px; font-weight: 600; fill: #656d76; letter-spacing: .8px; }
    .hero { font-size: 28px; font-weight: 700; }
    .note, .legend, .value { fill: #656d76; }
    .label, .strong { font-weight: 600; fill: #1f2328; }
    .value { font-variant-numeric: tabular-nums; }
    .card { fill: none; stroke: #d8dee4; }
    .axis, .rule { stroke: #d8dee4; stroke-width: 1; }
    .s0 { fill: #6a63c4; } .s1 { fill: #ce422b; }
    @media (prefers-color-scheme: dark) {
      text, .label, .strong { fill: #e6edf3; }
      .title, .note, .legend, .value { fill: #8b949e; }
      .card, .axis, .rule { stroke: #30363d; }
      .s0 { fill: #8f88e6; } .s1 { fill: #e0603f; }
    }"""
    label = "; ".join(
        f"{transport}: PHP {php:,} msg/s in {php_mb:,} MB, crab-worker {rust:,} msg/s in {rust_mb:,} MB"
        for transport, (php, rust), (php_mb, rust_mb) in ROWS
    )
    svg = (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {HEIGHT}" width="{WIDTH}" '
        f'height="{HEIGHT}" role="img" aria-label="Handler waiting 20 ms, concurrency 64. {label}">\n'
        f"<style>{style}\n</style>\n" + "\n".join(body) + "\n</svg>\n"
    )
    Path(__file__).with_name("benchmarks.svg").write_text(svg)


if __name__ == "__main__":
    main()
