"""Draws docs/benchmarks.svg from the README's benchmark: python3 docs/gen_benchmarks.py.

Two panels, one measure each (no dual axis): throughput, then peak memory. Light and dark
colours follow the reader's theme; every bar carries its value, so colour is never alone.
"""

from pathlib import Path

# Handler waiting 20 ms, 2,000 messages, concurrency 64 (docs/benchmarks.md).
ROWS = [
    # transport, (php msg/s, rust msg/s), (php MB, rust MB)
    ("Redis", (291, 2439), (2285, 6)),
    ("RabbitMQ", (278, 2703), (2286, 17)),
]
SERIES = ["PHP: Symfony, 64 processes", "crab-worker: 64 tasks"]

WIDTH, HEIGHT = 920, 250
PANEL_WIDTH = WIDTH / 2
LABEL_WIDTH = 92
BAR_HEIGHT, BAR_GAP, ROW_GAP = 22, 2, 22
TOP = 92


def bar(x, y, width, series):
    """A bar anchored on the left, its data end rounded (4 px)."""
    radius = min(4.0, width / 2)
    return (
        f'<path class="s{series}" d="M{x:.1f},{y} h{width - radius:.1f} '
        f"a{radius},{radius} 0 0 1 {radius},{radius} v{BAR_HEIGHT - 2 * radius} "
        f'a{radius},{radius} 0 0 1 -{radius},{radius} h-{width - radius:.1f} z"/>'
    )


def panel(index, title, note, unit, values):
    left = index * PANEL_WIDTH + LABEL_WIDTH
    room = PANEL_WIDTH - LABEL_WIDTH - 96
    top = max(max(pair) for pair in values)
    parts = [
        f'<text class="title" x="{index * PANEL_WIDTH}" y="{TOP - 30}">{title}</text>',
        f'<text class="note" x="{index * PANEL_WIDTH}" y="{TOP - 12}">{note}</text>',
        f'<line class="axis" x1="{left}" x2="{left}" y1="{TOP - 4}" '
        f'y2="{TOP + len(ROWS) * (2 * BAR_HEIGHT + BAR_GAP + ROW_GAP) - ROW_GAP + 4}"/>',
    ]
    y = TOP
    for (transport, *_), pair in zip(ROWS, values, strict=True):
        parts.append(
            f'<text class="label" x="{left - 12}" y="{y + BAR_HEIGHT + 5}" text-anchor="end">{transport}</text>'
        )
        for series, value in enumerate(pair):
            width = max(2.0, room * value / top)
            parts.append(bar(left, y, width, series))
            emphasis = " strong" if series == 1 else ""
            parts.append(f'<text class="value{emphasis}" x="{left + width + 8}" y="{y + 16}">{value:,} {unit}</text>')
            y += BAR_HEIGHT + BAR_GAP
        y += ROW_GAP - BAR_GAP
    return parts


def legend():
    parts, x = [], 0
    for series, name in enumerate(SERIES):
        parts.append(f'<rect class="s{series}" x="{x}" y="4" width="14" height="14" rx="3"/>')
        parts.append(f'<text class="legend" x="{x + 22}" y="16">{name}</text>')
        x += 22 + len(name) * 7.4 + 30
    return parts


def main():
    body = [
        *legend(),
        *panel(0, "Throughput", "messages per second, higher is better", "msg/s", [r[1] for r in ROWS]),
        *panel(1, "Peak memory", "all the worker's processes, lower is better", "MB", [r[2] for r in ROWS]),
    ]
    style = """
    text { font: 13px -apple-system, BlinkMacSystemFont, "Segoe UI", Helvetica, Arial, sans-serif; fill: #191919; }
    .title { font-size: 16px; font-weight: 600; }
    .note, .legend { fill: #666666; }
    .label { font-weight: 600; }
    .value { fill: #666666; font-variant-numeric: tabular-nums; }
    .strong { fill: #191919; font-weight: 600; }
    .axis { stroke: #c4c4c4; stroke-width: 1; }
    .s0 { fill: #257de0; } .s1 { fill: #f47230; }
    @media (prefers-color-scheme: dark) {
      text, .strong { fill: #efefef; }
      .note, .legend, .value { fill: #9c9c9c; }
      .axis { stroke: #444c56; }
      .s0 { fill: #338ced; } .s1 { fill: #e76624; }
    }"""
    svg = (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {HEIGHT}" width="{WIDTH}" '
        f'height="{HEIGHT}" role="img" aria-label="Handler waiting 20 ms: on Redis, PHP 291 msg/s in '
        f"2,285 MB, crab-worker 2,439 msg/s in 6 MB; on RabbitMQ, PHP 278 msg/s in 2,286 MB, "
        f'crab-worker 2,703 msg/s in 17 MB">\n<style>{style}\n</style>\n' + "\n".join(body) + "\n</svg>\n"
    )
    Path(__file__).with_name("benchmarks.svg").write_text(svg)


if __name__ == "__main__":
    main()
