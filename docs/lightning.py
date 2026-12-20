"""Lightning bolts for the README's visuals, the same at every run."""

import math
import random


def bolt(start, end, seed, jitter=7, steps=6):
    """A jagged path between two points."""
    rng = random.Random(seed)
    (x0, y0), (x1, y1) = start, end
    length = math.hypot(x1 - x0, y1 - y0)
    normal = (-(y1 - y0) / length, (x1 - x0) / length)
    points = [start]
    for step in range(1, steps):
        along = (step + rng.uniform(-0.25, 0.25)) / steps
        side = (1 if step % 2 else -1) * rng.uniform(0.4, 1) * jitter
        points.append((x0 + (x1 - x0) * along + normal[0] * side, y0 + (y1 - y0) * along + normal[1] * side))
    points.append(end)
    return "M" + " L".join(f"{x:.1f},{y:.1f}" for x, y in points)


def flash(path, delay, duration=2.4):
    """A bolt with its glow and its white-hot core, flickering."""
    return (
        f'<g class="bolt" style="animation-delay:{-delay:.2f}s;animation-duration:{duration}s">'
        f'<path class="glow" d="{path}"/><path class="arc" d="{path}"/><path class="core" d="{path}"/></g>'
    )


STYLE = """
    .bolt path { fill: none; stroke-linejoin: round; stroke-linecap: round; }
    .glow { stroke: #ff9500; stroke-width: 8; opacity: .22; }
    .arc { stroke: #f59e0b; stroke-width: 2.8; }
    .core { stroke: #fff3c4; stroke-width: 1; }
    .bolt { animation: flicker 2.4s linear infinite; }
    @keyframes flicker {
      0%, 34% { opacity: 1; } 37% { opacity: .25; } 41% { opacity: 1; }
      58% { opacity: .9; } 63%, 92% { opacity: .12; } 95% { opacity: 1; }
    }
    @media (prefers-reduced-motion: reduce) { .bolt { animation: none; } }"""
