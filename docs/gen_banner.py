"""Draws docs/banner.svg, the README's header: python3 docs/gen_banner.py.

Symfony and Laravel dispatch onto one queue; crab-worker, in Rust, takes the messages off it, and
the crab runs away with them.
Logos from Simple Icons (CC0), in docs/icons/. Light and dark follow the reader's theme.
"""

import math
import re
from pathlib import Path

import crab
from lightning import STYLE, bolt, flash

DOCS = Path(__file__).parent
WIDTH, HEIGHT = 960, 354
CRAB_TOP = 164
TRACK_Y = 74
TRACK_FROM, TRACK_TO = 300, 690
ENVELOPES = 5
DURATION = 4.0  # seconds for one envelope to cross


def icon(name, x, y, size, css_class):
    """The icon's path, scaled from its 24 x 24 box."""
    source = (DOCS / "icons" / f"{name}.svg").read_text()
    path = re.search(r'<path d="([^"]+)"', source).group(1)
    scale = size / 24
    return f'<path class="{css_class}" transform="translate({x} {y}) scale({scale})" d="{path}"/>'


def envelope(index):
    delay = -index * DURATION / ENVELOPES
    return (
        f'<g class="mail" style="animation-delay:{delay:.2f}s">'
        f'<rect x="-11" y="-8" width="22" height="16" rx="2"/>'
        f'<path d="M-11,-7 L0,1 L11,-7"/></g>'
    )


def lightning(cx, cy):
    """Bolts leaving the logo, all around it but below, where its name is."""
    for index, (angle, length) in enumerate(
        [(-165, 34), (-128, 30), (-92, 26), (-52, 32), (-14, 38), (22, 30), (158, 28)]
    ):
        x, y = math.cos(math.radians(angle)), math.sin(math.radians(angle))
        path = bolt((cx + 36 * x, cy + 36 * y), (cx + (36 + length) * x, cy + (36 + length) * y), index, 6, 4)
        yield flash(path, index * 0.67)


def main():
    left_center, right_center = 160, 790
    body = [
        # PHP side
        icon("symfony", left_center - 78, TRACK_Y - 26, 52, "mono"),
        icon("laravel", left_center + 26, TRACK_Y - 26, 52, "laravel"),
        f'<text class="name" x="{left_center - 52}" y="{TRACK_Y + 56}" text-anchor="middle">Symfony</text>',
        f'<text class="name" x="{left_center + 52}" y="{TRACK_Y + 56}" text-anchor="middle">Laravel</text>',
        f'<text class="caption" x="{left_center}" y="{TRACK_Y + 78}" text-anchor="middle">dispatch, as usual</text>',
        # The queue
        f'<text class="caption" x="{(TRACK_FROM + TRACK_TO) / 2}" y="{TRACK_Y - 30}" text-anchor="middle">'
        "Redis · RabbitMQ · PostgreSQL · MySQL</text>",
        f'<line class="track" x1="{TRACK_FROM}" x2="{TRACK_TO}" y1="{TRACK_Y + 14}" y2="{TRACK_Y + 14}"/>',
        f'<path class="head" d="M{TRACK_TO - 2},{TRACK_Y + 8} l10,6 l-10,6"/>',
        f'<g transform="translate({TRACK_FROM} {TRACK_Y})">',
        *(envelope(index) for index in range(ENVELOPES)),
        "</g>",
        # Rust side
        *lightning(right_center, TRACK_Y),
        icon("rust", right_center - 30, TRACK_Y - 30, 60, "mono"),
        f'<text class="name strong" x="{right_center}" y="{TRACK_Y + 56}" text-anchor="middle">crab-worker</text>',
        f'<text class="caption" x="{right_center}" y="{TRACK_Y + 78}" text-anchor="middle">'
        "handles them, in Rust</text>",
        f'<g transform="translate(0 {CRAB_TOP})">',
        *crab.scene(),
        "</g>",
    ]
    distance = TRACK_TO - TRACK_FROM - 24
    style = f"""
    text {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Helvetica, Arial, sans-serif; fill: #1f2328; }}
    .name {{ font-size: 15px; font-weight: 600; }}
    .strong {{ font-size: 17px; font-weight: 700; fill: #ce422b; }}
    .caption {{ font-size: 13px; fill: #656d76; }}
    .mono {{ fill: #1f2328; }}
    .laravel {{ fill: #ff2d20; }}
    .track {{ stroke: #d8dee4; stroke-width: 2; stroke-dasharray: 2 6; stroke-linecap: round; }}
    .head {{ fill: none; stroke: #d8dee4; stroke-width: 2; stroke-linejoin: round; }}
    .mail rect, .held rect {{ fill: #fff; stroke: #6a63c4; stroke-width: 1.6; }}
    .mail path, .held path {{ fill: none; stroke: #6a63c4; stroke-width: 1.6; stroke-linejoin: round; }}
    .mail {{ opacity: 0; animation: ride {DURATION}s linear infinite; }}
    @keyframes ride {{
      0% {{ transform: translateX(12px); opacity: 0; }}
      10% {{ opacity: 1; }}
      85% {{ opacity: 1; }}
      100% {{ transform: translateX({distance}px); opacity: 0; }}
    }}
    @media (prefers-reduced-motion: reduce) {{
      .mail {{ animation: none; opacity: 1; }}
      .mail:nth-child(2) {{ transform: translateX({distance * 0.3:.0f}px); }}
      .mail:nth-child(3) {{ transform: translateX({distance * 0.6:.0f}px); }}
      .mail:nth-child(n+4) {{ display: none; }}
    }}
    @media (prefers-color-scheme: dark) {{
      text, .mono {{ fill: #e6edf3; }}
      .strong {{ fill: #e0603f; }}
      .caption {{ fill: #8b949e; }}
      .track, .head {{ stroke: #30363d; }}
      .mail rect, .held rect {{ fill: #0d1117; stroke: #8f88e6; }}
      .mail path, .held path {{ stroke: #8f88e6; }}
    }}{STYLE}{crab.STYLE}"""
    svg = (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {HEIGHT}" width="{WIDTH}" '
        f'height="{HEIGHT}" role="img" aria-label="Symfony and Laravel dispatch messages onto Redis, '
        f'RabbitMQ, PostgreSQL or MySQL; crab-worker handles them in Rust, up to 7 times faster than the PHP worker">\n'
        f"<style>{style}\n</style>\n" + "\n".join(body) + "\n</svg>\n"
    )
    (DOCS / "banner.svg").write_text(svg)


if __name__ == "__main__":
    main()
