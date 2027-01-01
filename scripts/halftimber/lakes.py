"""Architecture of the Ticino and north Italian lakes: arcaded town houses, villa, Lombard Romanesque church.

Sources: ISOS 4017 (Morcote: arcaded lake front, loggias, sgraffito bands, coppi roofs) and the Canton of Ticino's guide
to building colours (ochre and pink fronts, pale surrounds, brown shutters kept subordinate).
"""
import math
import numpy as np
from .buildings import arch_holes, ball, rooms, voussoirs
from .mesh import Kit, Z, fan, frame, inset, skin
from .rng import N, R
from .roofs import caps, tiles
from .walls import rect, stones, window

pi = math.pi
arc = lambda cx, z, r, a=0., b=pi, n=17, ry=None: [(cx + r * math.cos(t), z + (ry or r) * math.sin(t)) for t in np.linspace(a, b, n)]


# ---------- elements ----------
def lathe(K, mat, c, prof, n=18):
    """Turned piece from a profile of (radius, height)."""
    t = np.arange(n) * 2 * pi / n; K.loft(mat, [np.column_stack([c[0] + r * np.cos(t), c[1] + r * np.sin(t), np.full(n, c[2] + z)]) for r, z in prof], fan(np.arange(n), [n]))


def column(K, x, y, z0, z1, r=.17):
    """Tuscan column in granite."""
    h = z1 - z0; K.box('granite', (x - r * 1.45, y - r * 1.45, z0), (x + r * 1.45, y + r * 1.45, z0 + .1)); q = lambda s: r * (1 - .16 * max(0, s - .3) ** 1.3 / .63)
    base = [(r * 1.38, .1), (r * 1.42, .13), (r * 1.38, .165), (r * 1.14, .175), (r * 1.1, .2)]; shaft = [(q(s), .2 + (h - .47) * s) for s in np.linspace(0, 1, 9)]; e = h - .27; cap = [(q(1) * 1.14, e + .005), (q(1) * 1.14, e + .035), (q(1), e + .04), (q(1), e + .1), (q(1) * 1.12, e + .11), (r * 1.3, e + .17), (r * 1.33, e + .185)]
    lathe(K, 'turned', (x, y, z0), base + shaft + cap, 22); K.box('granite', (x - r * 1.42, y - r * 1.42, z1 - .09), (x + r * 1.42, y + r * 1.42, z1))


def moulding(K, mat, plan, z, prof):
    """Run a closed profile of (outward, height) round a counter-clockwise plan, mitred at the corners."""
    P = np.array(plan, float); m = len(P); V = np.concatenate([np.column_stack([inset(P, -o), np.full(m, z + h)]) for o, h in prof]); k = len(prof); F = []
    for a in range(k):
        b = (a + 1) % k
        for i in range(m): j = (i + 1) % m; F += [(a * m + i, a * m + j, b * m + j), (a * m + i, b * m + j, b * m + i)]
    K[mat].add(V, F, M=K.M, closed=True)


def band(K, F, w, z, prof, mat='stucco', a=0.):
    """The same along one wall, from a to w."""
    K.prism(mat, prof, a, w, lambda o, h, d: F(d, z + h, o))


STRING = [(-.03, 0), (.035, 0), (.05, .03), (.05, .09), (.085, .12), (.085, .16), (-.03, .18)]
CORNICE = [(-.05, 0), (.05, 0), (.06, .08), (.14, .17), (.16, .22), (.34, .25), (.34, .36), (.4, .43), (.42, .5), (-.05, .53)]


def arcade(K, F, w, n, h, crown, support='pier', t=.45, s=.62, end=None, z0=0., mat='plaster', low=1., trim=True):
    """Wall on n arches. Piers run down to z0; with columns the wall rests on them. low < 1 flattens the arch.

    Returns [(centre, half width)], spring height."""
    e = end if end is not None else s; b = (w - 2 * e + s) / n; o = b - s; r = o / 2; hs = crown - r * low; C = [e - s / 2 + b * (i + .5) for i in range(n)]; P = [(0, z0)]
    for i, c in enumerate(C):
        foot = z0 if support == 'pier' or i == 0 else hs; P += [(c - r, foot)] if foot < hs else []; P += arc(c, hs, r, pi, 0, 19, r * low); foot = z0 if support == 'pier' or i == n - 1 else hs; P += [(c + r, foot)] if foot < hs else []
    P += [(w, z0), (w, h), (0, h)]; K.wall(mat, F, P, t); u, m = F(1, 0, 0) - F(0, 0, 0), F(0, 0, 1) - F(0, 0, 0)
    if support == 'column':
        for c in C[:-1]: p = F(c + r + s / 2, 0, -t / 2); column(K, p[0], p[1], p[2] + z0, p[2] + hs, min(s, t) * .37)
    if trim:
        for c in C:
            K.path('stucco', F, arc(c, hs, r + .075, 0, pi, 19, r * low + .075), .15, -.02, .035, wob=0); K.prism('stucco', [(c - .09, hs + r * low - .02), (c + .09, hs + r * low - .02), (c + .13, hs + r * low + .24), (c - .13, hs + r * low + .24)], -.02, .07, F)
        if support == 'pier':
            for a, b_ in [(0, C[0] - r)] + [(p + r, q - r) for p, q in zip(C, C[1:])] + [(C[-1] + r, w)]:
                q = lambda x, y, d: F(x, y, d); K.prism('granite', rect(a - .02, z0, b_ + .02, z0 + .75), -t - .02, .03, F); K.prism('stucco', rect(a - .035, hs - .13, b_ + .035, hs), -t - .03, .045, F)
        else:
            for a, b_ in ((0, C[0] - r), (C[-1] + r, w)): K.prism('stucco', rect(a - .03, hs - .13, b_ + .03, hs), -t - .03, .045, F)
    return [(c, r) for c in C], hs


