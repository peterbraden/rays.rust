"""What makes a street front: shops with striped awnings, arcades on stone piers, corner turrets."""
import math
import numpy as np
from .buildings import arch_holes, voussoirs
from .mesh import earclip, frame
from .regions import ST
from .roofs import caps, cover
from .walls import storey, stones, window

CLOTHS = ('clothred', 'clothgreen', 'clothblue')


def awning(K, F, a, b, y, cloth, reach=1.15, drop=.5):
    """A striped awning from a to b along the wall F, its head at height y, with a valance and irons."""
    n = max(4, round((b - a) / .24)); t = np.linspace(0, 1, 6)
    for i in range(n):
        x = [a + (b - a) * (i + k) / n for k in (0, 1)]; V = [F(q, y - drop * s - .05 * math.sin(math.pi * s), .1 + reach * s) for s in t for q in x] + [F(q, y - drop - .17, .12 + reach) for q in x]
        K.add(cloth if i % 2 else 'linen', np.array(V), [j for k in range(6) for j in (2 * k, 2 * k + 1, 2 * k + 3, 2 * k + 2)], [4] * 6)
    u, v = F(1, 0) - F(0, 0), F(0, 0, 1) - F(0, 0)
    for x in (a + .03, b - .03): K.path('iron', frame(F(x, 0), v, u), [(.06, y - drop - .25), (reach + .08, y - drop - .03)], .025, -.012, .012, wob=0)


def shop(K, F, w, h, rng, door, plank):
    """Display windows over painted panels between posts, a fascia and an awning. Returns where the
    door is, in the bay nearest the middle if it has one; plank builds it."""
    n = max(2, round(w / 1.45)); bw = w / n; k = n // 2 if door else -1; paint = str(rng.choice(['shutgreen', 'shutred', 'door'])); T = lambda p, q, wd, o=0: K.path('timber', F, [p, q], wd, -.05, .05 + o)
    T((0, .08), (w, .08), .18, .02); T((0, h - .1), (w, h - .1), .2, .02)
    for i in range(n + 1): x = min(max(i * bw, .12), w - .12); T((x, .1), (x, h - .1), .22 if i in (0, n) else .16, .006)
    for i in range(n):
        a, b = i * bw + .13, (i + 1) * bw - .13
        if i == k: plank(K, F, (i + .5) * bw, bw); continue
        K.prism(paint, [(a - .04, .17), (b + .04, .17), (b + .04, .68), (a - .04, .68)], -.04, .03, F); K.prism(paint, [(a + .1, .27), (b - .1, .27), (b - .1, .58), (a + .1, .58)], .0, .05, F)
        window(K, F, a, .76, b, 2.16, lit=rng.random() < .55, d=.02, cols=max(2, round((b - a) / .42)), rows=2)
    K.prism(paint, [(.06, 2.3), (w - .06, 2.3), (w - .06, 2.62), (.06, 2.62)], -.02, .085, F)
    awning(K, F, .1, w - .1, 2.64, str(rng.choice(CLOTHS))); return (k + .5) * bw if door else None


def arcade(K, F, w, h, thick=.5):
    """A wall of stone arches on piers, thick inwards from F, open beneath."""
    n = max(1, round(w / 2.5)); bw = w / n; r = min(.97, bw / 2 - .24); hs = min(1.5, h - r - .36); arc = np.linspace(0, math.pi, 17); holes = []
    for i in range(n):
        m = (i + .5) * bw; P = np.array([(i * bw, 0), (m - r, 0)] + [(m - r * math.cos(t), hs + r * math.sin(t)) for t in arc] + [(m + r, 0), ((i + 1) * bw, 0), ((i + 1) * bw, h), (i * bw, h)])
        K.loft('mortar', [np.array([F(x, y, d) for x, y in P]) for d in (-thick, 0)], earclip(P)); holes += arch_holes(m, hs, r + .27); voussoirs(K, F, m, hs, r, 11, d=.1, wd=.26)
        for s in (-1, 1): a, b = sorted((m + s * (r - .05), min(max(m + s * (r + .24), .0), w))); K.prism('sand', [(a, hs - .16), (b, hs - .16), (b, hs), (a, hs)], -thick, .12, F)
    stones(K, F, w, h, holes, row=.3, d=.06)


