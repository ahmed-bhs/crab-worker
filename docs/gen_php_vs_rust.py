"""Generates docs/php-vs-rust.svg: same load, one PHP worker vs one crab-worker worker."""

import sys

T = 7.5  # animation loop (s)
RATE = 0.25  # animation step (s)
SPEED = 8  # one animation second = 8 simulated seconds: the loop shows one minute
LOAD = 100  # messages per second
API = 0.3  # each handler waits 300 ms on an API
CONCURRENCY = 64  # Rust messages in flight
SLOTS = 8  # bars drawn for the Rust worker
EPS = 0.02

steps = [round(i * RATE, 2) for i in range(int(T / RATE) + 1)]
sim = lambda t: t * SPEED


def arrived(t):
    return int(LOAD * sim(t))


def php_done(t):
    return min(int(sim(t) / API), arrived(t))


def php_waiting(t):
    return max(arrived(t) - php_done(t) - 1, 0)


def rust_done(t):
    return max(int(LOAD * (sim(t) - API)), 0)


def pct(t):
    return f"{min(max(t / T * 100, 0), 100):.3f}%"


def step_keyframes(name, values, prop):
    frames = []
    for i, (t, v) in enumerate(values):
        if i and t > 0:
            frames.append((max(t - EPS, 0), values[i - 1][1]))
        frames.append((t, v))
    frames.append((T, values[-1][1]))
    body = " ".join(f"{pct(t)}{{{prop}:{v}}}" for t, v in frames)
    return f"@keyframes {name}{{{body}}}"


def visible_when(name, predicate):
    vals, last = [], None
    for t in steps:
        v = 1 if predicate(t) else 0
        if v != last:
            vals.append((t, v))
            last = v
    return step_keyframes(name, vals, "opacity")


def bar_keyframes(name, starts, WORK):
    starts = [x for x in starts if x < T]
    frames = [(0, 0)]
    for i, s in enumerate(starts):
        frames.append((s, 0))
        end = min(s + WORK, T)
        frames.append((max(end - EPS, s), (end - s) / WORK))
        following = starts[i + 1] if i + 1 < len(starts) else None
        if end < T and (following is None or following > end):
            frames.append((end, 0))
    if frames[-1][0] < T:
        frames.append((T, frames[-1][1]))
    body = " ".join(f"{pct(t)}{{transform:scaleX({v:.3f})}}" for t, v in frames)
    return f"@keyframes {name}{{{body}}}"


def envelope(x, y, w, h, cls, attrs=""):
    """A small envelope: body plus a V-shaped flap."""
    return (
        f'<g class="{cls}" {attrs}>'
        f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="2"/>'
        f'<path class="flap" d="M {x + 1.5} {y + 1.5} L {x + w / 2} {y + h * 0.58} L {x + w - 1.5} {y + 1.5}"/></g>'
    )


def crab(cx, cy):
    """Original little crab; its claws snap at each message."""
    out = []
    for side in (-1, 1):
        for i, dy in enumerate((-2, 5, 12)):
            out.append(
                f'<path class="crab-line" d="M {cx + side * 18} {cy + dy - 4} Q {cx + side * 30} {cy + dy - 10} {cx + side * (34 + i * 2)} {cy + dy + 4}"/>'
            )
        ax = cx + side * 34
        out.append(
            f'<path class="crab-line" d="M {cx + side * 16} {cy - 8} Q {cx + side * 26} {cy - 20} {ax} {cy - 22}"/>'
        )
        out.append(
            f'<g class="claw claw-{"l" if side < 0 else "r"}" style="transform-origin:{ax}px {cy - 22}px">'
            f'<path class="crab-fill" d="M {ax} {cy - 22} q {side * 6} -14 {side * 16} -10 q {-side * 4} 6 {-side * 14} 10 z"/></g>'
        )
        out.append(
            f'<path class="crab-fill" d="M {ax} {cy - 22} q {side * 6} 10 {side * 16} 4 q {-side * 6} -2 {-side * 16} -4 z"/>'
        )
    out.append(f'<ellipse class="crab-fill" cx="{cx}" cy="{cy}" rx="24" ry="15"/>')
    out.append(f'<path d="M {cx - 7} {cy + 3} q 7 7 14 0" class="face"/>')
    for side in (-1, 1):
        ex = cx + side * 8
        out.append(f'<line class="crab-line" x1="{ex}" y1="{cy - 12}" x2="{ex}" y2="{cy - 22}"/>')
        out.append(f'<circle cx="{ex}" cy="{cy - 24}" r="5" class="eye"/>')
        out.append(f'<circle cx="{ex + 1}" cy="{cy - 24}" r="2.2" class="pupil"/>')
    return f'<g class="crab" style="transform-origin:{cx}px {cy}px">{"".join(out)}</g>'


