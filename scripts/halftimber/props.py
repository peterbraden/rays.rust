"""Paving, water and the small things that make a village look lived in."""
import math
import numpy as np
from .buildings import ball
from .mesh import Kit, Z, frame
from .rng import N, R
from .terrain import AT, WATER, in_poly, stream_y
from .walls import leaves, stones


# ---------- paving ----------
def setts(K, C, T, hw, hl, z):
    """Rounded paving stones at C, long side across direction T. z(x, y) is the road surface."""
    m = len(C); U = np.stack([T[:, 1], -T[:, 0]], 1); an = np.linspace(0, 2 * np.pi, 8, endpoint=False) + np.pi / 8; sq = 1 / np.maximum(np.abs(np.cos(an)), np.abs(np.sin(an))) ** .75
    e = .3; H = z(*C.T); gx = (z(C[:, 0] + e, C[:, 1]) - H) / e; gy = (z(C[:, 0], C[:, 1] + e) - H) / e; V = []; up = N.uniform(-.012, .014, m); tl = N.normal(0, .045, (m, 2))
    for r, h in ((1, -.06), (.97, .012), (.7, .038), (0, .046)):
        for a, q in zip(an, sq) if r else [(0, 0)]:
            d = U * (hw * r * q * math.cos(a))[:, None] + T * (hl * r * q * math.sin(a))[:, None]; p = C + d; V.append(np.column_stack([p, H + d[:, 0] * (gx + tl[:, 0]) + d[:, 1] * (gy + tl[:, 1]) + h + up]))
    F, S = [], []
    for r in (0, 1):
        for i in range(8): F += [r * 8 + i, r * 8 + (i + 1) % 8, r * 8 + 8 + (i + 1) % 8, r * 8 + 8 + i]; S.append(4)
    for i in range(8): F += [16 + i, 16 + (i + 1) % 8, 24]; S.append(3)
    K.add('cobble', np.stack(V, 1).reshape(-1, 3), (np.array(F)[None] + 25 * np.arange(m)[:, None]).ravel(), np.tile(S, m), rnd=np.repeat(N.random(m), 25))


def paving(z, w=.215, l=.19):
    """Rows across the paved lanes; rings around the fountain on the square."""
    K = Kit(); done = []
    for lane in [q for q in AT.lanes if q.paved]:
        d = np.arange(0, lane.L, l); d = d[(lane.at(d)[0][:, 1] > -100) & (lane.at(d)[0][:, 1] < 130)]; P, T, Q = lane.at(d); n = int(lane.w / w); C, D = [], []
        for i in range(n + 1): t = -lane.w / 2 + (i + .5 * (np.arange(len(d)) % 2)) * w; C.append(P + Q * t[:, None]); D.append(T)
        C, D = np.concatenate(C), np.concatenate(D); ok = ~in_poly(*C.T, AT.square) & ~((np.abs(C[:, 1] - AT.bridge[1]) < 10.2) & (np.abs(C[:, 0] - AT.bridge[0]) > 2.28))
        for o in done: ok &= np.sqrt(np.min([((C - q) ** 2).sum(1) for q in o.P[::2]], 0)) > o.w / 2
        C, D = C[ok], D[ok]; m = len(C); setts(K, C + N.normal(0, .011, C.shape), D, N.uniform(.42, .5, m) * w, N.uniform(.42, .5, m) * l, z); done.append(lane)
    C, D = [], []
    for r in np.arange(1.9, 30, l): n = int(2 * np.pi * r / w); a = (np.arange(n) + R.random()) * 2 * np.pi / n; C.append(np.stack([AT.fountain[0] + r * np.cos(a), AT.fountain[1] + r * np.sin(a)], 1)); D.append(np.stack([np.cos(a), np.sin(a)], 1))
    C, D = np.concatenate(C), np.concatenate(D); ok = in_poly(*C.T, AT.square); C, D = C[ok], D[ok]; m = len(C); setts(K, C + N.normal(0, .011, C.shape), D, N.uniform(.42, .5, m) * w, N.uniform(.42, .5, m) * l, z); return K


