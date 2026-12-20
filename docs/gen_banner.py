"""Draws docs/banner.svg, the README's header: python3 docs/gen_banner.py.

Symfony and Laravel dispatch the same load to one PHP worker, whose queue grows, and to one
crab-worker, whose queue stays empty. One minute, computed from the scenario below and sped up: the
measured figures are in docs/benchmarks.svg. Logos from Simple Icons (CC0), in docs/icons/.
"""

import re
from pathlib import Path

import crab
from lightning import STYLE

DOCS = Path(__file__).parent
WIDTH, HEIGHT = 960, 214
BELT_FROM, BELT_TO = 188, 532
PHP_Y, RUST_Y = 62, 152
WORKER_X, NAME_X, RIGHT = 668, 756, WIDTH - 12

# The scenario: 100 messages a second, each waiting 300 ms on an API.
LOAD, WAIT, CONCURRENCY = 100, 0.3, 64
LOOP, SPEED, STEP = 7.5, 8, 0.25  # seconds of animation, how much faster than life, between two counts
TIMES = [index * STEP for index in range(int(LOOP / STEP))]
# One more envelope on the belt each time the backlog passes one of these.
BACKLOG = [1, 5, 15, 40, 80, 150, 300, 500, 800, 1200, 1800, 2600, 3600, 4800]


def icon(name, x, y, size, css_class):
    """The icon's path, scaled from its 24 x 24 box."""
    source = (DOCS / "icons" / f"{name}.svg").read_text()
    path = re.search(r'<path d="([^"]+)"', source).group(1)
    scale = size / 24
    return f'<path class="{css_class}" transform="translate({x} {y}) scale({scale})" d="{path}"/>'


def php_handled(time):
    return int(time * SPEED / WAIT)


def php_waiting(time):
    return max(int(LOAD * time * SPEED) - php_handled(time) - 1, 0)


def rust_handled(time):
    return max(int(LOAD * (time * SPEED - WAIT)), 0)


def envelope(x, y, attributes):
    return (
        f'<g {attributes}><rect x="{x - 11}" y="{y - 8}" width="22" height="16" rx="2"/>'
        f'<path d="M{x - 11},{y - 7} L{x},{y + 1} L{x + 11},{y - 7}"/></g>'
    )


def shown(name, since, until=LOOP):
    """Visible from one moment of the loop to another."""
    start, end = 100 * since / LOOP, 100 * until / LOOP
    frames = [] if start == 0 else ["0% { opacity: 0; }"]
    frames.append(f"{start:.2f}% {{ opacity: 1; }}")
    if end < 100:
        frames.append(f"{end:.2f}% {{ opacity: 0; }}")
    return f"@keyframes {name} {{ {' '.join(frames)} }}"


def counter(name, count, x, y, css, suffix=""):
    """One text per step, each shown in turn; returns the texts and their keyframes."""
    texts, frames = [], []
    for index, time in enumerate(TIMES):
        last = " last" if index == len(TIMES) - 1 else ""
        texts.append(
            f'<text class="step{last} {css}" style="animation-name:{name}{index}" x="{x}" y="{y}" '
            f'text-anchor="end">{count(time):,}{suffix}</text>'
        )
        frames.append(shown(f"{name}{index}", time, time + STEP))
    return texts, frames


def elephant(x, y, scale):
    """An original little elephant, carrying one message at a time."""
    return [
        f'<g transform="translate({x} {y}) scale({scale})"><g class="sway">',
        *(f'<rect class="skin" x="{left}" y="4" width="9" height="16" rx="3"/>' for left in (-20, -4, 12)),
        '<ellipse class="skin" rx="26" ry="17"/><circle class="skin" cx="24" cy="-8" r="13"/>',
        '<ellipse class="ear" cx="18" cy="-8" rx="7" ry="10"/><circle class="pupil" cx="28" cy="-11" r="2"/>',
        '<path class="trunk" d="M35,-4 q10,6 6,18 q-1,4 3,4"/><path class="tail" d="M-26,-4 q-6,2 -6,8"/>',
        f'<g transform="translate(46 21) scale({1 / scale:.3f})">',
        envelope(0, 0, 'class="paper"'),
        "</g>",
        "</g></g>",
    ]


def lane(y, title, detail, css):
    middle = (PHP_Y + RUST_Y) / 2 + 8
    return [
        f'<path class="track" d="M150,{middle} C172,{middle} 160,{y + 12} {BELT_FROM},{y + 12} H{BELT_TO}"/>',
        f'<path class="head" d="M{BELT_TO - 2},{y + 6} l10,6 l-10,6"/>',
        f'<text class="name {css}" x="{NAME_X}" y="{y + 2}">{title}</text>',
        f'<text class="caption" x="{NAME_X}" y="{y + 20}">{detail}</text>',
        f'<text class="caption" x="{RIGHT}" y="{y + 20}" text-anchor="end">handled</text>',
    ]


