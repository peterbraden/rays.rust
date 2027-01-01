"""Public staircases for steep ground: every flight is worked out from the rise and the run it has to fit."""
import math
from types import SimpleNamespace
import numpy as np
from .buildings import rooms
from .lakes import arc, balustrade, band, coppi, opening, STRING
from .mesh import Kit, frame
from .rng import R
from .roofs import caps
from .walls import rect, stones


def flight(rise, run, landing=.9, riser=.178):
    """Steps as (y, depth, height of tread). The last riser ends on the upper ground at y=run.

    On an easy slope the treads stop at 30 cm and the stair starts further in, after a level stretch."""
    n = max(2, math.ceil(rise / riser - 1e-9)); m = 1 if n > 18 and landing else 0; g = (run - m * landing) / (n - 1 - m); out = []; y = 0.
    if g > .3: landing = landing and 1.2; g = .3; y = run - m * landing - (n - 1 - m) * g
    start = y
    for i in range(1, n): d = landing if m and i == n // 2 else g; out.append((y, d, rise * i / n)); y += d
    return SimpleNamespace(steps=out, riser=rise / n, tread=g, comfort=2 * rise / n + g, start=start)


def steps(K, fl, w, T, mat='granite', body='gneiss', base=-.5):
    """Tread stones and the masonry below them. w may be a function of y giving both sides. T maps (across, along, up) to space along an axis-parallel direction."""
    def box(m, a, b, j=0): p, q = T(*a), T(*b); K.box(m, np.minimum(p, q), np.maximum(p, q), j)
    for y, d, z in fl.steps:
        lo, hi = w(y + d / 2) if callable(w) else (-w / 2, w / 2); cuts = [lo]
        while hi - cuts[-1] > 1.7: cuts.append(cuts[-1] + R.uniform(.8, 1.4))
        cuts.append(hi); box(body, (lo + .01, y + .02, base), (hi - .01, y + d + .01, z - .15))
        for a, b in zip(cuts, cuts[1:]):
            if d < .5: box(mat, (a + .004, y - .025, z - .165), (b - .004, y + d + .02, z + R.uniform(-.004, .004)))
            else:
                for e in range(2): box(mat, (a + .004, y - (.025 if e == 0 else -.004) + d / 2 * e, z - .165), (b - .004, y + d / 2 * (e + 1) - .004, z + R.uniform(-.004, .004)))


def handrail(K, fl, x, rise, run, h=.92):
    """Iron rail following the nosings, level over the landing."""
    F = frame((x, 0, 0), (0, 1, 0), (1, 0, 0)); P = [(y, z + h) for y, d, z in fl.steps] + [(run, rise + h)]; Q = [P[0]] + [b for a, b, c in zip(P, P[1:], P[2:]) if abs((b[1] - a[1]) / (b[0] - a[0]) - (c[1] - b[1]) / (c[0] - b[0])) > .02] + [P[-1]]
    for a, b in zip(Q, Q[1:]): K.path('iron', F, [a, b], .045, -.022, .022, wob=0); K.path('iron', F, [(a[0], a[1] - .45), (b[0], b[1] - .45)], .022, -.01, .01, wob=0)
    for y, z in P[::6] + [P[-1]]: K.path('iron', F, [(y + .06, z - h - .05), (y + .06, z + .01)], .032, -.016, .016, wob=0)


def between(sides, run, e=.2):
    """Both edges as a function of the distance climbed; sides: left below, left above, right below, right above. e goes into the walls."""
    a, b, c, d = sides; return lambda y: (a + (b - a) * y / run - e, c + (d - c) * y / run + e)