def stream():
    K = Kit(); x = np.concatenate([np.arange(-420, -90, 6.), np.arange(-90, 90, 1.), np.arange(90, 421, 6.)]); y = stream_y(x); V = [(a, b + s, WATER) for a, b in zip(x, y) for s in np.linspace(-6, 6, 7)]; F = []
    for i in range(len(x) - 1):
        for j in range(6): q = i * 7 + j; F += [q, q + 7, q + 8, q + 1]
    K.add('water', V, F, [4] * (len(F) // 4)); return K


def fountain():
    K = Kit(); n = 8; oct_ = lambda r, o=.5: [(r * math.cos((i + o) * 2 * math.pi / n), r * math.sin((i + o) * 2 * math.pi / n)) for i in range(n)]; G = lambda a, b, d: np.array([a, b, d])
    K.prism('sand', oct_(2.5), -.6, .16, G); K.prism('sand', oct_(1.72), .1, .95, G); K.prism('water', oct_(1.66), .9, .965, G)
    P, Q = oct_(1.72), oct_(2.02)
    for i in range(n):
        a, b, c, d = P[i], P[(i + 1) % n], Q[(i + 1) % n], Q[i]; K.prism('sand', [a, d, c, b], .1, 1.0, G); u = np.array(c) - d; l = np.linalg.norm(u); f = frame((*d, .1), (*(u / l), 0), (u[1] / l, -u[0] / l, 0)); K.prism('stone', [(.14, .16), (l - .14, .16), (l - .14, .72), (.14, .72)], -.02, .035, f)
        e, g = np.array(P[i]) * .97, np.array(P[(i + 1) % n]) * .97; K.prism('sand', [e, np.array(Q[i]) * 1.05, np.array(Q[(i + 1) % n]) * 1.05, g], 1.0, 1.12, G)
    for r, a, b in ((.42, .9, 1.35), (.24, 1.35, 3.1), (.4, 3.1, 3.3), (.3, 3.3, 3.5)): K.prism('sand', oct_(r), a, b, G)
    ball(K, 'gold', (0, 0, 3.82), .34); K.path('gold', frame((0, 0, 4.1), (1, 0, 0), (0, -1, 0)), [(0, 0), (0, .7)], .06, -.03, .03, wob=0)
    for i in range(4):
        a = i * math.pi / 2 + .39; f = frame((0, 0, 0), (math.cos(a), math.sin(a), 0), (-math.sin(a), math.cos(a), 0)); K.path('iron', f, [(.2, 1.95), (.62, 2.0), (.72, 1.9)], .05, -.025, .025, wob=0)
        t = np.linspace(0, 1, 8); K.path('water', f, [(.72 + .42 * q, 1.88 - .92 * q * q) for q in t], .028, -.013, .013, wob=.004)
    for _ in range(3): a = R.random() * 6.3; flower_tub(K, 2.95 * math.cos(a), 2.95 * math.sin(a))
    return K


# ---------- things ----------
def barrel(K, x=0, y=0, r=.32, h=.86):
    n = 18; pr = [(z, r * (1 - .55 * (2 * z - 1) ** 2 * .38)) for z in np.linspace(0, 1, 9)]
    for i in range(n):
        V = [(x + q * math.cos(a * 2 * math.pi), y + q * math.sin(a * 2 * math.pi), z * h) for z, q in pr for a in ((i + .05) / n, (i + .95) / n)]; F = []
        for j in range(8): F += [2 * j, 2 * j + 1, 2 * j + 3, 2 * j + 2]
        K.add('wood', V, F, [4] * 8, loc=[(v[2] + i * 3, i + k % 2 * .1, 0) for k, v in enumerate(V)])
    K.prism('wood', [(r * .78 * math.cos(a), r * .78 * math.sin(a)) for a in np.linspace(0, 6.283, 18, endpoint=False)], h * .05, h * .95, lambda a, b, d: np.array([x + a, y + b, d]))
    for z in (.1, .27, .73, .9):
        q = np.interp(z, [p[0] for p in pr], [p[1] for p in pr]) + .006; V = [(x + q * math.cos(a), y + q * math.sin(a), z * h + e) for e in (-.02, .02) for a in np.linspace(0, 6.283, 24, endpoint=False)]; F = []
        for i in range(24): F += [i, (i + 1) % 24, (i + 1) % 24 + 24, i + 24]
        K.add('iron', V, F, [4] * 24)


def flower_tub(K, x=0, y=0):
    G = lambda a, b, d: np.array([x + a, y + b, d]); K.prism('wood', [(.3 * math.cos(a), .3 * math.sin(a)) for a in np.linspace(0, 6.283, 14, endpoint=False)], -.1, .42, G); K.prism('soil', [(.26 * math.cos(a), .26 * math.sin(a)) for a in np.linspace(0, 6.283, 14, endpoint=False)], .3, .425, G); K.anchors.append(dict(kind='tub', at=[x, y, .42], radius=.26))


def bench(K):
    K.box('wood', (-.8, -.2, .42), (.8, .2, .48), .006)
    for q in (-.6, .6): K.box('wood', (q - .05, -.17, -.15), (q + .05, .17, .42), .006)


def log(K, F, a, b, r, d0, d1):
    n = 9; t = R.random(); K.prism('bark', [(a + r * R.uniform(.9, 1.05) * math.cos((i + t) * 6.283 / n), b + r * math.sin((i + t) * 6.283 / n)) for i in range(n)], d0, d1, F); K.prism('wood', [(a + r * .84 * math.cos((i + t) * 6.283 / n), b + r * .84 * math.sin((i + t) * 6.283 / n)) for i in range(n)], d1 - .02, d1 + .004, F)


def woodpile(K, w=2.2, h=1.25):
    F = frame((-w / 2, 0, 0), (1, 0, 0), (0, -1, 0)); y = .08; row = 0
    while y < h:
        x = .1 + (row % 2) * .09
        while x < w - .08: log(K, F, x, y + R.uniform(-.01, .01), R.uniform(.075, .098), -.2, .2 + R.uniform(-.03, .04)); x += .185
        y += .155; row += 1
    for x in (0, w): K.path('timber', F, [(x, -.2), (x, h + .1)], .08, -.05, .05)


def wheel(K, c, r, u=(1, 0, 0), n=(0, -1, 0), spokes=10):
    F = frame(c, u, n); ring = lambda q: [(q * math.cos(t), q * math.sin(t)) for t in np.linspace(0, 2 * math.pi, 25)]; K.path('wood', F, ring(r - .05), .1, -.04, .04, wob=0); K.path('iron', F, ring(r + .008), .018, -.045, .045, wob=0)
    for i in range(spokes): t = i * 2 * math.pi / spokes; K.path('wood', F, [(.08 * math.cos(t), .08 * math.sin(t)), ((r - .06) * math.cos(t), (r - .06) * math.sin(t))], .05, -.025, .025, wob=0)
    K.prism('wood', [(.12 * math.cos(t), .12 * math.sin(t)) for t in np.linspace(0, 6.283, 10, endpoint=False)], -.13, .13, F)


def hay_cart(K):
    for sy in (-.72, .72):
        for x in (-.85, .95): wheel(K, (x, sy, .52 if x > 0 else .45), .52 if x > 0 else .45)
    K.box('wood', (-1.4, -.5, .72), (1.5, .5, .8), .008)
    for sy in (-1, 1):
        F = frame((-1.5, sy * .55, .8), (1, 0, 0), (0, sy, 0))
        for b, t in ((.05, .08), (.75, .07)): K.path('wood', F, [(0, b), (3.1, b)], t, sy * 0, .05, wob=0)
        for a in np.linspace(.1, 3, 9): K.path('wood', F, [(a, 0), (a, .8)], .045, -.03, .02, wob=0)
    for sy in (-.32, .32): K.path('wood', frame((-1.4, sy, 0), (-1, 0, 0), (0, 1, 0)), [(0, .75), (2.3, .25)], .07, -.035, .035)
    P = N.uniform(-1, 1, (9000, 3)); P = P[(P ** 2).sum(1) < 1] * [1.5, .62, .75] + [.05, 0, 1.15]; leaves(K, 'straw', P, .085)


def crate(K, x=0, y=0, w=.55, fill=True):
    for z in (.04, .17, .3):
        for sy in (-1, 1): K.path('wood', frame((x - w / 2, y + sy * .19, 0), (1, 0, 0), (0, sy, 0)), [(0, z), (w, z)], .1, 0, .018, wob=0)
        for sx in (-1, 1): K.path('wood', frame((x + sx * w / 2, y - .19, 0), (0, 1, 0), (sx, 0, 0)), [(0, z), (.38, z)], .1, -.018, 0, wob=0)
    if fill:
        K.box('straw', (x - w / 2 + .03, y - .17, .1), (x + w / 2 - .03, y + .17, .3))


def stall(K, cloth):
    for x in (-1.3, 1.3):
        for y, h in ((-.85, 2.1), (.85, 2.6)): K.box('wood', (x - .045, y - .045, -.2), (x + .045, y + .045, h), .004)
    K.box('wood', (-1.35, -.8, .78), (1.35, .25, .84), .006)
    for x in (-1.2, 1.2): K.box('wood', (x - .04, -.7, -.2), (x + .04, .15, .78), .004)
    n = 12; sag = lambda a, t: 2.62 - .5 * t - .05 * math.sin(math.pi * (a / n * 4 % 1)) - .09 * math.sin(math.pi * t)
    for i in range(n):
        x0, x1 = -1.5 + 3 * i / n, -1.5 + 3 * (i + 1) / n; V = [(x, 1.05 - 2.15 * t, sag(i + k, t)) for t in np.linspace(0, 1, 7) for k, x in ((0, x0), (1, x1))] + [(x, -1.12, sag(i + k, 1) - .2 + .05 * (k == 9)) for k, x in ((0, x0), (1, x1))]; F = []
        for j in range(7): F += [2 * j, 2 * j + 1, 2 * j + 3, 2 * j + 2]
        K.add(cloth if i % 2 else 'linen', V, F, [4] * 7)
    M = K.M
    for x in np.linspace(-1.0, 1.0, 4): K.M = M.copy(); K.M[2, 3] += .84; crate(K, x, -.3); K.M = M
    crate(K, 1.75, -.5); crate(K, -1.8, .1, fill=False)


def fence_panel(K, w=2.):
    F = frame((0, 0, 0), (1, 0, 0), (0, -1, 0))
    for y in (.3, .75): K.path('wood', F, [(0, y), (w, y)], .07, -.03, .0, wob=.004)
    for i in range(13): x = (i + .5) * w / 13; h = R.uniform(.92, 1.0); K.prism('wood', [(x - .038, -.15), (x + .038, -.15), (x + .038, h - .06), (x, h), (x - .038, h - .06)], .0, .022, F)
    K.box('wood', (-.05, -.03, -.4), (.05, .07, 1.02), .004)


def gravestone(K):
    w = R.uniform(.45, .65); h = R.uniform(.8, 1.15); t = np.linspace(0, math.pi, 9); K.prism('stone', [(-w / 2, -.4), (w / 2, -.4)] + [(w / 2 * math.cos(a), h - w / 2 + w / 2 * math.sin(a)) for a in t], -.08, .08, frame((0, 0, 0), (1, 0, 0), (0, -1, 0)))


def mill_wheel(K, r=2.35, w=1.1):
    """Undershot wheel, axle along Y, centred at the origin."""
    n = 16
    for y in (-w / 2, w / 2):
        F = frame((0, y, 0), (1, 0, 0), (0, -1, 0)); K.path('timber', F, [((r - .2) * math.cos(t), (r - .2) * math.sin(t)) for t in np.linspace(0, 2 * math.pi, 33)], .3, -.05, .05, wob=0)
        for i in range(8): t = i * math.pi / 4; K.path('timber', F, [(0, 0), ((r - .2) * math.cos(t), (r - .2) * math.sin(t))], .15, -.04, .04, wob=0)
    for i in range(n): t = i * 2 * math.pi / n; u = np.array([math.cos(t), 0, math.sin(t)]); v = np.array([-math.sin(t), 0, math.cos(t)]); K.prism('wood', [(r - .52, -w / 2), (r + .06, -w / 2), (r + .06, w / 2), (r - .52, w / 2)], -.03, .03, lambda a, b, d: u * a + np.array([0, b, 0]) + v * d)
    K.prism('timber', [(.17 * math.cos(t), .17 * math.sin(t)) for t in np.linspace(0, 6.283, 12, endpoint=False)], -1.5, 1.0, frame((0, 0, 0), (1, 0, 0), (0, -1, 0)))


def dry_wall(K, P, z, h=1.15, t=.5, top=None):
    """Field-stone wall along points P, stepping with the ground. top sets a level crown, for a terrace."""
    for a, b in zip(P[:-1], P[1:]):
        a, b = np.array(a, float), np.array(b, float); L = np.linalg.norm(b - a); u = (b - a) / L; n = np.array([u[1], -u[0]]); g = [float(z(*(q + n * o))) for q in (a, b) for o in (-1.6, 0, 1.6)] if top else [float(z(*a)), float(z(*b))]; z0 = min(g) - .4; H = (max(top, max(g) + .45) if top else max(g) + h) - z0
        c = lambda q, s: (*(a + n * s * t / 2 + u * q), z0)
        K.prism('mortar', [(0, 0), (L, 0), (L, H), (0, H)], -t, 0, frame(c(0, 1), (*u, 0), (*n, 0))); stones(K, frame(c(0, 1), (*u, 0), (*n, 0)), L, H, row=.24, ln=(.25, .6), d=.05); stones(K, frame(c(L, -1), (*-u, 0), (*-n, 0)), L, H, row=.24, ln=(.25, .6), d=.05)
        K.prism('sand', [(0, H), (L, H), (L, H + .1), (0, H + .1)], -t - .07, .07, frame(c(0, 1), (*u, 0), (*n, 0)))


# ---------- Weinland ----------
def trough(K, w=2.9, l=1.5, h=.72):
    """Fountain: a large stone trough with a square pillar and iron spout."""
    a, b, t = w / 2, l / 2, .16; K.box('sand', (-a - .25, -b - .25, -.6), (a + .25, b + .55, .06), .006)
    for lo, hi in (((-a, -b, .05), (a, -b + t, h)), ((-a, b - t, .05), (a, b, h)), ((-a, -b + t, .05), (-a + t, b - t, h)), ((a - t, -b + t, .05), (a, b - t, h))): K.box('sand', lo, hi, .004)
    K.box('water', (-a + t, -b + t, .1), (a - t, b - t, h - .09)); K.box('sand', (-.24, b + .02, -.4), (.24, b + .5, 1.95), .006); K.box('sand', (-.31, b - .05, 1.95), (.31, b + .57, 2.1), .006); K.prism('sand', [(.31, 2.1), (-.31, 2.1), (0, 2.42)], -.31, .31, frame((0, b + .26, 0), (1, 0, 0), (0, -1, 0)))
    F = frame((0, b, 0), (0, -1, 0), (1, 0, 0)); K.path('iron', F, [(-.05, 1.5), (.5, 1.47), (.58, 1.38)], .05, -.025, .025, wob=0); K.path('water', F, [(.58 + .1 * q, 1.36 - .74 * q * q) for q in np.linspace(0, 1, 7)], .03, -.014, .014, wob=.003)
    for x in (-.5, .5): K.path('iron', frame((x, 0, 0), (0, 1, 0), (1, 0, 0)), [(-b, h + .01), (b, h + .01)], .03, -.02, .02, wob=0)


def dung_heap(K, w=2.6, l=2.2):
    """Miststock: a neat square stack inside a low plank border."""
    for x, y, s, t in ((0, -l / 2, w, .05), (0, l / 2, w, .05), (-w / 2, 0, .05, l), (w / 2, 0, .05, l)): K.box('wood', (x - s / 2, y - t / 2, -.2), (x + s / 2, y + t / 2, .3), .006)
    K.box('dung', (-w / 2 + .1, -l / 2 + .1, 0), (w / 2 - .1, l / 2 - .1, .85), .05); n = 5200; f = N.integers(0, 5, n); P = N.uniform(-.5, .5, (n, 3)) * [w - .16, l - .16, .9] + [0, 0, .45]
    P[f == 0, 2] = .87; P[f == 1, 0] = w / 2 - .08; P[f == 2, 0] = -w / 2 + .08; P[f == 3, 1] = l / 2 - .08; P[f == 4, 1] = -l / 2 + .08; leaves(K, 'dung', P + N.normal(0, .025, (n, 3)), .06)


def tree_bench(K, r=1.25):
    """Round bench about a tree trunk."""
    n = 10
    for i in range(n):
        a, b = 2 * math.pi * i / n, 2 * math.pi * (i + 1) / n
        for q in (r - .3, r - .1, r + .1): K.prism('wood', [(e * math.cos(t), e * math.sin(t)) for e, t in ((q, a + .01), (q + .18, a + .01), (q + .18, b - .01), (q, b - .01))], .42, .47, lambda x, y, d: np.array([x, y, d]))
        K.box('wood', (r * math.cos(a) - .05, r * math.sin(a) - .05, -.3), (r * math.cos(a) + .05, r * math.sin(a) + .05, .42), .004)


def steps(K, w=1.8, n=3):
    """Free-standing stone steps against a front door, rising towards +Y."""
    for i in range(n): K.box('sand', (-w / 2 - .16 * (n - 1 - i), -.32 * (n - i), -.6), (w / 2 + .16 * (n - 1 - i), 0, .16 * i - .1), .006)
