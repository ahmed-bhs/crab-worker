"""The crab that outruns the queue, for docs/banner.svg: an original drawing.

Racing goggles, a lightning trail, and the benchmark's headline.
"""

from lightning import bolt, flash

CRAB_X, CRAB_Y = 770, 100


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


def face():
    return [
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
    ]


def runner():
    return [
        f'<g transform="translate({CRAB_X} {CRAB_Y})"><g class="run"><g transform="rotate(8)">',
        *legs(),
        # Claws: one thrown forward, one back
        '<path class="arm" d="M38,2 L62,-14"/><path class="arm" d="M-38,2 L-60,4"/>',
        '<path class="claw" d="M58,-12 C58,-34 78,-44 96,-36 L80,-24 L100,-20 C94,-4 70,2 58,-12 Z"/>',
        '<path class="claw" d="M-56,2 C-62,-16 -82,-22 -96,-12 L-82,-4 L-98,4 C-88,18 -66,16 -56,2 Z"/>',
        # The message it took off the queue
        '<g class="held" transform="translate(104 -30) rotate(-8)">'
        '<rect x="-13" y="-9.5" width="26" height="19" rx="2"/>'
        '<path d="M-13,-8 L0,1.5 L13,-8"/></g>',
        *face(),
        "</g></g></g>",
    ]


def catcher(x, y, scale):
    """The crab standing, turned to the left, its claws up for the messages that come."""
    paths = ["M-28,28 L-48,38 L-54,58", "M-12,34 L-22,48 L-24,62", "M12,34 L22,48 L24,62", "M28,28 L48,38 L54,58"]
    return [
        f'<g transform="translate({x} {y}) scale({-scale} {scale})"><g class="wait"><g class="leg">',
        *(f'<path d="{path}"/>' for path in paths),
        "</g>",
        '<path class="arm" d="M42,0 L64,-14"/><path class="arm" d="M-42,0 L-64,-14"/>',
        *(
            f'<path class="claw" transform="translate({side * 68} -22) rotate({side * 12}) scale({side} 1)" '
            'd="M-9,9 C-22,-8 -12,-30 2,-33 L2,-14 L17,-27 C25,-10 14,12 -9,9 Z"/>'
            for side in (1, -1)
        ),
        *face(),
        "</g></g>",
    ]


def scene():
    """The whole strip: 960 wide, 190 high."""
    return [
        *(
            f'<line class="wind" x1="{x}" x2="{x + length}" y1="{y}" y2="{y}" style="animation-delay:{-delay}s"/>'
            for x, length, y, delay in [(520, 90, 30, 0), (440, 60, 168, 0.3), (600, 70, 176, 0.5)]
        ),
        *trail(),
        *runner(),
        '<text class="hero" x="24" y="92">Up to 7&#215; faster</text>',
        '<text class="caption" x="26" y="120">than the PHP worker, under the same load</text>',
    ]


STYLE = """
    .hero { font-size: 40px; font-weight: 800; font-style: italic; fill: #ce422b; }
    .shell, .claw { fill: #d9381e; stroke: #8f1d0c; stroke-width: 2.4; stroke-linejoin: round; }
    .arm, .leg path { fill: none; stroke: #b02a14; stroke-width: 7; stroke-linecap: round; stroke-linejoin: round; }
    .leg path { stroke-width: 5; }
    .shine { fill: none; stroke: #ff8a70; stroke-width: 4; stroke-linecap: round; }
    .mark { fill: #ffc83d; }
    .strap { stroke: #4a1208; stroke-width: 6; }
    .rim { fill: #fff; stroke: #ffb000; stroke-width: 3.6; }
    .pupil { fill: #1f2328; }
    .spark { fill: #fff; }
    .smile { fill: none; stroke: #4a1208; stroke-width: 2.8; stroke-linecap: round; }
    .wind { stroke: #afb8c1; stroke-width: 2; stroke-linecap: round; animation: wind .7s linear infinite; }
    .run { animation: run .28s ease-in-out infinite alternate; }
    .wait { animation: run .9s ease-in-out infinite alternate; }
    .pose0, .pose1 { animation: step .28s steps(1) infinite; }
    .pose1 { animation-delay: -.14s; }
    @keyframes run { to { transform: translateY(-4px); } }
    @keyframes step { 0% { opacity: 1; } 50% { opacity: 0; } }
    @keyframes wind { from { transform: translateX(60px); opacity: 0; } 40% { opacity: .8; }
      to { transform: translateX(-90px); opacity: 0; } }
    @media (prefers-color-scheme: dark) { .hero { fill: #e0603f; } .wind { stroke: #484f58; } }
    @media (prefers-reduced-motion: reduce) {
      .run, .wait, .wind, .pose0, .pose1 { animation: none; }
      .pose1 { display: none; }
    }"""
