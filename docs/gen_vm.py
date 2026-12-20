"""Draws docs/vm.svg from bench/vm.json: python3 bench/vm.py && python3 docs/gen_vm.py.

CPU, then memory, over time, each against the whole VM. Same colours as docs/benchmarks.svg.
"""

import json
from pathlib import Path

DOCS = Path(__file__).parent
WIDTH, HEIGHT = 960, 340
PANEL_WIDTH = WIDTH / 2
PAD = 24
TOP, BOTTOM = 152, 284
AXIS_WIDTH, LABEL_ROOM = 44, 112


def panel(index, title, headline, note, data, ticks, warmup):
    """One measure; `data` holds, per worker, its (seconds, value) points and its label."""
    x0 = index * PANEL_WIDTH + PAD
    left, right = x0 + AXIS_WIDTH, x0 + PANEL_WIDTH - PAD - LABEL_ROOM
    end = max(points[-1][0] for points, _ in data)
    top = ticks[-1][0]

    def x(seconds):
        return left + (right - left) * seconds / end

    def y(value):
        return BOTTOM - (BOTTOM - TOP) * min(value, top) / top

    parts = [
        f'<text class="title" x="{x0}" y="66">{title}</text>',
        f'<text class="hero" x="{x0}" y="104">{headline}</text>',
        f'<text class="note" x="{x0}" y="126">{note}</text>',
    ]
    for value, text in ticks:
        parts.append(f'<line class="grid" x1="{left}" x2="{right}" y1="{y(value):.1f}" y2="{y(value):.1f}"/>')
        parts.append(f'<text class="tick" x="{left - 8}" y="{y(value) + 4:.1f}" text-anchor="end">{text}</text>')
    for seconds, text, anchor in [(warmup, "load starts", "middle"), (end, f"{end:.0f} s", "end")]:
        parts.append(f'<text class="tick" x="{x(seconds):.1f}" y="{BOTTOM + 18}" text-anchor="{anchor}">{text}</text>')
    parts.append(f'<line class="start" x1="{x(warmup):.1f}" x2="{x(warmup):.1f}" y1="{TOP}" y2="{BOTTOM}"/>')
    for series, (points, label) in enumerate(data):
        line = " ".join(f"{x(t):.1f},{y(v):.1f}" for t, v in points)
        parts.append(f'<polyline class="l{series}" points="{line}"/>')
        settled = sorted(v for _, v in points[-40:])[20]
        parts.append(f'<text class="value" x="{right + 8}" y="{y(settled) + 4:.1f}">{label}</text>')
    return parts


def main():
    result = json.loads((DOCS.parent / "bench" / "vm.json").read_text())
    setup, (php, rust) = result["setup"], result["workers"]
    concurrency = setup["concurrency"]

    def series(key):
        return [[(s["t"], s[key]) for s in worker["samples"]] for worker in (php, rust)]

    cpu, memory = series("cpu"), series("mb")
    size = setup["memory"] * 1024
    body = [
        f'<rect class="card" x="0.5" y="0.5" width="{WIDTH - 1}" height="{HEIGHT - 1}" rx="8"/>',
        f'<line class="rule" x1="{PANEL_WIDTH}" x2="{PANEL_WIDTH}" y1="52" y2="{BOTTOM + 22}"/>',
        f'<rect class="s0" x="{PAD}" y="18" width="14" height="14" rx="3"/>',
        f'<text class="note" x="{PAD + 22}" y="30"><tspan class="strong">PHP</tspan> · Symfony, '
        f"{concurrency} processes</text>",
        f'<rect class="s1" x="{PAD + 260}" y="18" width="14" height="14" rx="3"/>',
        f'<text class="note" x="{PAD + 282}" y="30"><tspan class="strong">Rust</tspan> · crab-worker, '
        f"{concurrency} tasks</text>",
        *panel(
            0,
            "CPU",
            f"{php['cpu_average'] / rust['cpu_average']:.0f}&#215; less CPU",
            f"share of the {setup['cpus']} vCPUs, averaged once started",
            [(cpu[0], f"{php['cpu_average']:.0f} % average"), (cpu[1], f"{rust['cpu_average']:.0f} % average")],
            [(0, "0"), (50, "50 %"), (100, "100 %")],
            setup["warmup"],
        ),
        *panel(
            1,
            "Memory",
            f"{php['memory_peak']:,.0f} MB against {rust['memory_peak']:.0f} MB",
            f"out of the VM's {setup['memory']} GB, the worker only",
            [(memory[0], f"{php['memory_peak']:,.0f} MB peak"), (memory[1], f"{rust['memory_peak']:.0f} MB peak")],
            [(0, "0"), (size / 2, f"{setup['memory'] / 2:.0f} GB"), (size, f"{setup['memory']} GB")],
            setup["warmup"],
        ),
        f'<text class="tick" x="{PAD}" y="{HEIGHT - 14}">Same load for both: {setup["rate"]} messages per second, '
        f"each waiting {setup['wait']} ms on an API. Simulated VM: a container limited to {setup['cpus']} vCPUs and "
        f"{setup['memory']} GB, on a laptop.</text>",
    ]
    style = """
    text { font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Helvetica, Arial, sans-serif;
           font-size: 13px; fill: #1f2328; }
    .title { font-size: 12px; font-weight: 600; fill: #656d76; letter-spacing: .8px; }
    .hero { font-size: 28px; font-weight: 700; }
    .note { fill: #656d76; }
    .tick { font-size: 12px; fill: #656d76; }
    .value, .strong { font-weight: 600; fill: #1f2328; }
    .card { fill: none; stroke: #d8dee4; }
    .grid, .rule { stroke: #d8dee4; stroke-width: 1; }
    .start { stroke: #656d76; stroke-width: 1; stroke-dasharray: 3 4; }
    .s0 { fill: #6a63c4; } .s1 { fill: #ce422b; }
    polyline { fill: none; stroke-width: 2; stroke-linejoin: round; stroke-linecap: round; }
    .l0 { stroke: #6a63c4; } .l1 { stroke: #ce422b; }
    @media (prefers-color-scheme: dark) {
      text, .value, .strong { fill: #e6edf3; }
      .title, .note, .tick { fill: #8b949e; }
      .card, .grid, .rule { stroke: #30363d; }
      .start { stroke: #8b949e; }
      .s0 { fill: #8f88e6; } .s1 { fill: #e0603f; }
      .l0 { stroke: #8f88e6; } .l1 { stroke: #e0603f; }
    }"""
    label = "; ".join(
        f"{w['name']}: {w['cpu_average']} % CPU on average, {w['memory_peak']:,.0f} MB at peak" for w in (php, rust)
    )
    (DOCS / "vm.svg").write_text(
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {HEIGHT}" width="{WIDTH}" height="{HEIGHT}" '
        f'role="img" aria-label="Simulated VM, same load. {label}">\n<style>{style}\n</style>\n'
        + "\n".join(body)
        + "\n</svg>\n"
    )


if __name__ == "__main__":
    main()