def turret(K, c, outside, z, floors, hs, opt, shell, r=1.15):
    """An eight-sided turret about c, on a stone corbel, its storeys level with the house's, under a
    spire. outside(p): whether a face there is clear of the house. shell builds a storey's walls."""
    c = np.asarray(c, float); ang = (np.arange(8) + .5) * math.pi / 4; ring = lambda q: c + q * np.stack([np.cos(ang), np.sin(ang)], 1); at = lambda q, h: np.column_stack([ring(q), np.full(8, h)]); cap = earclip(ring(1.))
    K.loft('sand', [at(q * r, z + h) for q, h in ((.12, -1.45), (.3, -1.38), (.42, -1.0), (.68, -.62), (.74, -.55), (.97, -.16), (1.06, -.1), (1.06, 0))], cap); top = z + floors * hs + .55; K.loft('plaster', [at(r, top - .55), at(r, top)], cap); P = ring(r)
    free = [outside((a + b) / 2 + np.array([b[1] - a[1], a[0] - b[0]]) / np.linalg.norm(b - a) * .1) for a, b in zip(P, np.roll(P, -1, 0))]; walls = [shell(K, 'plaster', P, [.14 * q for q in free], z + f * hs, z + (f + 1) * hs) for f in range(floors)]
    for i in range(8):
        a, b = P[i], P[(i + 1) % 8]; u = (b - a) / np.linalg.norm(b - a); n = np.array([u[1], -u[0]]); w = float(np.linalg.norm(b - a))
        if not free[i]: continue
        for f in range(floors): storey(K, walls[f][i][0], w, hs, 'w' if (i + f) % 2 == 0 or floors == 1 else 'x', dict(opt, box=0))
        K.path('timber', frame((*a, top), (*u, 0), (*n, 0)), [(0, -.12), (w, -.12)], .2, -.05, .07, wob=0)
    R0, H = r + .32, 3.3; K.loft('wood', [at(q * R0 - .04, top + h) for q, h in ((1, -.12), (.62, .95), (.02, H - .06))], cap); E = ring(R0); bell = lambda s: np.interp(s, [0, .32, 1], [1, .62, 0])  # a little concave, as shingled spires are
    for i in range(8):
        a, b = E[i], E[(i + 1) % 8]; m = (a + b) / 2; u = (b - a) / np.linalg.norm(b - a); half = np.linalg.norm(b - a) / 2; S = math.hypot(np.linalg.norm(m - c), H)
        def fn(x, s, m=m, u=u): q = bell(np.clip(s / S, 0, 1)); hgt = np.interp(s / S, [0, .32, 1], [-.08, 1.0, H]); xy = c + (m - c) * np.asarray(q)[..., None] + u * np.asarray(x + 0. * s)[..., None]; return np.concatenate([xy, np.broadcast_to(np.asarray(top + hgt + 0. * x)[..., None], xy.shape[:-1] + (1,))], -1)
        cover(K, ST.roof, fn, lambda s: (-half * float(bell(s / S)), half * float(bell(s / S))), S - .12, .17)
        K_ = [np.array([*(c + (a - c) * q), top + h + .03]) for q, h in ((1, -.08), (.62, 1.0), (.03, H - .03))]
        for p, q in zip(K_, K_[1:]): caps(K, 'slatecap' if ST.roof == 'slate' else 'cap', p, q, r=.065)
    K.loft('gold', [at(q, top + H + h) for q, h in ((.03, -.15), (.04, .1), (.13, .2), (.15, .29), (.1, .4), (.02, .46), (.012, .95))], cap)