def groin_vault(K, x0, y0, x1, y1, hs, rise, m=17):
    """Cross vault over one bay, seen from below."""
    a = np.linspace(-1, 1, m); X, Y = np.meshgrid(a, a); H = lambda q: np.sqrt(np.clip(1 - q * q, 0, 1)); V = np.stack([x0 + (X + 1) / 2 * (x1 - x0), y0 + (Y + 1) / 2 * (y1 - y0), hs + rise * np.maximum(H(X), H(Y))], -1).reshape(-1, 3)
    r, c = (q.ravel() for q in np.mgrid[:m - 1, :m - 1]); i = (r * m + c)[:, None]; s = ((r < m // 2) == (c < m // 2))[:, None]; K['lime'].add(V, np.concatenate([np.where(s, i + [0, m + 1, 1], i + [0, m, 1]), np.where(s, i + [0, m, m + 1], i + [1, m, m + 1])]), M=K.M)


def leaf(K, F, w, h):
    """One louvred shutter leaf in its own frame: hinge at a=0."""
    for a in (.035, w - .035): K.path('persiana', F, [(a, 0), (a, h)], .07, 0, .036, wob=0)
    mid = h * .42
    for z, q in ((.05, .1), (mid, .08), (h - .045, .09)): K.path('persiana', F, [(.07, z), (w - .07, z)], q, .003, .033, wob=0)
    V, k = [], 0
    for lo, hi in ((.1, mid - .04), (mid + .04, h - .09)):
        for z in np.arange(lo + .012, hi - .02, .044): V += [F(a, z + dz, d) for a in (.066, w - .066) for dz, d in ((0, .034), (.008, .034), (.052, .003), (.044, .003))]; k += 1
    f = np.array([0, 1, 5, 0, 5, 4, 1, 2, 6, 1, 6, 5, 2, 3, 7, 2, 7, 6, 3, 0, 4, 3, 4, 7, 0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7]).reshape(-1, 3); K['persiana'].add(V, (f[None] + 8 * np.arange(k)[:, None, None]).reshape(-1, 3), M=K.M, closed=True)
    for z in (.22, h - .25): K.path('iron', F, [(-.03, z), (w * .3, z)], .03, .036, .042, wob=0)


def shutters(K, F, a, b, c, d, face=.05):
    """A pair of leaves: mostly folded back, some ajar or closed."""
    O = F(0, 0, 0); u = F(1, 0, 0) - O; n = F(0, 0, 1) - O; w = (c - a) / 2; k = R.random(); base = 176 if k < .74 else R.uniform(95, 150) if k < .88 else 0
    for s, x in ((1, a), (-1, c)):
        ang = base if base < 170 else base - R.uniform(0, 5); ang = 176 if 0 < base < 170 and R.random() < .4 else ang; t = math.radians(ang)
        if ang == 0: G = frame(F(x, b, -.045), u * s, n)
        else: G = frame(F(x, b, face), u * s * math.cos(t) + n * math.sin(t), -(n * math.cos(t) - u * s * math.sin(t)))
        leaf(K, G, w - .006, d - b)


def surround(K, F, a, b, c, d, kind='frame'):
    """Stucco window surround. kinds: plain, frame, hood, triangle, segment."""
    m = 'stucco'; q = .13; K.prism(m, rect(a - q, b, a, d), -.03, .03, F); K.prism(m, rect(c, b, c + q, d), -.03, .03, F); K.prism(m, rect(a - q, d, c + q, d + q), -.03, .032, F)
    if b > .3: K.prism('granite', rect(a - q - .06, b - .1, c + q + .06, b), -.2, .11, F)
    if kind == 'plain': return
    K.path(m, F, [(a - q - .012, b), (a - q - .012, d + q + .012), (c + q + .012, d + q + .012), (c + q + .012, b)][1:3], .035, -.01, .05, wob=0)
    if b > .3 and kind != 'frame': [K.prism(m, [(-.02, -.1), (.09, -.1), (.07, -.2), (.03, -.27), (-.02, -.3)], x - .05, x + .05, lambda o, h, e: F(e, b + h, o)) for x in (a - .05, c + .05)]
    if kind == 'frame': return
    z = d + q + .15; K.prism(m, rect(a - q, d + q, c + q, z), -.03, .02, F); band(K, F, c + q + .12, z, [(-.03, 0), (.06, 0), (.08, .04), (.16, .06), (.16, .1), (.18, .13), (-.03, .14)], a=a - q - .12); z += .13; l, r, x = a - q - .1, c + q + .1, (a + c) / 2
    if kind == 'triangle':
        h = (r - l) * .21; K.prism(m, [(l, z), (r, z), (x, z + h)], -.03, .05, F); K.path(m, F, [(l - .02, z + .03), (x, z + h + .03)], .075, -.03, .17, wob=0); K.path(m, F, [(r + .02, z + .03), (x, z + h + .03)], .075, -.03, .168, wob=0)
    if kind == 'segment':
        w = (r - l) / 2; h = w * .42; q_ = (w * w + h * h) / 2 / h; t = math.asin(w / q_); P = arc(x, z + h - q_, q_, pi / 2 - t, pi / 2 + t, 15); K.prism(m, [(l, z)] + [(r, z)] + P[1:-1], -.03, .05, F); K.path(m, F, [(p, y + .03) for p, y in P], .075, -.03, .17, wob=0)


def opening(K, F, x, z, w, h, kind='frame', shut=True, rows=None):
    """Window or French window centred on x."""
    a, b, c, d = x - w / 2, z, x + w / 2, z + h; window(K, F, a, b, c, d, deep=True, rows=rows or max(2, int(round(h / .45)))); surround(K, F, a, b, c, d, kind)
    if shut: shutters(K, F, a, b, c, d)


def railing(K, F, a, c, z, dep, h=1.0, belly=.09):
    """Wrought-iron balcony rail round three sides; the bars swell outwards."""
    O = F(0, 0, 0); u = F(1, 0, 0) - O; n = F(0, 0, 1) - O; prof = [(0, .07), (belly * .55, .14), (belly, .27), (belly * .8, .42), (belly * .2, .62), (0, .74), (0, h)]
    for y, w, e in ((.07, .03, 0), (.74, .022, 0), (h, .05, .008)):
        K.path('iron', frame(F(0, z, dep), u, n), [(a, y), (c, y)], w, -.02, .02, wob=0)
        for x in (a, c): K.path('iron', frame(F(x, z, 0), n, u), [(.02, y), (dep, y)], w, -.02, .02, wob=0)
    m = int((c - a) / .115)
    for i in range(m + 1): K.path('iron', frame(F(a + (c - a) * i / m, z, dep), n, u), prof, .015, -.0075, .0075, wob=0)
    m = max(2, int(dep / .115))
    for s, x in ((-1, a), (1, c)):
        for i in range(1, m): K.path('iron', frame(F(x, z, dep * i / m), u * s, n), prof, .015, -.0075, .0075, wob=0)
    for i in range(int((c - a) / .23)):  # ring frieze
        x = a + .115 + .23 * i; K.path('iron', frame(F(x, z + .87, dep), u, n), arc(0, 0, .072, 0, 2 * pi, 13), .012, -.006, .006, wob=0)


def balcony(K, F, a, c, z, dep=.95):
    """Granite slab on scrolled corbels."""
    K.prism('granite', rect(a - .06, z - .13, c + .06, z), -.2, dep + .06, F); K.prism('granite', rect(a - .02, z - .19, c + .02, z - .13), -.05, dep + .01, F); n = max(2, int(round((c - a) / 1.5)) + 1)
    P = [(-.05, 0), (dep * .82, 0), (dep * .86, -.07), (dep * .78, -.14), (dep * .62, -.15), (dep * .45, -.2), (dep * .3, -.31), (dep * .22, -.42), (dep * .1, -.5), (-.05, -.52)]
    for i in range(n): x = a + .16 + (c - a - .32) * i / (n - 1); K.prism('carvedstone', P, x - .08, x + .08, lambda o, h, e: F(e, z - .19 + h, o))
    railing(K, F, a, c, z, dep)


def balustrade(K, p, q, z, h=.95, mat='turned', posts=True, rise=0., first=True):
    """From p to q; rise lifts the far end, for stairs."""
    p, q = np.array(p, float), np.array(q, float); L = np.linalg.norm(q - p); u = (q - p) / L; n = np.array([u[1], -u[0]]); F0 = frame((*p, z), (*u, 0), (*n, 0)); F = lambda a, b, d=0: F0(a, b + a * rise / L, d)
    K.prism('granite', rect(0, 0, L, .12), -.13, .13, F); K.prism('granite', rect(0, h - .13, L, h), -.15, .15, F); k = max(1, int(round(L / 2.2))); s = h - .25; prof = [(.055, 0), (.055, .05), (.035, .07), (.045, .1), (.072, .2), (.075, .27), (.055, .4), (.034, .56), (.032, .62), (.05, .65), (.05, .7)]
    for i in range(k + 1):
        if posts and (i or first): K.prism('granite', rect(max(L * i / k - .14, -.14), 0, min(L * i / k + .14, L + .14), h + .02), -.17, .17, F)
    m = int(L / .2)
    for i in range(m):
        a = L * (i + .5) / m
        if min(abs(a - L * j / k) for j in range(k + 1)) > .2: c = F(a, .12, 0); lathe(K, mat, c, [(r, y * s / .7) for r, y in prof], 10)


# ---------- roofs ----------
def coppi(K, A, B, C, D, w=.225, ex=.33, t=.07):
    """Roof face of loose barrel tiles: channels below, covers above. Level eave A-B, level top D-C."""
    A, B, C, D = (np.array(p, float) for p in (A, B, C, D)); L = np.linalg.norm(B - A); u = (B - A) / L; up = D - A; up -= u * (up @ u); S = np.linalg.norm(up); v = up / S; n = np.cross(u, v); n = n if n[2] > 0 else -n; d0, c1 = (D - A) @ u, (C - A) @ u; k = int(round(L / w)); w = L / k; m = 7; th = np.linspace(0, pi, m)
    for cover in (0, 1):
        a = (np.arange(k + (1 - cover)) + (.5 if cover else 0)) * w; s = np.arange(int(S / ex) + 1) * ex - .03; a, s = (q.ravel() for q in np.meshgrid(a, s)); f = np.clip((s + ex * .7) / S, 0, 1); ok = (a > d0 * f - .02) & (a < L + (c1 - L) * f + .02) & (s < S - .08); a, s = a[ok], s[ok]; c = len(a)
        ln = np.minimum(.45, S - s + .02); a = a + N.normal(0, .007, c); lift = N.uniform(0, .01, c); sk = N.normal(0, .012, c); r1, r0 = (.088, .073) if cover else (.078, .096); V = []; th = th if np.cross(u, v) @ n < 0 else th[::-1]
        for e, r in ((0, r1), (1, r0)):
            for x in th: y = (math.sin(x) * r * .92 + .045 + (.03 if e == 0 else .0)) if cover else (.075 - math.sin(x) * r * .8 + (.022 if e == 0 else 0)); V.append(A + u * (a + math.cos(x) * r + sk * e)[:, None] + v * (s + ln * e)[:, None] + n * (y + lift)[:, None])
        g = .015
        for q in (0, g):
            for x in th: y = (math.sin(x) * (r1 - q) * .92 + .075) if cover else (.097 - math.sin(x) * (r1 - q) * .8); V.append(A + u * (a + math.cos(x) * (r1 - q))[:, None] + v * s[:, None] + n * (y + lift)[:, None])
        F = [(i, i + 1, m + i + 1, m + i) for i in range(m - 1)] + [(2 * m + i, 3 * m + i, 3 * m + i + 1, 2 * m + i + 1) for i in range(m - 1)]; K.add('coppo', np.stack(V, 1).reshape(-1, 3), (np.array(F).ravel()[None] + 4 * m * np.arange(c)[:, None]).ravel(), [4] * (len(F) * c), rnd=np.repeat(N.random(c), 4 * m))
    deck(K, A, B, C, D, n, t)


def deck(K, A, B, C, D, n, t, mat='wood'):
    P = [A, B, C, D] if np.linalg.norm(C - D) > .05 else [A, B, C]; m = len(P); F = list(range(m)) + list(range(2 * m - 1, m - 1, -1)); Q = [m, m]
    for i in range(m): j = (i + 1) % m; F += [i, i + m, j + m, j]; Q.append(4)
    K.add(mat, [p + n * .01 for p in P] + [p - n * t for p in P], F, Q, closed=True)


def slabs(K, A, B, C, D):
    """Roof face of split stone slabs (piode)."""
    A, B, C, D = (np.array(p, float) for p in (A, B, C, D)); L = np.linalg.norm(B - A); u = (B - A) / L; up = D - A; up -= u * (up @ u); S = np.linalg.norm(up); v = up / S; n = np.cross(u, v); n = n if n[2] > 0 else -n; d0, c1 = (D - A) @ u, (C - A) @ u
    for k, off in ((0, 0), (1, .03)): tiles(K, 'piode', lambda x, s: A + x[:, None] * u + s[:, None] * v + n * off, lambda s: (d0 * min(s / S, 1), L + (c1 - L) * min(s / S, 1)), S - .06, w=.42 + .06 * k, ex=.27, ln=.5, flat=True)
    deck(K, A, B, C, D, n, .1)


def eaves(K, p, q, z, out, tan, mat='timber', step=.55, gutter=True):
    """Rafter tails and gutter under an overhang along the wall line p-q (outward to the right of p-q)."""
    p, q = np.array(p, float), np.array(q, float); L = np.linalg.norm(q - p); u = (q - p) / L; n = np.array([u[1], -u[0]]); k = max(2, int(L / step))
    for i in range(k): c = p + u * L * (i + .5) / k; G = frame((*c, z), (*n, 0), (*u, 0)); K.path('serramento', G, [(-.25, .25 * tan - .16), (out - .06, -(out - .06) * tan - .13)], .13, -.045, .045, wob=0)
    if gutter:
        G = frame((*(p + n * (out + .06)), z - out * tan - .02), (*u, 0), (*n, 0)); V = []
        for a in (-out * .0, L): V += [G(a, -.065 * math.sin(t), .065 * math.cos(t)) for t in np.linspace(0, pi, 8)]
        K.add('copper', V, [x for i in range(7) for x in (i, i + 1, i + 9, i + 8)], [4] * 7)


def hipped(K, x0, y0, x1, y1, z, pitch=23, out=.9, cover=coppi):
    """Hipped roof over a rectangle. z is the underside at the wall face. Returns the ridge height."""
    t = math.tan(math.radians(pitch)); zz = z + .075 / math.cos(math.radians(pitch)); e = zz - out * t; X0, Y0, X1, Y1 = x0 - out, y0 - out, x1 + out, y1 + out; h = min(X1 - X0, Y1 - Y0) / 2; zr = e + h * t
    if X1 - X0 >= Y1 - Y0: a, b = (X0 + h, (Y0 + Y1) / 2, zr), (X1 - h, (Y0 + Y1) / 2, zr)
    else: a, b = ((X0 + X1) / 2, Y0 + h, zr), ((X0 + X1) / 2, Y1 - h, zr)
    A, B, C, D = (X0, Y0, e), (X1, Y0, e), (X1, Y1, e), (X0, Y1, e)
    if X1 - X0 >= Y1 - Y0: cover(K, A, B, b, a); cover(K, B, C, b, b); cover(K, C, D, a, b); cover(K, D, A, a, a); H = ((A, a), (D, a), (B, b), (C, b))
    else: cover(K, A, B, a, a); cover(K, B, C, b, a); cover(K, C, D, b, b); cover(K, D, A, a, b); H = ((A, a), (B, a), (C, b), (D, b))
    cap = 'coppo' if cover is coppi else 'piode'
    for p, q in H: caps(K, cap, np.add(p, (0, 0, .11)), np.add(q, (0, 0, .11)), r=.12)
    if np.linalg.norm(np.subtract(a, b)) > .3: caps(K, cap, np.add(a, (0, 0, .11)), np.add(b, (0, 0, .11)), r=.13)
    if cover is coppi:
        for p, q in (((x0, y0), (x1, y0)), ((x1, y0), (x1, y1)), ((x1, y1), (x0, y1)), ((x0, y1), (x0, y0))): eaves(K, p, q, z, out, t)
    return zr


def comignolo(K, x, y, z0, z1, w=.6, d=.8):
    """Rendered chimney with a small tiled hat on brick piers."""
    K.box('plaster', (x - w / 2, y - d / 2, z0), (x + w / 2, y + d / 2, z1)); K.box('stucco', (x - w / 2 - .05, y - d / 2 - .05, z1), (x + w / 2 + .05, y + d / 2 + .05, z1 + .07))
    for a in (-1, 1):
        for b in (-1, 0, 1): c = (x + a * (w / 2 - .07), y + b * (d / 2 - .07)); K.box('brick', (c[0] - .06, c[1] - .06, z1 + .07), (c[0] + .06, c[1] + .06, z1 + .3))
    e, f, h = w / 2 + .1, d / 2 + .1, z1 + .3; coppi(K, (x - e, y - f, h), (x - e, y + f, h), (x, y + f, h + .2), (x, y - f, h + .2), t=.03); coppi(K, (x + e, y + f, h), (x + e, y - f, h), (x, y - f, h + .2), (x, y + f, h + .2), t=.03); caps(K, 'coppo', (x, y - f, h + .3), (x, y + f, h + .3), r=.1)


def frieze(K, F, a, c, z, h=.42):
    """Sgraffito band: rings and lozenges between two lines, as thin raised plaster."""
    for y in (z, z + h): K.prism('stucco', rect(a, y - .025, c, y + .025), -.01, .008, F)
    n = int((c - a) / (h * 1.02)); e = (c - a) / n; r = h * .36
    for i in range(n):
        x = a + e * (i + .5); y = z + h / 2
        if i % 2: K.path('stucco', F, arc(x, y, r, 0, 2 * pi, 25), .035, -.01, .007, wob=0); K.prism('stucco', arc(x, y, r * .35, 0, 2 * pi, 13)[:-1], -.01, .0065, F)
        else: K.path('stucco', F, [(x - r, y), (x, y + r), (x + r, y), (x, y - r), (x - r, y)], .035, -.01, .0072, wob=0)


def portone(K, F, cx, w, h, glazed=False):
    """Arched double door with panels, or glazed shop door, in a granite frame."""
    r = w / 2; hs = h - r; P = [(cx - r, .02), (cx + r, .02)] + arc(cx, hs, r)[1:-1] + [(cx - r, hs)]; P = [(cx - r, .03), (cx + r, .03)] + arc(cx, hs, r); cut = K.open(F, P); y = -.2 if cut else 0
    K.path('granite', F, [(cx + r + .1, .0), (cx + r + .1, hs)] + arc(cx, hs, r + .1)[1:-1] + [(cx - r - .1, hs), (cx - r - .1, .0)], .2, -.05, .05, wob=0); B = lambda pts, q, lo, hi, m='serramento': K.path(m, F, pts, q, y + lo, y + hi, wob=0)
    B([(cx - r, hs), (cx + r, hs)], .09, 0, .08); B([(cx - r + .035, .03), (cx - r + .035, hs)] + arc(cx, hs, r - .035, pi, 0) + [(cx + r - .035, hs), (cx + r - .035, .03)], .07, 0, .07)
    for i in range(1, 6): t = pi * i / 6; K.path('iron', F, [(cx, hs + .04), (cx + (r - .05) * math.cos(t), hs + (r - .05) * math.sin(t))], .018, y + .02, y + .035, wob=0)
    K.prism('glass' if cut else 'leaded', arc(cx, hs, r - .03), y + .015, y + .018, F)
    for s in (-1, 1):
        a, c = sorted((cx + s * .008, cx + s * (r - .07))); f = .1
        for x in (a + f / 2, c - f / 2): B([(x, .04), (x, hs - .04)], f, .01, .06)
        for z, q in ((.13, .18), (.85, .12), (hs - .1, .12)): B([(a + f, z), (c - f, z)], q, .012, .058)
        K.prism('serramento', rect(a + f, .2, c - f, .8), y + .02, y + .035, F); K.prism('serramento', rect(a + f + .06, .28, c - f - .06, .72), y + .03, y + .052, F)
        if glazed: K.prism('glass' if cut else 'leaded', rect(a + f - .01, .9, c - f + .01, hs - .15), y + .03, y + .034, F)
        else: K.prism('serramento', rect(a + f, .9, c - f, hs - .15), y + .02, y + .035, F); K.prism('serramento', rect(a + f + .06, .99, c - f - .06, hs - .24), y + .03, y + .052, F)
    ball(K, 'bronze', F(cx + .06, 1.02, y + .1), .032, n=10, m=7)


# ---------- town house ----------
def townhouse(W=8., D=11., arches=2, side=(False, False), support='pier', hp=3.9, depth=3.1, low=1., floors=(), decor=None, pitch=22, chim=(.25,), ends=(True, True), hood='frame', altana=False, rise=0., door=1, stone=False, hip=False):
    """Lake-front house over a vaulted portico. Front faces -Y at y=0.

    rise: how much higher the ground is at the back; the storey at that level gets the back door. arches=0 leaves out the portico.
    floors: list of dict(kind= windows | french | loggia | small, h=storey height, n=openings, balcony=None | 'each' | 'long', hood=...)."""
    K = Kit({'frame': 'serramento'}); t = .45; a = W / 2; tan = math.tan(math.radians(pitch)); top = hp + sum(f['h'] for f in floors); fl = .14
    fr = lambda z: frame((-a, 0, z), (1, 0, 0), (0, -1, 0))
    if arches:
        K.box('granite', (-a, -.12, -.6), (a, depth, fl)); K.box('mortar', (-a, depth, -.6), (a, D, fl))
        # portico
        F = fr(0); C, hs = arcade(K, F, W, arches, hp, hp - .55, support, t, .66 if support == 'pier' else .44, .62, fl, low=low); vault = hp - .55 - hs
        G = frame((-a + .4, depth, fl), (1, 0, 0), (0, -1, 0)); iw = W - .8; K.wall('plaster', G, rect(0, 0, iw, hp - fl), .35)
        for i, (c, r) in enumerate(C):
            x = c - .4
            if i == arches // 2: portone(K, G, x, 1.5, 2.75)
            elif i % 2 == 0: portone(K, G, x, min(1.7, 2 * r - .3), 2.6, glazed=True)
            else: opening(K, G, x, .95, 1.0, 1.35, 'plain', False)
            lo = -a + (.4 if i == 0 else (C[i - 1][0] + C[i][0]) / 2); hi = -a + (W - .4 if i == arches - 1 else (C[i][0] + C[i + 1][0]) / 2); groin_vault(K, lo, t - .01, hi, depth, hs, vault + .02)
        for c, d in zip(C, C[1:]): x = -a + (c[0] + d[0]) / 2; K.path('lime', frame((x, 0, 0), (0, 1, 0), (1, 0, 0)), arc((t + depth) / 2, hs, (depth - t) / 2 - .02, 0, pi, 15, vault), .1, -.14, .14, wob=0)
    else:  # no portico: door and small windows straight onto the lane
        K.box('gneiss', (-a, 0, -.8), (a, D, fl)); depth = t + .1; ends = (False, False); F = fr(0); n = max(2, int(W / 2.7)); K.wall('plaster', F, rect(0, fl, W, hp), t); rooms(K, W, 0, D, fl, hp - fl, t); G = frame((-a, 0, fl), (1, 0, 0), (0, -1, 0)); holes = []; K.walls[id(G)] = K.walls.pop(id(F)); K.walls[id(G)].update(F=G, poly=np.array(rect(0, 0, W, hp - fl), float))
        for i in range(n):
            x = W * (i + .5) / n; w = 1.15 if i != door % n else 1.45
            if i == door % n: portone(K, G, x, w, 2.3); holes += [(p, 0 if q < .3 else q, r, s) for p, q, r, s in arch_holes(x, 2.3 - w / 2, w / 2 + .2, .2)]
            else: opening(K, G, x, 1.0, .75, .85, 'plain', False); holes.append((x - .52, .88, x + .52, 2.0))
        if stone: stones(K, G, W, hp - fl - .12, holes, row=.3, k='gneiss', ln=(.3, .75), d=.05)
    # side walls in one piece, following the roof, with an archway at each end of the portico
    ro = (depth - t) / 2 - .28; cy = (t + depth) / 2; prof = [(t, top), (D / 2, top + tan * D / 2), (D - t, top + tan * t)]
    for s in (-1, 1):
        o = ends[0 if s < 0 else 1]; H = frame((a, 0, 0), (0, 1, 0), (1, 0, 0)) if s > 0 else frame((-a, D, 0), (0, -1, 0), (-1, 0, 0)); notch = [(cy - ro, fl)] + arc(cy, hs, ro, pi, 0, 15, vault * .92) + [(cy + ro, fl)] if o else []
        P = [(t, fl)] + notch + [(D - t, fl)] + ([(D - t, top), (t, top)] if hip else [(D - t, top + tan * t), (D / 2, top + tan * D / 2), (t, top + tan * t)]); P = P if s > 0 else [(D - x, y) for x, y in P[::-1]]; K.wall('plaster', H, P, .4)
        if side[0 if s < 0 else 1]:
            zz = hp
            for f in floors:
                for y in ((.46, .8) if f['kind'] == 'loggia' else (.2, .5, .8)):
                    if rise and zz + .85 < rise * y + 1.: continue
                    y = D * (y if s > 0 else 1 - y); opening(K, H, y, zz + .85, .95, min(1.6, f['h'] - 1.45), 'plain') if f['h'] > 2.4 else opening(K, H, y, zz + f['h'] * .33, .65, .7, 'plain', False)
                zz += f['h']
                if f is not floors[-1]: band(K, frame((a, 0, zz), (0, 1, 0), (1, 0, 0)) if s > 0 else frame((-a, D, zz), (0, -1, 0), (-1, 0, 0)), D, -.1, STRING)
            for q, y0, h0 in ((D / 2, top + .45, .7),) if not hip else (): opening(K, H, q, y0, .6, h0, 'plain', False)
    B = frame((a, D, fl), (-1, 0, 0), (0, 1, 0)); K.wall('plaster', B, rect(0, 0, W, hp - fl), t); rooms(K, W, depth - .1, D, fl, hp - fl, t); nb = max(2, int(W / 3))
    for i in range(nb if not rise else 0): portone(K, B, W * (i + .5) / nb, 1.2, 2.45) if i == nb // 2 else opening(K, B, W * (i + .5) / nb, .95, .9, 1.3, 'plain', False)
    # upper floors
    z = hp
    for k, f in enumerate(floors):
        h = f['h']; F = fr(z); n = f.get('n', arches); X = [W * (i + .5) / n for i in range(n)]; kind = f['kind']; hd = f.get('hood', hood); B = frame((a, D, z), (-1, 0, 0), (0, 1, 0)); K.wall('plaster', B, rect(0, 0, W, h), t); 
        for i in range(nb if not rise or z + (.9 if h > 2.2 else .5) > rise + .45 else 0): portone(K, B, W * (i + .5) / nb, 1.15, 2.25) if rise and abs(z - rise) < .1 and i == nb // 2 else opening(K, B, W * (i + .5) / nb, .9, .95, min(1.5, h - 1.2), 'plain') if h > 2.2 else opening(K, B, W * (i + .5) / nb, .5, .7, .7, 'plain', False)
        if kind == 'loggia':
            q = 2.3; K.wall('plaster', fr(z), rect(0, 0, W, .92), t); L = fr(z); arcade(K, L, W, n, h, h - .32, 'column', t, .36, .5, 1.0, low=f.get('low', 1.)); K.prism('granite', rect(0, .92, W, 1.0), -t - .04, .05, L)
            K.box('granite', (-a + .4, t, z - .02), (a - .4, q, z + .05)); G = frame((-a + .4, q, z), (1, 0, 0), (0, -1, 0)); K.wall('plaster', G, rect(0, 0, W - .8, h), .3)
            for i in range(n): x = W * (i + .5) / n - .4; opening(K, G, x, .1 if i % 2 == n // 2 % 2 else .95, .95, 2.1 if i % 2 == n // 2 % 2 else 1.25, 'plain', False)
            for y in np.arange(t + .3, q, .5): K.box('serramento', (-a + .4, y - .06, z + h - .19), (a - .4, y + .06, z + h - .02))
            K.box('wood', (-a + .4, t, z + h - .02), (a - .4, q, z + h + .03)); rooms(K, W, q - .1, D - .1, z, h, .4)
        else:
            K.wall('plaster', F, rect(0, 0, W, h), t); rooms(K, W, 0, D, z, h, t); bal = f.get('balcony')
            for i, x in enumerate(X):
                if kind == 'french': opening(K, F, x, .12, 1.05, min(2.35, h - .75), hd)
                elif kind == 'small': opening(K, F, x, h * .33, .72, min(.8, h * .45), 'plain', False)
                else: opening(K, F, x, .85, 1.02, min(1.75, h - 1.4), hd)
                if kind == 'french' and not (bal == 'each' or bal == 'long' or bal == 'mid' and i == n // 2): K.prism('granite', rect(x - .68, .0, x + .68, .12), -.2, .2, F); railing(K, F, x - .62, x + .62, .12, .15, .95, .02)
                if bal == 'each' or bal == 'mid' and i == n // 2: balcony(K, F, x - .95, x + .95, .1)
            if bal == 'long': balcony(K, F, X[0] - .95, X[-1] + .95, .1)
        if k == 0 or f.get('string', True): band(K, fr(z), W, -.1, STRING)
        if decor == k: frieze(K, F, .12, W - .12, h - .52)
        z += h
    # roof with the ridge along the front
    out = .95; th = .075 / math.cos(math.radians(pitch)); e = top + th - out * tan; zr = top + th + tan * D / 2; g = .1
    if hip: zr = hipped(K, -a, 0, a, D, top, pitch, out)
    else: coppi(K, (-a - g, -out, e), (a + g, -out, e), (a + g, D / 2, zr), (-a - g, D / 2, zr)); coppi(K, (a + g, D + out, e), (-a - g, D + out, e), (-a - g, D / 2, zr), (a + g, D / 2, zr)); caps(K, 'coppo', (-a - g, D / 2, zr + .11), (a + g, D / 2, zr + .11), r=.13)
    if not hip: eaves(K, (-a, 0), (a, 0), top, out, tan); eaves(K, (a, D), (-a, D), top, out, tan)
    band(K, fr(top), W, -.26, [(-.02, 0), (.05, 0), (.07, .05), (.07, .12), (-.02, .13)])
    for q in chim: comignolo(K, (q - .5) * W * .9, D * .62, top + (tan * D * .3 if not hip else .3), zr + .75)
    K.levels = [0., *np.cumsum([hp, *[f['h'] for f in floors]])]
    if altana: belvedere(K, 0, D * .56, zr - .75, 3.6, 3.0, 2.5, 2)
    x = a - .14; K.path('copper', frame((x, -.07, 0), (1, 0, 0), (0, -1, 0)), [(0, .3), (0, top - .5)], .085, -.04, .04, wob=0); K.path('copper', frame((x, 0, 0), (0, -1, 0), (1, 0, 0)), [(.07, top - .52), (out + .02, e - .1)], .08, -.038, .038, wob=0)
    K.size = (W, D); K.eaves = False; K.jut = out; K.zr = zr; K.finish(); return K


def belvedere(K, cx, cy, z, w, d, h, n, pitch=22, support='pier'):
    """Open roof room with arches on all four sides and a low hipped roof."""
    a, b = w / 2, d / 2; t = .3; K.box('stucco', (cx - a - .06, cy - b - .06, z - .3), (cx + a + .06, cy + b + .06, z + .02))
    for o, u, m, l, e in (((cx - a, cy - b), (1, 0, 0), (0, -1, 0), w, 0), ((cx + a, cy - b), (0, 1, 0), (1, 0, 0), d, 1), ((cx + a, cy + b), (-1, 0, 0), (0, 1, 0), w, 0), ((cx - a, cy + b), (0, -1, 0), (-1, 0, 0), d, 1)):
        o = np.array(o, float) + (np.array(u[:2]) * t if e else 0); l_ = l - 2 * t if e else l; F = frame((*o, z), u, m); K.wall('plaster', F, rect(0, 0, l_, .85), t); G = frame((*o, z), u, m); arcade(K, G, l_, n if l > 2.4 else 1, h, h - .22, support, t, .34, .4 if not e else .14, .85, trim=False); H = frame((*(np.array(o) - (np.array(u[:2]) * t if e else 0)), z), u, m); band(K, H, l, .83, [(-.33, 0), (.05, 0), (.05, .07), (-.33, .07)], 'granite')
    moulding(K, 'stucco', [(cx - a, cy - b), (cx + a, cy - b), (cx + a, cy + b), (cx - a, cy + b)], z + h - .16, [(-.02, 0), (.05, 0), (.09, .06), (.09, .13), (-.02, .15)]); K.box('wood', (cx - a + .05, cy - b + .05, z + h - .06), (cx + a - .05, cy + b - .05, z + h)); return hipped(K, cx - a, cy - b, cx + a, cy + b, z + h, pitch, .55)


# ---------- villa ----------
def rustic(K, F, w, h, holes=(), row=.44, b=.92):
    """Banded rustication in stucco."""
    n = int(round(h / row)); row = h / n
    for i in range(n):
        z0, z1 = row * i, row * (i + 1); iv = [(0, w)]
        for x0, y0, x1, y1 in holes:
            if z1 > y0 + .03 and z0 < y1 - .03: iv = [e for p, q in iv for e in ((p, min(q, x0)), (max(p, x1), q)) if e[1] - e[0] > .04]
        for p, q in iv:
            c = [p] + [x for x in np.arange((.5 if i % 2 else 1) * b, w, b) if p + .2 < x < q - .2] + [q]
            for x, y in zip(c, c[1:]): K.prism('bugnato', rect(x + .008, z0 + .008, y - .008, z1 - .008), -.03, .055, F)


def villa(W=16.4, D=13.2, h0=4.3, h1=4.5, h2=3.1):
    """Italianate villa: rusticated base, arcaded porch on coupled columns, pedimented main floor, bracketed cornice, belvedere tower."""
    K = Kit({'frame': 'serramento'}); a, t = W / 2, .5; base = 1.0; plan = [(-a, 0), (a, 0), (a, D), (-a, D)]; K.box('granite', (-a - .12, -.12, -1.), (a + .12, D + .12, base - .12)); moulding(K, 'granite', plan, base - .14, [(-.02, 0), (.14, 0), (.14, .06), (.08, .14), (-.02, .15)]); z = base
    side = lambda z: ((frame((-a, 0, z), (1, 0, 0), (0, -1, 0)), W, 5, 0), (frame((a, 0, z), (0, 1, 0), (1, 0, 0)), D, 4, t), (frame((a, D, z), (-1, 0, 0), (0, 1, 0)), W, 5, 0), (frame((-a, D, z), (0, -1, 0), (-1, 0, 0)), D, 4, t))
    X = lambda w, n: [w * (i + .5) / n for i in range(n)]
    for k, h in enumerate((h0, h1, h2)):
        rooms(K, W, 0, D, z, h, t)
        for j, (F, w, n, e) in enumerate(side(z)):
            K.wall('plaster', F, rect(e, 0, w - e, h), t); holes = []
            for i, x in enumerate(X(w, n)):
                if k == 0:
                    if j == 0 and i in (1, 2, 3): portone(K, F, x, 1.55, 3.05, glazed=i != 2); holes += [(p, 0 if q < 0 else q, r, s) for p, q, r, s in arch_holes(x, 3.05 - .775, .775 + .2, .22)]
                    else: opening(K, F, x, .95, 1.15, 2.0, 'plain'); holes.append((x - .575 - .19, .85, x + .575 + .19, 3.09))
                elif k == 1:
                    opening(K, F, x, .14, 1.2, 2.65, ('triangle' if i % 2 == 0 else 'segment') if j != 2 else 'hood')
                    if not (j == 0 and i in (1, 2, 3)): balcony(K, F, x - .95, x + .95, .1, .6)
                else: opening(K, F, x, .75, 1.1, 1.45, 'frame')
            if k == 0: rustic(K, F, w, h - .25, holes)
            else:  # stucco corner strips
                for p in (0, w - .75): K.prism('stucco', rect(p, .1, p + .75, h - (.75 if k == 2 else .2)), -.03, .045, F)
        z += h; moulding(K, 'stucco', plan, z - .22, [(-.03, 0), (.07, 0), (.09, .06), (.09, .16), (.16, .21), (.16, .27), (-.03, .3)]) if k < 2 else None
    top = z; moulding(K, 'stucco', plan, top - .72, [(-.03, 0), (.06, 0), (.08, .05), (.08, .09), (.04, .12), (.04, .5), (.12, .56), (.12, .64), (-.03, .66)]); out = 1.05
    for F, w, n, e in side(top):  # paired brackets under the eaves
        m = int(w / 1.05)
        for i in range(m):
            for q in (-.13, .13): x = w * (i + .5) / m + q; K.prism('stucco', [(.03, -.62), (.12, -.6), (.2, -.48), (.24, -.34), (.42, -.24), (.6, -.2), (.6, -.1), (.03, -.05)], x - .065, x + .065, lambda o, h, d: F(d, h, o))
    zr = hipped(K, -a, 0, a, D, top, 21, out)
    for x, y in ((-a * .45, D * .72), (a * .1, D * .72)): comignolo(K, x, y, top + .8, zr + .7)
    # porch: three arches on coupled columns, terrace above
    pw, pd, ph = 9.6, 2.9, h0 - .12; x0 = -pw / 2; K.box('granite', (x0 - .1, -pd - .1, -1.), (pw / 2 + .1, .0, base)); r = .97; hs = ph - .42 - r; P = []
    F = frame((x0, -pd, base), (1, 0, 0), (0, -1, 0)); b = (pw - 1.5) / 3; C = [.75 + b * (i + .5) for i in range(3)]; P = [(0, 0)]
    for i, c in enumerate(C): P += ([(c - r, 0)] if i == 0 else []) + arc(c, hs, r, pi, 0, 19) + ([(c + r, 0)] if i == 2 else [])
    K.wall('plaster', F, P + [(pw, 0), (pw, ph), (0, ph)], .5)
    for c in C: K.path('stucco', F, arc(c, hs, r + .08, 0, pi, 19), .16, -.02, .04, wob=0); K.prism('stucco', [(c - .1, hs + r - .02), (c + .1, hs + r - .02), (c + .15, hs + r + .3), (c - .15, hs + r + .3)], -.02, .08, F)
    for c, d in zip(C, C[1:]):
        m = (c + d) / 2 + x0; w = (d - c) / 2 - r
        for s in (-1, 1): column(K, m + s * (w - .16), -pd + .25, base, base + hs - .12, .125)
        K.box('granite', (m - w - .02, -pd - .02, base + hs - .12), (m + w + .02, -pd + .52, base + hs))
    for s in (-1, 1):
        G = frame((s * pw / 2, -pd if s > 0 else 0, base), (0, s, 0), (s, 0, 0)); l = pd; e0, e1 = (.5, 0) if s > 0 else (0, .5); c = (e0 + l - e1) / 2; q = .85; hq = hs + r - q
        K.wall('plaster', G, [(e0, 0), (c - q, 0)] + arc(c, hq, q, pi, 0, 17) + [(c + q, 0), (l - e1, 0), (l - e1, ph), (e0, ph)], .5); K.path('stucco', G, arc(c, hq, q + .08, 0, pi, 17), .16, -.02, .04, wob=0)
        for u in (0, 1): K.prism('stucco', rect(.02 if (s > 0) == (u == 0) else pw - .73, .0, .73 if (s > 0) == (u == 0) else pw - .02, ph - .3), -.03, .04, F) if u == 0 else None
    K.box('lime', (x0 + .1, -pd + .1, base + ph - .1), (pw / 2 - .1, .0, base + ph)); K.box('granite', (x0, -pd, base + ph), (pw / 2, 0, base + ph + .1)); q = pw / 2; moulding(K, 'stucco', [(-q, -pd), (q, -pd), (q, -.05), (-q, -.05)], base + ph - .22, [(-.03, 0), (.07, 0), (.1, .08), (.22, .13), (.22, .22), (.27, .3), (-.03, .32)])
    zt = base + ph + .1; y = -pd + .1; balustrade(K, (-q + .1, y), (q - .1, y), zt); balustrade(K, (q - .1, y), (q - .1, -.15), zt, posts=False); balustrade(K, (-q + .1, -.15), (-q + .1, y), zt, posts=False)
    for i in range(6): K.box('granite', (-2.9 - .12 * i, -pd - .1 - .33 * (i + 1), -1.), (2.9 + .12 * i, -pd - .1, base - base / 6 * (i + 1) + .003 * i))
    # belvedere tower rising through the roof
    tx, ty, tw = a - 3.1, D - 3.6, 4.4; zt = top - .3; th = 4.7; T = [(tx - tw / 2, ty - tw / 2), (tx + tw / 2, ty - tw / 2), (tx + tw / 2, ty + tw / 2), (tx - tw / 2, ty + tw / 2)]; K.box('plaster', (*T[0], zt), (*T[2], zt + th)); moulding(K, 'stucco', T, zt + th - .1, STRING)
    for i in range(4):
        p, u = np.array(T[i]), np.subtract(T[(i + 1) % 4], T[i]) / tw; F = frame((*p, zt), (*u, 0), (u[1], -u[0], 0))
        for q in (0, tw - .5): K.prism('stucco', rect(q, 0, q + .5, th - .1), -.03, .04, F)
        w = tw / 2; K.prism('stucco', [(0, th - 2.3), (tw, th - 2.3), (tw, th - 2.1), (0, th - 2.1)], -.03, .05, F); K.path('stucco', F, arc(w, th - 1.25, .5, 0, 2 * pi, 29), .14, -.02, .05, wob=0); K.prism('leaded', arc(w, th - 1.25, .44, 0, 2 * pi, 25)[:-1], -.02, .015, F)
    zr2 = belvedere(K, tx, ty, zt + th + .05, tw, tw, 3.0, 3, 21, 'column'); lathe(K, 'turned', (tx, ty, zr2 + .05), [(.12, 0), (.14, .1), (.06, .2), (.05, .3), (.13, .42), (.14, .5), (.09, .62), (.03, .8), (.012, 1.1)], 12)
    K.size = (W, D); K.eaves = False; K.jut = pd + 2; K.zr = zr2; K.finish(); return K


# ---------- Romanesque church ----------
def archetti(K, F, a, c, z, n, h=.42, d=.13, slope=0.):
    """Row of small blind arches on corbels; z is the top at a, rising by slope per metre."""
    e = (c - a) / n; r = e * .36
    for i in range(n):
        x = a + e * i; t = z + slope * (x + e / 2 - a); s = t - .1 - r; K.prism('carvedstone', [(x, s), (x + e / 2 - r, s)] + arc(x + e / 2, s, r, pi, 0, 9)[1:-1] + [(x + e / 2 + r, s), (x + e, s), (x + e, t), (x, t)], -.04, d, F)
    for i in range(n + 1): x = a + e * i; t = z + slope * (x - a); s = t - .1 - r; K.prism('carvedstone', [(-.04, 0), (d + .02, 0), (d, -.07), (.03, -.17), (-.04, -.17)], max(a, x - .055), min(c, x + .055), lambda o, y, q: F(q, s + y, o))


def arched(K, F, x, z, w, h, n=1, deep=True):
    """Group of n round-headed lights divided by colonnettes. Returns the areas that stone facing must leave free."""
    g = .16; o = (w - g * (n - 1)) / n; r = o / 2; hs = z + h - r; H = []
    for i in range(n): c = x - w / 2 + r + i * (o + g); K.open(F, [(c - r, z), (c + r, z)] + arc(c, hs, r, 0, pi, 13)); H += [(p, max(q, z), s, t) for p, q, s, t in arch_holes(c, hs, r + .02, .1, z)]
    if n > 1:
        t = -.3; H.append((x - w / 2, z, x + w / 2, hs + .02))
        for i in range(n - 1): p = F(x - w / 2 + o + g / 2 + i * (o + g), 0, t); s = hs - z; lathe(K, 'turned', (p[0], p[1], p[2] + z), [(.085, 0), (.085, .05), (.062, .1), (.055, s - .3), (.07, s - .28), (.075, s - .2)], 12); m = x - w / 2 + o + g / 2 + i * (o + g); K.prism('carvedstone', [(-.62, 0), (-.02, 0), (-.16, -.2), (-.48, -.2)], m - g / 2 - .005, m + g / 2 + .005, lambda q, y, d: F(d, hs + y, q))
    voussoirs(K, F, x, hs, r + .01, 9, .09, .2) if n == 1 else None
    return H


def bell(K, c, r):
    lathe(K, 'bronze', c, [(r, 0), (r * 1.0, .03), (r * .86, r * .25), (r * .68, r * .7), (r * .6, r * 1.1), (r * .5, r * 1.35), (r * .2, r * 1.5), (r * .1, r * 1.52)], 20)


def campanile(K, cx, cy, w=4.3, tiers=((3.6, 0), (2.9, 1), (2.9, 1), (3.0, 2), (3.1, 2), (3.4, 3)), z=0.):
    """Bell tower whose openings multiply with height: blind base, slits, single, double and triple lights."""
    a = w / 2; t = .75; z0 = z; B = [(cx - a, cy - a), (cx + a, cy - a), (cx + a, cy + a), (cx - a, cy + a)]; K.box('mortar', (cx - a, cy - a, z - 2.5), (cx + a, cy + a, z))
    for k, (h, n) in enumerate(tiers):
        for i in range(4):
            u = np.subtract(B[(i + 1) % 4], B[i]) / w; F = frame((*B[i], z), (*u, 0), (u[1], -u[0], 0)); e = t if i % 2 else 0.; K.wall('mortar', F, rect(e, 0, w - e, h), t); H = []
            if n == 1 and k == 1: H = arched(K, F, a, .9, .3, 1.2)
            elif n == 1: H = arched(K, F, a, .75, .75, 1.55)
            elif n == 2: H = arched(K, F, a, .75, 1.7, 1.65, 2)
            elif n == 3: H = arched(K, F, a, .7, 2.6, 1.85, 3)
            stones(K, F, w, h, H, row=.23, k='gneiss', ln=(.25, .62), d=.03)
            for p in (0, w - .55): stones(K, frame(F(p, 0, .1), F(1, 0, 0) - F(0, 0, 0), F(0, 0, 1) - F(0, 0, 0)), .55, h, row=.28, k='gneiss', ln=(.3, .56), d=.03)
            if k: archetti(K, F, .55, w - .55, h - .12, 6)
        z += h; moulding(K, 'carvedstone', B, z - .12, [(-.1, 0), (.14, 0), (.2, .07), (.2, .15), (-.1, .17)])
        if k: K.box('wood', (cx - a + .7, cy - a + .7, z - .12), (cx + a - .7, cy + a - .7, z)) if k < len(tiers) - 1 else None
    K.box('timber', (cx - a + .5, cy - .1, z - 1.05), (cx + a - .5, cy + .1, z - .85)); bell(K, (cx - .62, cy, z - 2.0), .42); bell(K, (cx + .66, cy, z - 1.85), .34); K.box('wood', (cx - a + .1, cy - a + .1, z - .05), (cx + a - .1, cy + a - .1, z + .03))
    zr = hipped(K, cx - a, cy - a, cx + a, cy + a, z + .06, 36, .38, slabs); K.path('iron', frame((cx, cy, zr), (1, 0, 0), (0, -1, 0)), [(0, 0), (0, 1.7)], .05, -.025, .025, wob=0); K.path('iron', frame((cx, cy, zr), (1, 0, 0), (0, -1, 0)), [(-.36, 1.15), (.36, 1.15)], .045, -.02, .02, wob=0); ball(K, 'bronze', (cx, cy, zr + .25), .16); return zr


def romanesque(W=9.4, L=17., h=7.2, pitch=27):
    """Single-nave church in split stone with pilaster strips, blind arcading, apse and bell tower. Front at y=0."""
    K = Kit({'frame': 'serramento'}); K.M = np.eye(4); K.M[2, 3] = .46; a = W / 2; t = .8; tan = math.tan(math.radians(pitch)); K.box('granite', (-a - .1, -.1, -2.5), (a + .1, L, .02)); Fr = frame((-a, 0, 0), (1, 0, 0), (0, -1, 0)); Bk = frame((a, L, 0), (-1, 0, 0), (0, 1, 0)); H = h + tan * a
    sub = lambda F, p, d: frame(F(p, 0, d), F(1, 0, 0) - F(0, 0, 0), F(0, 0, 1) - F(0, 0, 0))
    def cover(F, holes):  # coursed facing, end stones cut to the slope
        b = 0
        while b < H - .12:
            c = min(R.uniform(.2, .3), H - .1 - b); lim = lambda y: max(0, (y - h) / tan) + .0; iv = [(lim(b), W - lim(b))]
            for x0, y0, x1, y1 in holes:
                if b + c * .6 > y0 and b + c * .4 < y1: iv = [q for p, r in iv for q in ((p, min(r, x0)), (max(p, x1), r)) if q[1] - q[0] > .05]
            for p, r in iv:
                while r - p > .02:
                    e = R.uniform(.28, .7) + (lim(b + c) - lim(b) if p == lim(b) else 0); e = r - p if r - p - e < (.2 if r != W - lim(b) else .75) else e; g = .01; l, q = max(p, lim(b + c)) + g, min(p + e, W - lim(b + c)) - g
                    if q - l > .05: K.prism('gneiss', [(p + g, b + g), (p + e - g, b + g), (q, b + c - g), (l, b + c - g)], -.06, .04 + R.uniform(-.015, .02), F)
                    p += e
            b += c
    for F, front in ((Fr, 1), (Bk, 0)):
        K.wall('mortar', F, [(0, 0), (W, 0), (W, h), (a, H), (0, h)], t); top = lambda x: h + tan * min(x, W - x); holes = []
        if front:
            r = .95; hs = 2.35; holes = arch_holes(a, hs, r + .62, .22); c = 5.9; K.open(F, arc(a, c, .72, 0, 2 * pi, 25)[:-1]); holes += [(a - q, c + y, a + q, c + y + .12) for y in np.arange(-.96, .95, .12) for q in [math.sqrt(max(.95 ** 2 - (y + .06) ** 2, 0))]]
            for k, (q, d0, d1) in enumerate(((r + .1, -.3, -.02), (r + .32, -.15, .1), (r + .52, -.05, .2))): K.path('carvedstone', F, [(a + q, 0), (a + q, hs)] + arc(a, hs, q)[1:-1] + [(a - q, hs), (a - q, 0)], .22, d0, d1, wob=0)
            K.prism('lime', arc(a, hs, r), -.1, .03, F); K.prism('granite', rect(a - r, hs - .22, a + r, hs), -.1, .06, F)
            for s in (-1, 1):
                x = a + s * r / 2; K.prism('serramento', rect(x - r / 2 + .01, 0, x + r / 2 - .01, hs - .22), -.1, .03, F)
                for y in (.1, .78, 1.46): K.prism('serramento', rect(x - r / 2 + .1, y, x + r / 2 - .1, y + .56), -.02, .06, F)
            K.path('carvedstone', F, arc(a, c, .84, 0, 2 * pi, 33), .24, -.05, .1, wob=0); K.prism('glass', arc(a, c, .74, 0, 2 * pi, 25)[:-1], -.32, -.31, F)
            for i in range(8): q = i * pi / 4; K.path('turned', F, [(a + .16 * math.cos(q), c + .16 * math.sin(q)), (a + .74 * math.cos(q), c + .74 * math.sin(q))], .07, -.32, -.22, wob=0)
            K.path('carvedstone', F, arc(a, c, .17, 0, 2 * pi, 17), .08, -.33, -.2, wob=0); K.box('granite', (-1.9, -1.1, -2), (1.9, 0, .0)); K.box('granite', (-2.25, -1.45, -2), (2.25, 0, -.16)); K.box('granite', (-2.6, -1.8, -2), (2.6, 0, -.32))
        cover(F, holes); w = .6
        for p in (0, W / 3 - w / 2, 2 * W / 3 - w / 2, W - w): q = min(top(p), top(p + w)) - .5; stones(K, sub(F, p, .15), w, q, row=.3, k='gneiss', ln=(.3, .61), d=.03)
        for lo, hi, n in ((w, W / 3 - w / 2, 4), (W / 3 + w / 2, a, 2), (a, 2 * W / 3 - w / 2, 2), (2 * W / 3 + w / 2, W - w, 4)): up = lo < a; archetti(K, F, lo, hi, top(lo) - .1, n, d=.17, slope=tan if up else -tan)
    for F in (frame((a, 0, 0), (0, 1, 0), (1, 0, 0)), frame((-a, L, 0), (0, -1, 0), (-1, 0, 0))):
        K.wall('mortar', F, rect(t, 0, L - t, h), t); holes = []; n = 4; w = .55; b = (L - w) / n
        for i in range(n): x = w / 2 + b * (i + .5); holes += arched(K, F, x, 3.3, .62, 2.0); K.prism('glass', rect(x - .33, 3.28, x + .33, 5.32), -.52, -.515, F)
        stones(K, F, L, h - .02, holes, row=.25, k='gneiss', ln=(.28, .7), d=.04)
        for i in range(n + 1): stones(K, sub(F, b * i, .1), w, h - .4, row=.3, k='gneiss', ln=(.3, .56), d=.03)
        for i in range(n): archetti(K, F, b * i + w, b * (i + 1), h - .1, 7)
    out = .45; e = h + .1 - out * tan; zr = h + .1 + a * tan
    for s in (-1, 1): p, q = (-.35, L + .35) if s > 0 else (L + .35, -.35); slabs(K, (s * (a + out), p, e), (s * (a + out), q, e), (0, q, zr), (0, p, zr))
    caps(K, 'piode', (0, -.35, zr + .06), (0, L + .35, zr + .06), r=.13)
    # apse
    r, ha, m = 2.9, 5.3, 7; P = [(r * math.cos(q), L - .1 + r * math.sin(q)) for q in np.linspace(0, pi, m + 1)]; K.prism('mortar', P, -2.5, ha, lambda x, y, d: np.array([x, y, d])); ap = (0, L - .1, ha + 1.75)
    for i in range(m):
        p, q = np.array(P[i]), np.array(P[i + 1]); w = np.linalg.norm(q - p); u = (q - p) / w; F = frame((*p, 0), (*u, 0), (u[1], -u[0], 0)); stones(K, F, w, ha, row=.24, k='gneiss', ln=(.25, .55), d=.05); archetti(K, F, 0, w, ha - .05, 4, d=.16)
        if i in (1, 3, 5): K.prism('dark', [(w / 2 - .14, 2.0), (w / 2 + .14, 2.0)] + arc(w / 2, 3.2, .14, 0, pi, 9), -.01, .075, F); voussoirs(K, F, w / 2, 3.2, .16, 7, .09, .17)
        o = 1.12; c = np.array([0, L - .1]); slabs(K, (*(c + (p - c) * o), ha - .15), (*(c + (q - c) * o), ha - .15), ap, ap)
    K.zr = campanile(K, a + 2.5, L - 4.2) + .46; K.size = (W, L); K.eaves = False; K.jut = 1.3; K.finish(); return K


# ---------- village house ----------
def gallery_house(W=8.2, D=8.6, h0=2.7, h=2.6, pitch=25):
    """Upland house: stone ground floor, rough plaster above, timber galleries under the deep eaves of a stone roof."""
    K = Kit({'frame': 'serramento'}); a = W / 2; t = .5; tan = math.tan(math.radians(pitch)); top = h0 + 2 * h; gd = 1.35; K.box('mortar', (-a, 0, -.8), (a, D, .02)); H = top + tan * D / 2
    for F, w, e, front in ((frame((-a, 0, 0), (1, 0, 0), (0, -1, 0)), W, 0, 1), (frame((a, 0, 0), (0, 1, 0), (1, 0, 0)), D, t, 0), (frame((a, D, 0), (-1, 0, 0), (0, 1, 0)), W, 0, 0), (frame((-a, D, 0), (0, -1, 0), (-1, 0, 0)), D, t, 0)):
        P = rect(e, 0, w - e, top) if not e else [(e, 0), (w - e, 0), (w - e, top + tan * e), (w / 2, H), (e, top + tan * e)]; K.wall('plaster', F, P, t); holes = []
        if front: portone(K, F, W * .3, 1.7, 2.3); r = .95; holes = arch_holes(W * .3, 1.45, r + .1, .2) + [(W * .72 - .42, 1.0, W * .72 + .42, 1.95)]; opening(K, F, W * .72, 1.0, .6, .75, 'plain', False)
        else: opening(K, F, w * .5, 1.1, .6, .7, 'plain', False); holes = [(w * .5 - .5, .98, w * .5 + .5, 1.95)]
        holes = [(p, 0 if q < .3 else q, s, u) for p, q, s, u in holes]; stones(K, F, w, h0 - .05, holes, row=.3, k='gneiss', ln=(.3, .8), d=.05)
        for k in (0, 1):
            z = h0 + k * h
            for i, x in enumerate((.2, .5, .8) if front else (.28, .72)):
                door = front and i == 1 - k; opening(K, F, w * x, z + (.2 if door else .95), .85, 1.95 if door else 1.15, 'plain', not door)
    for k in range(3): rooms(K, W, 0, D, (0, h0, h0 + h)[k], h0 if k == 0 else h, t)
    B = lambda p, q, s, m='timber': K.box(m, p, q)
    n = 4; X = [-a + .12 + (W - .24) * i / (n - 1) for i in range(n)]
    for z in (h0 + .1, h0 + h + .1):
        for x in np.linspace(-a + .12, a - .12, 7): K.box('timber', (x - .08, -gd - .05, z - .2), (x + .08, .2, z))
        m = int(gd / .19)
        for i in range(m): y = -gd + gd / m * i; K.box('wood', (-a, y + .006, z), (a, y + gd / m - .006, z + .045), .004)
        for y in (.12, .98): K.box('timber', (-a, -gd - .01, z + y - .04), (a, -gd + .07, z + y + .04))
        for i in range(int(W / .13)): x = -a + .1 + .13 * i; K.box('wood', (x - .022, -gd + .008, z + .16), (x + .022, -gd + .05, z + .94))
        for s in (-1, 1):
            for y in (.12, .98): K.box('timber', *((-a, -gd + .07, z + y - .035), (-a + .07, -.0, z + y + .035)) if s < 0 else ((a - .07, -gd + .07, z + y - .035), (a, -.0, z + y + .035)))
            for i in range(1, 9): y = -gd + .07 + .14 * i; x = s * (a - .035); K.box('wood', (x - .02, y - .02, z + .155), (x + .02, y + .02, z + .945))
    zt = top + .1 - gd * tan - .12
    for x in X: K.box('timber', (x - .08, -gd - .04, h0 + .1), (x + .08, -gd + .12, zt))
    K.box('timber', (-a - .3, -gd - .05, zt), (a + .3, -gd + .13, zt + .18)); out = 1.95; ob = .7; zr = top + .13 + tan * D / 2; g = .4
    slabs(K, (-a - g, -out, top + .13 - out * tan), (a + g, -out, top + .13 - out * tan), (a + g, D / 2, zr), (-a - g, D / 2, zr)); slabs(K, (a + g, D + ob, top + .13 - ob * tan), (-a - g, D + ob, top + .13 - ob * tan), (-a - g, D / 2, zr), (a + g, D / 2, zr)); caps(K, 'piode', (-a - g, D / 2, zr + .06), (a + g, D / 2, zr + .06), r=.13)
    eaves(K, (-a, 0), (a, 0), top + .05, out, tan, step=.7, gutter=False); eaves(K, (a, D), (-a, D), top + .05, ob, tan, step=.7, gutter=False); K.box('gneiss', (a * .3, D * .55, top + .6), (a * .3 + .7, D * .55 + .7, zr + .7)); K.box('piode', (a * .3 - .12, D * .55 - .12, zr + .9), (a * .3 + .82, D * .55 + .82, zr + .97))
    for i in (0, 1):
        for j in (0, 1): x, y = a * .3 + .02 + i * .5, D * .55 + .02 + j * .5; K.box('gneiss', (x, y, zr + .7), (x + .16, y + .16, zr + .9))
    K.size = (W, D); K.eaves = False; K.jut = out; K.zr = zr; K.finish(); return K