def elephant(cx, cy):
    """Original little elephant, carrying one message at a time."""
    out = [
        f'<rect class="ele-fill" x="{cx - 20}" y="{cy + 4}" width="9" height="16" rx="3"/>',
        f'<rect class="ele-fill" x="{cx - 4}" y="{cy + 4}" width="9" height="16" rx="3"/>',
        f'<rect class="ele-fill" x="{cx + 12}" y="{cy + 4}" width="9" height="16" rx="3"/>',
        f'<ellipse class="ele-fill" cx="{cx}" cy="{cy}" rx="26" ry="17"/>',
        f'<circle class="ele-fill" cx="{cx + 24}" cy="{cy - 8}" r="13"/>',
        f'<ellipse class="ele-ear" cx="{cx + 18}" cy="{cy - 8}" rx="7" ry="10"/>',
        f'<path class="ele-trunk" d="M {cx + 35} {cy - 4} q 10 6 6 18 q -1 4 3 4"/>',
        envelope(cx + 38, cy + 13, 16, 11, "msg-php"),
        f'<circle cx="{cx + 28}" cy="{cy - 11}" r="2" class="pupil"/>',
        f'<path class="ele-tail" d="M {cx - 26} {cy - 4} q -6 2 -6 8"/>',
    ]
    return f'<g class="elephant" style="transform-origin:{cx}px {cy + 20}px">{"".join(out)}</g>'


css = []


def value_steps(prefix, fn):
    """One text per distinct value, visible while fn(t) has that value."""
    values = sorted({fn(t) for t in steps})
    for v in values:
        css.append(visible_when(f"{prefix}{v}", lambda t, v=v: fn(t) == v))
    return values


PHP_WAITING = value_steps("pqn", php_waiting)
PHP_DONE = value_steps("pdn", php_done)
RUST_DONE = value_steps("rdn", rust_done)

# Envelopes on the belt: one more each time the backlog passes a threshold.
THRESHOLDS = [1, 5, 15, 40, 80, 150, 300, 500, 800, 1200, 1800, 2600, 3600, 4800]
for i, limit in enumerate(THRESHOLDS):
    css.append(visible_when(f"pq{i}", lambda t, limit=limit: php_waiting(t) >= limit))

# Progress bars only show activity: one cycle every 0.6 s of animation.
CYCLE = 0.6
css.append(bar_keyframes("pbar", [i * CYCLE for i in range(int(T / CYCLE) + 1)], CYCLE))
for k in range(SLOTS):
    css.append(bar_keyframes(f"rbar{k}", [k * CYCLE / SLOTS + i * CYCLE for i in range(int(T / CYCLE) + 1)], CYCLE))

css.append(visible_when("alarm", lambda t: t >= T * 0.7))
css.append(visible_when("calm", lambda t: t < T * 0.7))

fmt = lambda v: f"{v:,}"

anim = lambda name: f'style="animation-name:{name}"'

clock_steps = [round(i * RATE, 2) for i in range(int(T / RATE) + 1)]
for i, t in enumerate(clock_steps):
    css.append(visible_when(f"clk{i}", lambda x, t=t: abs(x - t) < 1e-9))