def alley(w=2.4, rise=5.8, run=9., rail=True, passage=False, sides=None):
    """Stair between two houses, which need not be parallel (sides). passage: a room bridges it on an arch."""
    K = Kit({'frame': 'serramento'}); fl = flight(rise, run); G = between(sides or (-w / 2, -w / 2, w / 2, w / 2), run, .2 if sides else 0); steps(K, fl, G if sides else w, lambda a, b, c: np.array([a, b, c], float)); K.flight = fl
    if fl.start > .05: l0, l1, r0, r1 = *G(0), *G(fl.start); K.prism('granite', [(l0, -.02), (l1, -.02), (r1, fl.start + .02), (r0, fl.start + .02)], -.4, .012, lambda a, b, d: np.array([a, b, d]))
    if rail: handrail(K, fl, min(G(0)[1], G(run)[1]) - .62 if sides else w / 2 - .42 if passage or w < 2.6 else 0, rise, run)
    if passage:
        y0, d, t = .5, 3.0, .35; lo, hi = (min(G(y0)[0], G(y0 + d)[0]), max(G(y0)[1], G(y0 + d)[1])) if sides else (-w / 2 - .05, w / 2 + .05); W = hi - lo; mid = (lo + hi) / 2; crown = rise * (y0 + d) / run + (2.55 if sides else 2.35); r = W / 2 - .28; hs = crown - r * .8; top = crown + .25 + 2.5; F = frame((mid - W / 2, y0, 0), (1, 0, 0), (0, -1, 0)); c = W / 2
        K.prism('plaster', [(0, hs - .5), (c - r, hs - .5)] + arc(c, hs, r, math.pi, 0, 17, r * .8) + [(c + r, hs - .5), (W, hs - .5), (W, crown + .25), (0, crown + .25)], -d, 0, F)
        z = crown + .25; A, B = frame((mid - W / 2, y0, z), (1, 0, 0), (0, -1, 0)), frame((mid + W / 2, y0 + d, z), (-1, 0, 0), (0, 1, 0)); tan = math.tan(math.radians(20)); out = .45; e = top + .08 - out * tan; zr = top + .08 + tan * d / 2
        for G in (A, B): K.wall('plaster', G, rect(0, 0, W, 2.5), t); opening(K, G, c, .8, .8, 1.15, 'plain')
        K.prism('wood', [(mid - W / 2 + .1, y0 + .1), (mid + W / 2 - .1, y0 + .1), (mid + W / 2 - .1, y0 + d - .1), (mid - W / 2 + .1, y0 + d - .1)], z - .02, z + .1, lambda a, b, d: np.array([a, b, d])) if sides else rooms(K, W, y0, y0 + d, z, 2.5, t); band(K, A, W, -.1, STRING); K.path('stucco', F, arc(c, hs, r + .08, 0, math.pi, 17, r * .8 + .08), .15, -.02, .035, wob=0)
        for s in (-1, 1): K.prism('plaster', [(y0, top), (y0 + d, top), (y0 + d / 2, zr - .08)], -.15, .15, frame((mid + s * (W / 2 - .16), 0, 0), (0, 1, 0), (1, 0, 0)))
        coppi(K, (mid - W / 2, y0 - out, e), (mid + W / 2, y0 - out, e), (mid + W / 2, y0 + d / 2, zr), (mid - W / 2, y0 + d / 2, zr)); coppi(K, (mid + W / 2, y0 + d + out, e), (mid - W / 2, y0 + d + out, e), (mid - W / 2, y0 + d / 2, zr), (mid + W / 2, y0 + d / 2, zr)); caps(K, 'coppo', (mid - W / 2, y0 + d / 2, zr + .11), (mid + W / 2, y0 + d / 2, zr + .11), r=.12)
    K.levels = [crown + .25, top] if passage else None; K.zr = zr if passage else 0.; K.size = (w, run); K.eaves = False; K.jut = 0; K.finish(); return K


