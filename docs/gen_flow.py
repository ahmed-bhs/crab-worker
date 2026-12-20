"""Draws docs/flow.svg, the README's "How it fits": python3 docs/gen_flow.py.

The code on each side of the queue, then what the handler's result does to the message.
Logos from Simple Icons (CC0), in docs/icons/. Light and dark follow the reader's theme.
"""

from html import escape
from pathlib import Path

from gen_banner import icon

DOCS = Path(__file__).parent
WIDTH, HEIGHT = 960, 372
PAD = 1
CARD_WIDTH, CARD_HEIGHT = 376, 164
RIGHT = WIDTH - PAD - CARD_WIDTH
MIDDLE = CARD_HEIGHT / 2 + PAD
ROW_Y, ROW_HEIGHT, GAP = 262, 108, 14

PHP = [
    ("comment", "// Symfony"),
    ("code", "$bus->dispatch(new Sum(1, 2));"),
    ("", ""),
    ("comment", "// Laravel"),
    ("code", "Sum::dispatch(1, 2)->onQueue('rust');"),
]
RUST = [
    ("code", "async fn sum(m: Sum) -> HandlerResult {"),
    ("code", "    notify(m.a + m.b).await?;"),
    ("code", "    Ok(())"),
    ("code", "}"),
]
OUTCOMES = [
    ("done", "Ok(())", "Done", "Removed from the queue"),
    ("retry", "an error, with ?", "Retried", "With the delays set in PHP"),
    ("failed", "HandlerError::reject", "Given up", "In failed_jobs with Laravel"),
    ("back", "sender.send(..)", "Back to PHP", "For Doctrine or Eloquent"),
]


def code(x, y, lines):
    return [
        f'<text class="mono {css}" x="{x}" y="{y + 20 * index}" xml:space="preserve">{escape(line)}</text>'
        for index, (css, line) in enumerate(lines)
        if line
    ]


def card(x, title, lines):
    return [
        f'<rect class="card" x="{x}" y="{PAD}" width="{CARD_WIDTH}" height="{CARD_HEIGHT}" rx="10"/>',
        f'<text class="title" x="{x + 18}" y="{PAD + 30}">{title}</text>',
        *code(x + 18, PAD + 64, lines),
    ]


def outcome(index, css, returned, title, detail):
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
        f'<text class="note" x="{x + 16:.1f}" y="{ROW_Y + 88}">{detail}</text>',
    ]


def main():
    left_end, rust_center = PAD + CARD_WIDTH, RIGHT + CARD_WIDTH / 2
    queue_center = (left_end + RIGHT) / 2
    width = (WIDTH - 2 * PAD - 3 * GAP) / 4
    first, last = PAD + width / 2, WIDTH - PAD - width / 2
    branch_y = ROW_Y - 22
    body = [
        *card(PAD, "Your PHP app, unchanged", PHP),
        icon("symfony", left_end - 66, PAD + 14, 20, "ink"),
        icon("laravel", left_end - 38, PAD + 14, 20, "laravel"),
        # The queue
        f'<text class="title" x="{queue_center}" y="{MIDDLE - 30}" text-anchor="middle">Your queue</text>',
        f'<path class="wire" d="M{left_end + 12},{MIDDLE} H{RIGHT - 14}"/>',
        f'<path class="head" d="M{RIGHT - 19},{MIDDLE - 5} l6,5 l-6,5"/>',
        f'<g transform="translate({left_end + 30} {MIDDLE})"><g class="mail">'
        '<rect x="-11" y="-8" width="22" height="16" rx="2"/><path d="M-11,-7 L0,1 L11,-7"/></g></g>',
        f'<text class="note" x="{queue_center}" y="{MIDDLE + 32}" text-anchor="middle">Redis, RabbitMQ,</text>',
        f'<text class="note" x="{queue_center}" y="{MIDDLE + 50}" text-anchor="middle">PostgreSQL, MySQL</text>',
        *card(RIGHT, "Your handler, in Rust", RUST),
        icon("rust", WIDTH - PAD - 40, PAD + 13, 22, "ink"),
        # What comes next
        f'<path class="wire" d="M{rust_center},{PAD + CARD_HEIGHT} V{branch_y}"/>',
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
        f'height="{HEIGHT}" role="img" aria-label="PHP dispatches a message onto the queue; the Rust handler takes '
        f'it. Ok removes it, an error retries it, reject gives it up, and a sender sends messages back to PHP">\n'
        f"<style>{style}\n</style>\n" + "\n".join(body) + "\n</svg>\n"
    )
    (DOCS / "flow.svg").write_text(svg)


if __name__ == "__main__":
    main()