def lane(y, php):
    o = []
    kind = "php" if php else "rust"
    cy = y + 78

    # who
    o.append(elephant(78, cy - 8) if php else crab(88, cy - 2))
    o.append(
        f'<text x="88" y="{cy + 54}" text-anchor="middle" class="who who-{kind}">{"PHP" if php else "Rust"}</text>'
    )
    o.append(
        f'<text x="88" y="{cy + 72}" text-anchor="middle" class="mono note">{"messenger:consume" if php else "crab-worker"}</text>'
    )

    # queue, as a belt
    o.append(f'<text x="200" y="{cy - 34}" class="label">queue</text>')
    if php:
        for v in PHP_WAITING:
            o.append(
                f'<text x="560" y="{cy - 34}" text-anchor="end" class="count bad step" {anim(f"pqn{v}")}>{fmt(v)} waiting</text>'
            )
    else:
        o.append(f'<text x="560" y="{cy - 34}" text-anchor="end" class="count good">0 waiting</text>')
    o.append(f'<line class="belt" x1="200" y1="{cy + 12}" x2="560" y2="{cy + 12}"/>')
    for x in range(212, 560, 24):
        o.append(f'<circle class="roller" cx="{x}" cy="{cy + 17}" r="2"/>')
    for d in range(4):
        o.append(envelope(148, cy - 5, 18, 13, f"incoming msg-{kind}", f'style="animation-delay:-{d * 0.25:.2f}s"'))
    if php:
        for i in range(len(THRESHOLDS)):
            o.append(envelope(537 - i * 24, cy - 4, 20, 14, "msg-php step", anim(f"pq{i}")))
    else:
        o.append(f'<text x="380" y="{cy + 4}" text-anchor="middle" class="label">nothing piles up</text>')

    # in progress
    o.append(
        f'<text x="600" y="{cy - 34}" class="label">{"in progress · 1 at a time" if php else f"in progress · {CONCURRENCY} at a time"}</text>'
    )
    if php:
        o.append(f'<rect class="zone" x="600" y="{cy - 6}" width="170" height="16" rx="8"/>')
        o.append(f'<rect class="bar bar-php" x="600" y="{cy - 6}" width="170" height="16" rx="8" {anim("pbar")}/>')
    else:
        for k in range(SLOTS):
            yy = cy - 18 + k * 5.5
            o.append(f'<rect class="zone" x="600" y="{yy}" width="170" height="3.5" rx="1.75"/>')
            o.append(
                f'<rect class="bar bar-rust" x="600" y="{yy}" width="170" height="3.5" rx="1.75" {anim(f"rbar{k}")}/>'
            )
    o.append(f'<text x="600" y="{cy + 40}" class="note">each one waits 300 ms on the API</text>')

    # results
    prefix, values = ("pdn", PHP_DONE) if php else ("rdn", RUST_DONE)
    for v in values:
        o.append(
            f'<text x="806" y="{cy + 4}" class="big step {"bad" if php else "good"}" {anim(prefix + str(v))}>{fmt(v)}</text>'
        )
    o.append(f'<text x="806" y="{cy - 34}" class="label">handled</text>')
    o.append(f'<text x="806" y="{cy + 30}" class="label">CPU / msg</text>')
    o.append(f'<rect class="zone" x="872" y="{cy + 22}" width="68" height="8" rx="4"/>')
    o.append(f'<rect class="gauge gauge-{kind} cpu-{kind}" x="872" y="{cy + 22}" width="68" height="8" rx="4"/>')
    o.append(f'<text x="806" y="{cy + 48}" class="label">memory</text>')
    o.append(f'<rect class="zone" x="872" y="{cy + 40}" width="68" height="8" rx="4"/>')
    o.append(f'<rect class="gauge gauge-{kind} mem-{kind}" x="872" y="{cy + 40}" width="68" height="8" rx="4"/>')
    if php:
        o.append(f'<text x="806" y="{cy + 66}" class="note step" {anim("calm")}>memory keeps growing</text>')
        o.append(f'<text x="806" y="{cy + 66}" class="note alarm-text step" {anim("alarm")}>near memory_limit</text>')
    else:
        o.append(f'<text x="806" y="{cy + 66}" class="note">memory stays flat</text>')
    return "\n  ".join(o)