def main():
    php, php_frames = counter("php", php_handled, RIGHT, PHP_Y + 2, "count bad")
    waiting, waiting_frames = counter("wait", php_waiting, BELT_TO, PHP_Y - 20, "label bad", " waiting")
    rust, rust_frames = counter("rust", rust_handled, RIGHT, RUST_Y + 2, "count good")
    pile, pile_frames = [], []
    for index, limit in enumerate(BACKLOG):
        since = next(time for time in TIMES if php_waiting(time) >= limit)
        name = f"pile{index}"
        pile.append(
            envelope(BELT_TO - 18 - 24 * index, PHP_Y, f'class="paper step last" style="animation-name:{name}"')
        )
        pile_frames.append(shown(name, since))
    middle = (PHP_Y + RUST_Y) / 2 + 8
    ride = BELT_TO - BELT_FROM - 20
    body = [
        # PHP dispatches
        icon("symfony", 18, middle - 36, 48, "ink"),
        icon("laravel", 90, middle - 36, 48, "laravel"),
        f'<text class="label" x="42" y="{middle + 30}" text-anchor="middle">Symfony</text>',
        f'<text class="label" x="114" y="{middle + 30}" text-anchor="middle">Laravel</text>',
        f'<text class="caption" x="78" y="{middle + 50}" text-anchor="middle">dispatch, as usual</text>',
        # One PHP worker: the queue grows
        *lane(PHP_Y, "PHP worker", "1 at a time", "php"),
        *waiting,
        *pile,
        *elephant(WORKER_X - 8, PHP_Y - 5, 1.6),
        *php,
        # One crab-worker: it does not
        *lane(RUST_Y, "crab-worker", f"{CONCURRENCY} at a time", "rust"),
        f'<text class="label good" x="{BELT_TO}" y="{RUST_Y - 20}" text-anchor="end">0 waiting</text>',
        f'<g transform="translate({BELT_FROM} 0)">',
        *(envelope(0, RUST_Y, f'class="paper mail" style="animation-delay:{-0.3 * index:.1f}s"') for index in range(5)),
        "</g>",
        *crab.runner(WORKER_X + 6, RUST_Y - 3, 0.54),
        *rust,
        f'<text class="caption" x="{BELT_FROM}" y="{middle + 4}">Redis · RabbitMQ · PostgreSQL · MySQL</text>',
        f'<text class="small" x="18" y="{HEIGHT - 10}">One minute, sped up: {LOAD} messages per second, each '
        f"waiting {WAIT * 1000:.0f} ms on an API. "
        "Computed, not measured: PHP needs about 30 workers to keep up.</text>",
    ]
    style = f"""
    text {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Helvetica, Arial, sans-serif; fill: #1f2328; }}
    .name {{ font-size: 16px; font-weight: 700; }}
    .label {{ font-size: 13px; font-weight: 600; }}
    .caption {{ font-size: 12.5px; fill: #656d76; }}
    .small {{ font-size: 11.5px; fill: #656d76; }}
    .count {{ font-size: 24px; font-weight: 700; font-variant-numeric: tabular-nums; }}
    .php {{ fill: #5b5f97; }} .rust {{ fill: #ce422b; }}
    .bad {{ fill: #bf3989; }} .good {{ fill: #1a7f37; }}
    .ink {{ fill: #1f2328; }} .laravel {{ fill: #ff2d20; }}
    .track {{ fill: none; stroke: #d0d7de; stroke-width: 2; stroke-dasharray: 2 6; stroke-linecap: round; }}
    .head {{ fill: none; stroke: #d0d7de; stroke-width: 2; stroke-linejoin: round; }}
    .paper rect, .held rect {{ fill: #fff; stroke: #6a63c4; stroke-width: 1.6; }}
    .paper path, .held path {{ fill: none; stroke: #6a63c4; stroke-width: 1.6; stroke-linejoin: round; }}
    .skin {{ fill: #777bb4; }} .ear {{ fill: #5b5f97; }}
    .trunk {{ fill: none; stroke: #777bb4; stroke-width: 7; stroke-linecap: round; }}
    .tail {{ fill: none; stroke: #777bb4; stroke-width: 2; stroke-linecap: round; }}
    .sway {{ animation: sway 2s ease-in-out infinite alternate; }}
    .step {{ opacity: 0; animation: {LOOP}s step-end infinite; }}
    .mail {{ opacity: 0; animation: ride 1.5s linear infinite; }}
    @keyframes sway {{ from {{ transform: rotate(-1.5deg); }} to {{ transform: rotate(1.5deg); }} }}
    @keyframes ride {{
      0% {{ transform: translateX(0); opacity: 0; }}
      12%, 88% {{ opacity: 1; }}
      100% {{ transform: translateX({ride}px); opacity: 0; }}
    }}
    {" ".join([*php_frames, *waiting_frames, *rust_frames, *pile_frames])}
    @media (prefers-color-scheme: dark) {{
      text, .ink {{ fill: #e6edf3; }}
      .caption, .small {{ fill: #8b949e; }}
      .php {{ fill: #8f88e6; }} .rust {{ fill: #e0603f; }}
      .bad {{ fill: #db61a2; }} .good {{ fill: #3fb950; }}
      .track, .head {{ stroke: #30363d; }}
      .paper rect, .held rect {{ fill: #0d1117; stroke: #8f88e6; }}
      .paper path, .held path {{ stroke: #8f88e6; }}
      .skin {{ fill: #8c90c8; }} .ear {{ fill: #6d71aa; }} .trunk, .tail {{ stroke: #8c90c8; }}
    }}{STYLE}{crab.STYLE}
    @media (prefers-reduced-motion: reduce) {{
      .step, .mail, .sway {{ animation: none; }}
      .last {{ opacity: 1; }}
    }}"""
    svg = (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {HEIGHT}" width="{WIDTH}" '
        f'height="{HEIGHT}" role="img" aria-label="Symfony and Laravel dispatch onto Redis, RabbitMQ, PostgreSQL or '
        "MySQL. Under the same load, the queue of one PHP worker grows to thousands of messages; crab-worker keeps "
        'its own empty">\n'
        f"<style>{style}\n</style>\n" + "\n".join(body) + "\n</svg>\n"
    )
    (DOCS / "banner.svg").write_text(svg)


if __name__ == "__main__":
    main()
