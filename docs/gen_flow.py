"""Draws docs/flow.svg, the README's "How it fits": python3 docs/gen_flow.py.

Symfony and Laravel, each with its own code and queues, then what the handler's result does to the message.
Logos from Simple Icons (CC0), in docs/icons/. Light and dark follow the reader's theme.
"""

from html import escape
from pathlib import Path

from gen_banner import icon

DOCS = Path(__file__).parent
WIDTH, HEIGHT = 960, 432
PAD = 1
CARD_WIDTH = 376
APP_HEIGHT, APP_GAP = 94, 16
RUST_HEIGHT = 2 * APP_HEIGHT + APP_GAP
RIGHT = WIDTH - PAD - CARD_WIDTH
ROW_Y, ROW_HEIGHT, GAP = 300, 130, 14

# Per framework: its logo's class, what dispatches, the queues crab-worker reads
APPS = [
    ("symfony", "Symfony", "ink", "$bus->dispatch(new Sum(1, 2));", "Redis, RabbitMQ,", "PostgreSQL"),
    ("laravel", "Laravel", "laravel", "Sum::dispatch(1, 2)->onQueue('rust');", "Redis,", "PostgreSQL, MySQL"),
]
RUST = [
    ("code", "async fn sum(m: Sum) -> HandlerResult {"),
    ("code", "    notify(m.a + m.b).await?;"),
    ("code", "    Ok(())"),
    ("code", "}"),
]
# What the handler returns, what happens, and how: for Symfony, then for Laravel
OUTCOMES = [
    ("done", "Ok(())", "Done", "removed", "removed"),
    ("retry", "an error, with ?", "Retried", "your retry_strategy", "$tries and $backoff"),
    ("failed", "HandlerError::reject", "Given up", "removed, and logged", "kept in failed_jobs"),
    ("back", "sender.send(..)", "Back to PHP", "to save with Doctrine", "to save with Eloquent"),
]


def code(x, y, lines):
    return [
        f'<text class="mono {css}" x="{x}" y="{y + 20 * index}" xml:space="preserve">{escape(line)}</text>'
        for index, (css, line) in enumerate(lines)
        if line
    ]


def app(index, name, title, css, line, queues, more_queues):
    """A framework's card, and its own way to the worker."""
    y = PAD + index * (APP_HEIGHT + APP_GAP)
    left_end, middle = PAD + CARD_WIDTH, y + APP_HEIGHT / 2
    center = (left_end + RIGHT) / 2
    return [
        f'<rect class="card" x="{PAD}" y="{y}" width="{CARD_WIDTH}" height="{APP_HEIGHT}" rx="10"/>',
        icon(name, PAD + 18, y + 16, 24, css),
        f'<text class="title" x="{PAD + 52}" y="{y + 33}">{title}</text>',
        *code(PAD + 18, y + 68, [("code", line)]),
        f'<path class="wire" d="M{left_end + 12},{middle} H{RIGHT - 14}"/>',
        f'<path class="head" d="M{RIGHT - 19},{middle - 5} l6,5 l-6,5"/>',
        f'<g transform="translate({left_end + 30} {middle})"><g class="mail" style="animation-delay:{-1.3 * index}s">'
        '<rect x="-11" y="-8" width="22" height="16" rx="2"/><path d="M-11,-7 L0,1 L11,-7"/></g></g>',
        f'<text class="note" x="{center}" y="{middle + 26}" text-anchor="middle">{queues}</text>',
        f'<text class="note" x="{center}" y="{middle + 42}" text-anchor="middle">{more_queues}</text>',
    ]


def outcome(index, css, returned, title, symfony, laravel):
    width = (WIDTH - 2 * PAD - 3 * GAP) / 4
    x = PAD + index * (width + GAP)
    center = x + width / 2
    return [
        f'<path class="wire" d="M{center:.1f},{ROW_Y - 22} V{ROW_Y - 6}"/>',
        f'<path class="head" d="M{center - 5:.1f},{ROW_Y - 11} l5,6 l5,-6"/>',
        f'<rect class="card" x="{x:.1f}" y="{ROW_Y}" width="{width:.1f}" height="{ROW_HEIGHT}" rx="10"/>',
        f'<text class="mono" x="{x + 16:.1f}" y="{ROW_Y + 30}">{escape(returned)}</text>',
        f'<circle class="{css}" cx="{x + 21:.1f}" cy="{ROW_Y + 58}" r="5"/>',
        f'<text class="title" x="{x + 34:.1f}" y="{ROW_Y + 63}">{title}</text>',
        icon("symfony", x + 15, ROW_Y + 77, 13, "ink"),
        f'<text class="note" x="{x + 35:.1f}" y="{ROW_Y + 88}">{symfony}</text>',
        icon("laravel", x + 15, ROW_Y + 98, 13, "laravel"),
        f'<text class="note" x="{x + 35:.1f}" y="{ROW_Y + 109}">{laravel}</text>',
    ]