style = """
    :root{--bg:#fff;--border:#d8dee4;--text:#1f2328;--muted:#656d76;--zone:#eff2f5;--php:#777bb4;--php-dark:#5b5f97;--rust:#ce422b;--bad:#bf3989;--good:#1a7f37;--alarm:#cf222e}
    @media (prefers-color-scheme:dark){:root{--bg:#0d1117;--border:#30363d;--text:#e6edf3;--muted:#8b949e;--zone:#21262d;--php:#8c90c8;--php-dark:#6d71aa;--rust:#e0603f;--bad:#db61a2;--good:#3fb950;--alarm:#f85149}}
    text{font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Helvetica,Arial,sans-serif;fill:var(--text)}
    .mono{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace}
    .head{font-size:14px}
    .clock{font-size:14px;font-weight:600}
    .who{font-size:26px;font-weight:800;letter-spacing:.5px} .who-php{fill:var(--php)} .who-rust{fill:var(--rust)}
    .label{font-size:12px;fill:var(--muted)}
    .note{font-size:11px;fill:var(--muted)}
    .count{font-size:12.5px;font-weight:600}
    .big{font-size:30px;font-weight:700;font-variant-numeric:tabular-nums}
    .bad{fill:var(--bad)} .good{fill:var(--good)}
    .alarm-text{fill:var(--alarm);font-weight:600}
    .alarm-text.step{opacity:0}
    .rule{stroke:var(--border)}
    .belt{stroke:var(--border);stroke-width:2}
    .roller{fill:var(--border)}
    .zone{fill:var(--zone)}
    .msg-php{fill:var(--php)} .msg-rust{fill:var(--rust)}
    .flap{fill:none;stroke:var(--bg);stroke-width:1.3;stroke-linejoin:round;opacity:.9}
    .bar{transform-box:fill-box;transform-origin:left center;transform:scaleX(0)}
    .bar-php{fill:var(--php)} .bar-rust{fill:var(--rust)}
    .step,.bar{animation-duration:7.5s;animation-iteration-count:infinite}
    .step{opacity:0;animation-timing-function:step-end}
    .bar{animation-timing-function:linear}
    .incoming{opacity:0;transform-box:fill-box;transform-origin:center;animation:incoming 1s linear infinite}
    @keyframes incoming{0%{opacity:0;transform:translate(0,0)}25%,70%{opacity:.85}100%{opacity:0;transform:translate(52px,0)}}
    .gauge{transform-box:fill-box;transform-origin:left center}
    .gauge-php{fill:var(--bad)} .gauge-rust{fill:var(--good)}
    .cpu-php{transform:scaleX(.62)} .cpu-rust{transform:scaleX(.16)}
    .mem-php{animation:grow 7.5s linear infinite} .mem-rust{transform:scaleX(.14)}
    @keyframes grow{0%{transform:scaleX(.3);fill:var(--bad)}55%{fill:var(--bad)}75%,100%{fill:var(--alarm)}100%{transform:scaleX(1)}}
    .crab-fill{fill:var(--rust)} .crab-line{stroke:var(--rust);stroke-width:3;fill:none;stroke-linecap:round}
    .ele-fill{fill:var(--php)} .ele-ear{fill:var(--php-dark)}
    .ele-trunk{stroke:var(--php);stroke-width:7;fill:none;stroke-linecap:round}
    .ele-tail{stroke:var(--php);stroke-width:2;fill:none;stroke-linecap:round}
    .eye{fill:#fff;stroke:#1f2328;stroke-width:1} .pupil{fill:#1f2328}
    .face{fill:none;stroke:#1f2328;stroke-width:1.6;stroke-linecap:round}
    .crab{animation:bob .5s ease-in-out infinite}
    @keyframes bob{0%,100%{transform:translateY(0)}50%{transform:translateY(-2px)}}
    .claw{animation:snap .25s ease-in-out infinite} .claw-l{animation-name:snap-l}
    @keyframes snap{0%,100%{transform:rotate(0)}50%{transform:rotate(-28deg)}}
    @keyframes snap-l{0%,100%{transform:rotate(0)}50%{transform:rotate(28deg)}}
    .elephant{animation:sway 2s ease-in-out infinite}
    @keyframes sway{0%,100%{transform:rotate(-1.5deg)}50%{transform:rotate(1.5deg)}}
    @media (prefers-reduced-motion:reduce){.step,.bar,.incoming,.mem-php,.crab,.claw,.elephant{animation:none}}
"""

clock = "\n  ".join(
    f'<text x="940" y="30" text-anchor="end" class="mono clock step" {anim(f"clk{i}")}>t = {sim(t):.0f} s</text>'
    for i, t in enumerate(clock_steps)
)

doc = f"""<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 960 420" width="960" height="420" role="img" aria-labelledby="title desc">
  <title id="title">One PHP worker vs one Rust crab-worker worker under the same load</title>
  <desc id="desc">100 messages per second for one minute, each handler waits 300 ms on an API. The PHP worker handles one message at a time and its queue reaches thousands; the Rust worker handles 64 at a time in one process and its queue stays empty.</desc>
  <style>{style}
    {chr(10).join("    " + c for c in css)}
  </style>
  <text x="20" y="30" class="head"><tspan font-weight="600">One minute of the same load.</tspan> <tspan class="label">100 messages per second, each handler waits 300 ms on an HTTP API.</tspan></text>
  {clock}
  <line class="rule" x1="20" y1="46" x2="940" y2="46"/>
  {lane(56, True)}
  <line class="rule" x1="20" y1="226" x2="940" y2="226"/>
  {lane(236, False)}
  <line class="rule" x1="20" y1="396" x2="940" y2="396"/>
  <text x="20" y="413" class="note">Computed from the scenario, sped up, not a benchmark. To keep up, PHP needs about 30 worker processes, each loading the whole Symfony kernel.</text>
</svg>
"""
with open(sys.argv[1], "w") as out:
    out.write(doc)
print(len(doc))