def imperial(rise=5.8, D=9., w=3.4, lat=2.3, tread=.3, width=0.):
    """Ceremonial stair: one flight to a landing, then two along the terrace wall."""
    K = Kit(); half = rise / 2; n = math.ceil(half / .172); run = (n - 1) * tread; fl = flight(half, run, 0, .172); y0 = D - lat - run; W = max(width, 2 * (w / 2 + run + 1.)) if width else 2 * (w / 2 + run + 1.6); b = W / 2; K.flight = fl
    steps(K, fl, w, lambda a, v, c: np.array([a, y0 + v, c], float)); K.box('granite', (-w / 2, D - lat, -.5), (w / 2, D, half - .04)); stones(K, lambda a, v, d=0: np.array([-w / 2 + a, D - lat - .02 + v, half + d]), w, lat, row=.6, k='granite', ln=(.7, 1.2), d=0)
    for s in (-1, 1):
        steps(K, fl, lat, lambda a, v, c: np.array([s * (w / 2 + v), D - lat / 2 + a, half + c], float), base=-.5 - half); x = w / 2 + run; lo, hi = sorted((s * x, s * b)); K.box('gneiss', (lo, D - lat, -.5), (hi, D, rise - .12)); K.box('granite', (lo, D - lat - .05, rise - .12), (hi, D, rise))
        F = frame((w / 2, D - lat, 0), (1, 0, 0), (0, -1, 0)) if s > 0 else frame((-w / 2, D - lat, 0), (-1, 0, 0), (0, -1, 0)); e = b - w / 2; q = 0.
        while q < rise - .16:  # facing below the flight, in courses that stop under the steps
            c = min(.3, rise - .15 - q); a0 = max(0., (q + c + .2 - half) * run / half); a0 = min(a0, run); stones(K, (lambda a0, q: lambda a, v, h=0: F(a0 + a, q + v, h))(a0, q), e - a0, c, row=c, k='gneiss', ln=(.35, .75), d=.04); q += c
        r = half / run; Y = D - lat + .17; balustrade(K, (s * (w / 2 - .17), y0), (s * (w / 2 - .17), D - lat), fl.riser, rise=half - fl.riser)
        balustrade(K, (s * (w / 2 + .15), Y), (s * x, Y), half + fl.riser, rise=half - fl.riser); balustrade(K, (s * x, Y), (s * (b - .17), Y), rise, first=False)
        for v in (0,): K.box('granite', (min(s * (w / 2 - .4), s * (w / 2 + .1)), y0 - .42, -.3), (max(s * (w / 2 - .4), s * (w / 2 + .1)), y0 + .05, 1.25))
        stones(K, frame((s * w / 2, D - lat, 0) if s < 0 else (s * w / 2, y0, 0), (0, s, 0), (s, 0, 0)), run, .28, row=.28, k='gneiss', d=.02)
    for s in (-1, 1): stones(K, (lambda x0: lambda a, v, d=0: np.array([x0 + a, -.1 + v, d]))(-b if s < 0 else w / 2 + .05), b - w / 2 - .05, D - lat + .1, row=.44, k='paving', ln=(.5, 1.1), d=.005)
    stones(K, lambda a, v, d=0: np.array([-w / 2 + a, -.1 + v, d]), w, y0 + .1, row=.44, k='paving', ln=(.5, 1.1), d=.005); stones(K, frame((-b, D, 0), (1, 0, 0), (0, -1, 0)), W, rise - .02, [(-w / 2 + b, 0, w / 2 + b, half)], row=.32, k='gneiss', ln=(.35, .8), d=.04); balustrade(K, (-w / 2 - run, D + .1), (w / 2 + run, D + .1), rise)
    K.size = (W, D); K.eaves = False; K.jut = 0; K.finish(); return K


def beds(w=6., rise=5.8, D=9., n=2, sides=None):
    """Terraced plot between houses: dry walls and earth, with an anchor per bed for whoever plants it."""
    K = Kit(); h = rise / n; d = (D - .4) / n; G = between(sides or (-w / 2, -w / 2, w / 2, w / 2), D, .2 if sides else 0); up = lambda a, b, e: np.array([a, b, e]); quad = lambda y0, y1: [(G(y0)[0], y0), (G(y0)[1], y0), (G(y1)[1], y1), (G(y1)[0], y1)]
    for i in range(n):
        y = .4 + d * i; z = h * (i + 1); lo, hi = G(y); e = .5 if i == 0 else 0.; K.prism('mortar', quad(y, D + .02), h * i - (.12 if i else 1.), z - .1, up); stones(K, frame((lo, y, h * i - .1 - e), (1, 0, 0), (0, -1, 0)), hi - lo, h - .02 + e, row=.27, k='gneiss', ln=(.25, .7), d=.06)
        stones(K, lambda a, b, e=0: np.array([lo + a, y - .08 + b, z + e]), hi - lo, .42, row=.42, k='gneiss', ln=(.5, 1.1), d=.02); y1 = y + d if i < n - 1 else D + .01; K.prism('soil', quad(y + .34, y1), z - .15, z - .05, up); m = G((y + .34 + y1) / 2); K.anchors.append(dict(kind='bed', at=[round(sum(m) / 2, 3), round((y + .34 + y1) / 2, 3), round(z - .05, 3)], along=[1, 0, 0], length=round(min(G(y)[1], G(y1)[1]) - max(G(y)[0], G(y1)[0]) - .7, 2), width=round(y1 - y - .54, 2)))
    K.size = (w, D); K.eaves = False; K.jut = 0; K.finish(); return K