def main():
    left_end, rust_center = PAD + CARD_WIDTH, RIGHT + CARD_WIDTH / 2
    width = (WIDTH - 2 * PAD - 3 * GAP) / 4
    first, last = PAD + width / 2, WIDTH - PAD - width / 2
    branch_y = ROW_Y - 22
    body = [
        *(part for index, item in enumerate(APPS) for part in app(index, *item)),
        # The handler, the same for both
        f'<rect class="card" x="{RIGHT}" y="{PAD}" width="{CARD_WIDTH}" height="{RUST_HEIGHT}" rx="10"/>',
        icon("rust", RIGHT + 18, PAD + 16, 24, "ink"),
        f'<text class="title" x="{RIGHT + 52}" y="{PAD + 33}">Your handler, in Rust</text>',
        *code(RIGHT + 18, PAD + 78, RUST),
        f'<text class="note" x="{RIGHT + 18}" y="{PAD + RUST_HEIGHT - 20}">The same code for both frameworks</text>',
        # What comes next
        f'<path class="wire" d="M{rust_center},{PAD + RUST_HEIGHT} V{branch_y}"/>',
        f'<path class="wire" d="M{first:.1f},{branch_y} H{last:.1f}"/>',
        f'<text class="note" x="{PAD}" y="{branch_y - 16}">What the handler does decides what comes next</text>',
        *(part for index, item in enumerate(OUTCOMES) for part in outcome(index, *item)),
    ]
    style = f"""
    text {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Helvetica, Arial, sans-serif; fill: #1f2328; }}
    .title {{ font-size: 15px; font-weight: 600; }}
    .note {{ font-size: 13px; fill: #656d76; }}
    .mono {{ font-family: ui-monospace, Menlo, Consolas, "Liberation Mono", monospace; font-size: 13px; }}
    .comment {{ fill: #656d76; }}
    .ink {{ fill: #1f2328; }}
    .laravel {{ fill: #ff2d20; }}
    .card {{ fill: #f6f8fa; stroke: #d8dee4; }}
    .wire, .head {{ fill: none; stroke: #afb8c1; stroke-width: 1.6; stroke-linecap: round; stroke-linejoin: round; }}
    .done {{ fill: #1a7f37; }}
    .retry {{ fill: #bf8700; }}
    .failed {{ fill: #cf222e; }}
    .back {{ fill: #6a63c4; }}
    .mail rect {{ fill: #fff; stroke: #6a63c4; stroke-width: 1.6; }}
    .mail path {{ fill: none; stroke: #6a63c4; stroke-width: 1.6; stroke-linejoin: round; }}
    .mail {{ animation: ride 2.6s ease-in-out infinite; }}
    @keyframes ride {{
      0% {{ transform: translateX(0); opacity: 0; }}
      20%, 75% {{ opacity: 1; }}
      100% {{ transform: translateX({RIGHT - left_end - 66}px); opacity: 0; }}
    }}
    @media (prefers-reduced-motion: reduce) {{
      .mail {{ animation: none; transform: translateX({(RIGHT - left_end) / 2 - 30}px); }}
    }}
    @media (prefers-color-scheme: dark) {{
      text, .ink {{ fill: #e6edf3; }}
      .note, .comment {{ fill: #8b949e; }}
      .card {{ fill: #161b22; stroke: #30363d; }}
      .wire, .head {{ stroke: #484f58; }}
      .done {{ fill: #3fb950; }}
      .retry {{ fill: #d29922; }}
      .failed {{ fill: #f85149; }}
      .back {{ fill: #8f88e6; }}
      .mail rect {{ fill: #0d1117; stroke: #8f88e6; }}
      .mail path {{ stroke: #8f88e6; }}
    }}"""
    svg = (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {HEIGHT}" width="{WIDTH}" '
        f'height="{HEIGHT}" role="img" aria-label="Symfony and Laravel each dispatch onto their queue; the '
        f"Rust handler "
        f"takes the message. Ok removes it, an error retries it, reject gives it up, "
        f'and a sender sends messages back to PHP">\n'
        f"<style>{style}\n</style>\n" + "\n".join(body) + "\n</svg>\n"
    )
    (DOCS / "flow.svg").write_text(svg)


if __name__ == "__main__":
    main()
