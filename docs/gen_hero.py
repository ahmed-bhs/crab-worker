"""Draws docs/hero.svg, the crab that outruns the queue: python3 docs/gen_hero.py.

An original drawing: a crab with racing goggles, its lightning trail, and the benchmark's headline.
"""

from pathlib import Path

from lightning import STYLE, bolt, flash

DOCS = Path(__file__).parent
WIDTH, HEIGHT = 960, 210
CRAB_X, CRAB_Y = 770, 112


def trail():
    """Bolts streaming behind the crab."""
    rows = [(-34, 330, 11), (-8, 270, 8), (20, 350, 12), (42, 420, 9)]
    for index, (dy, start, jitter) in enumerate(rows):
        y = CRAB_Y + dy
        yield flash(bolt((CRAB_X - 62, y), (start + 60, y + (index - 1.5) * 9), index + 20, jitter, 11), index * 0.7)


def legs():
    """Three pairs, in two poses that alternate."""
    poses = [
        ["M-30,26 L-52,40 L-66,32", "M-14,32 L-30,54 L-48,56", "M14,32 L28,52 L20,62", "M30,26 L52,38 L60,54"],
        ["M-30,26 L-50,46 L-44,60", "M-14,32 L-20,54 L-10,62", "M14,32 L36,48 L52,44", "M30,26 L48,44 L70,40"],
    ]
    for index, pose in enumerate(poses):
        yield f'<g class="leg pose{index}">' + "".join(f'<path d="{path}"/>' for path in pose) + "</g>"


def crab():
    return [
        f'<g transform="translate({CRAB_X} {CRAB_Y})"><g class="run"><g transform="rotate(8)">',
        *legs(),
        # Claws: one thrown forward, one back
        '<path class="arm" d="M38,2 L62,-14"/><path class="arm" d="M-38,2 L-60,4"/>',
        '<path class="claw" d="M58,-12 C58,-34 78,-44 96,-36 L80,-24 L100,-20 C94,-4 70,2 58,-12 Z"/>',
        '<path class="claw" d="M-56,2 C-62,-16 -82,-22 -96,-12 L-82,-4 L-98,4 C-88,18 -66,16 -56,2 Z"/>',
        # Shell
        '<path class="shell" d="M-50,8 C-50,-26 -26,-38 0,-38 C26,-38 50,-26 50,8 '
        'C50,30 26,38 0,38 C-26,38 -50,30 -50,8 Z"/>',
        '<path class="shine" d="M-34,-14 C-26,-27 -12,-31 0,-31"/>',
        '<path class="mark" d="M-18,10 L-28,24 L-19,23 L-24,34 L-9,18 L-18,19 L-12,10 Z"/>',
        # Goggles
        '<path class="strap" d="M-46,-9 L49,-5"/>',
        '<rect class="rim" x="-9" y="-24" width="30" height="26" rx="11"/>',
        '<rect class="rim" x="21" y="-23" width="27" height="25" rx="11"/>',
        '<circle class="pupil" cx="10" cy="-11" r="5.5"/><circle class="pupil" cx="38" cy="-10" r="5.5"/>',
        '<circle class="spark" cx="12" cy="-13" r="1.8"/><circle class="spark" cx="40" cy="-12" r="1.8"/>',
        '<path class="smile" d="M14,15 C22,22 34,21 40,13"/>',
        "</g></g></g>",
    ]


def main():
    body = [
        *(
            f'<line class="wind" x1="{x}" x2="{x + length}" y1="{y}" y2="{y}" style="animation-delay:{-delay}s"/>'
            for x, length, y, delay in [(520, 90, 40, 0), (440, 60, 182, 0.3), (600, 70, 190, 0.5), (860, 60, 60, 0.2)]
        ),
        *trail(),
        *crab(),
        '<text class="hero" x="24" y="98">Up to 7&#215; faster</text>',
        '<text class="note" x="26" y="126">than the PHP worker, under the same load</text>',
    ]
    style = f"""
    text {{ font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Helvetica, Arial, sans-serif; }}
    .hero {{ font-size: 40px; font-weight: 800; font-style: italic; fill: #ce422b; }}
    .note {{ font-size: 14px; fill: #656d76; }}
    .shell, .claw {{ fill: #d9381e; stroke: #8f1d0c; stroke-width: 2.4; stroke-linejoin: round; }}
    .arm, .leg path {{ fill: none; stroke: #b02a14; stroke-width: 7; stroke-linecap: round; stroke-linejoin: round; }}
    .leg path {{ stroke-width: 5; }}
    .shine {{ fill: none; stroke: #ff8a70; stroke-width: 4; stroke-linecap: round; }}
    .mark {{ fill: #ffc83d; }}
    .strap {{ stroke: #4a1208; stroke-width: 6; }}
    .rim {{ fill: #fff; stroke: #ffb000; stroke-width: 3.6; }}
    .pupil {{ fill: #1f2328; }}
    .spark {{ fill: #fff; }}
    .smile {{ fill: none; stroke: #4a1208; stroke-width: 2.8; stroke-linecap: round; }}
    .wind {{ stroke: #afb8c1; stroke-width: 2; stroke-linecap: round; animation: wind .7s linear infinite; }}
    .run {{ animation: run .28s ease-in-out infinite alternate; }}
    .pose0, .pose1 {{ animation: step .28s steps(1) infinite; }}
    .pose1 {{ animation-delay: -.14s; }}
    @keyframes run {{ to {{ transform: translateY(-4px); }} }}
    @keyframes step {{ 0% {{ opacity: 1; }} 50% {{ opacity: 0; }} }}
    @keyframes wind {{ from {{ transform: translateX(60px); opacity: 0; }} 40% {{ opacity: .8; }}
      to {{ transform: translateX(-90px); opacity: 0; }} }}
    @media (prefers-color-scheme: dark) {{
      .hero {{ fill: #e0603f; }}
      .note {{ fill: #8b949e; }}
      .wind {{ stroke: #484f58; }}
    }}{STYLE}
    @media (prefers-reduced-motion: reduce) {{
      .run, .wind, .pose0, .pose1 {{ animation: none; }}
      .pose1 {{ display: none; }}
    }}"""
    svg = (
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {HEIGHT}" width="{WIDTH}" '
        f'height="{HEIGHT}" role="img" aria-label="A crab in racing goggles runs with a trail of lightning: '
        f'up to 7 times faster than the PHP worker, under the same load">\n'
        f"<style>{style}\n</style>\n" + "\n".join(body) + "\n</svg>\n"
    )
    (DOCS / "hero.svg").write_text(svg)


if __name__ == "__main__":
    main()
