"""Mesh primitives: triangulation, chamfers, outward winding, smooth normals.

Each vertex carries _RND (one random value per beam, tile or stone) and _LOC (coordinates local to
that piece, along its length first), so that wood grain follows each beam.
"""
import math
import numpy as np
from .palette import MATERIALS
from .rng import N, R

Z = np.array([0, 0, 1.])
A, B_ = .29289, .5  # 45-degree point of a rounded edge


def frame(o, u, n):
    """Wall-local frame: (a along, b up, d outward) -> xyz."""
    o, u, n = (np.array(v, float) for v in (o, u, n))
    return lambda a, b, d=0: o + u * a + Z * b + n * d


def fan(loops, sizes):
    """Triangulate convex polygons."""
    loops, sizes = np.asarray(loops, int).ravel(), np.asarray(sizes, int)
    start = np.concatenate([[0], np.cumsum(sizes)[:-1]])
    out = []
    for n in np.unique(sizes):
        f = loops[start[sizes == n][:, None] + np.arange(n)]
        for i in range(1, n - 1):
            out.append(f[:, [0, i, i + 1]])
    return np.concatenate(out)


def area2(P):
    x, y = P[:, 0], P[:, 1]
    return float(np.sum(x * np.roll(y, -1) - np.roll(x, -1) * y))


def earclip(P):
    """Triangulate a simple counter-clockwise polygon, concave or not."""
    ix, out = list(range(len(P))), []
    cr = lambda a, b, c: (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    while len(ix) > 3:
        for k in range(len(ix)):
            i, j, l = ix[k - 1], ix[k], ix[(k + 1) % len(ix)]
            a, b, c = P[i], P[j], P[l]
            if cr(a, b, c) <= 1e-12:
                continue
            if any(cr(a, b, P[q]) >= 0 and cr(b, c, P[q]) >= 0 and cr(c, a, P[q]) >= 0 for q in ix if q not in (i, j, l)):
                continue
            out.append((i, j, l)); ix.pop(k); break
        else:  # only collinear points left
            ix.pop(min(range(len(ix)), key=lambda k: abs(cr(P[ix[k - 1]], P[ix[k]], P[ix[(k + 1) % len(ix)]]))))
    return np.array(out + [tuple(ix)])


def bridge_holes(P, holes):
    """Join polygon holes to the outline by slits. Returns the points and one index loop, counter-clockwise."""
    pts = [tuple(p) for p in P]; loop = list(range(len(pts))); rings = []
    for h in holes:
        h = np.asarray(h, float); h = h[::-1] if area2(h) > 0 else h; rings.append(list(range(len(pts), len(pts) + len(h)))); pts += [tuple(p) for p in h]
    X = np.array(pts); cr = lambda a, b, c: (b[..., 0] - a[..., 0]) * (c[..., 1] - a[..., 1]) - (b[..., 1] - a[..., 1]) * (c[..., 0] - a[..., 0]); todo = sorted(rings, key=lambda r: -X[r, 0].max())
    while todo:
        ring = todo.pop(0); E = [(a, b) for r in [loop, ring, *todo] for a, b in zip(r, r[1:] + r[:1])]; A, B = X[[e[0] for e in E]], X[[e[1] for e in E]]
        for d, i, j in sorted((float(np.sum((X[a] - X[b]) ** 2)), i, j) for i, a in enumerate(loop) for j, b in enumerate(ring)):
            p, q = X[loop[i]], X[ring[j]]; s = (cr(p, q, A) * cr(p, q, B) < -1e-14) & (cr(A, B, p) * cr(A, B, q) < -1e-14); on = lambda c: (np.abs(cr(p, q, c)) < 1e-9) & (((c - p) * (q - p)).sum(-1) > 1e-9) & (((c - q) * (p - q)).sum(-1) > 1e-9)
            u, v = X[loop[i - 1]], X[loop[(i + 1) % len(loop)]]; l1, l2 = cr(u, p, q), cr(p, v, q)  # q must lie inside the corner at this visit of p
            if not s.any() and not on(A).any() and ((l1 > 1e-12 and l2 > 1e-12) if cr(u, p, v) > 0 else (l1 > 1e-12 or l2 > 1e-12)): break
        else: raise ValueError('no bridge to an opening')
        loop = loop[:i + 1] + ring[j:] + ring[:j + 1] + loop[i:]
    return X, loop


def clip_loop(X, loop):
    """Ear clipping for a loop that may visit a point twice."""
    ix, out = list(loop), []; cr = lambda a, b, c: (b[..., 0] - a[..., 0]) * (c[..., 1] - a[..., 1]) - (b[..., 1] - a[..., 1]) * (c[..., 0] - a[..., 0])
    while len(ix) > 3:
        Q = X[ix]; best = None
        for k in range(len(ix)):
            a, b, c = Q[k - 1], Q[k], Q[(k + 1) % len(ix)]; s = cr(a, b, c)
            if s <= 1e-12: continue
            other = (np.abs(Q - a).sum(1) > 1e-9) & (np.abs(Q - b).sum(1) > 1e-9) & (np.abs(Q - c).sum(1) > 1e-9)
            if (other & (cr(a, b, Q) >= -1e-12) & (cr(b, c, Q) >= -1e-12) & (cr(c, a, Q) >= -1e-12)).any(): continue
            f = s / max(((a - b) ** 2).sum(), ((b - c) ** 2).sum(), ((c - a) ** 2).sum())
            if best is None or f > best[0]: best = (f, k)
        assert best, 'cannot triangulate wall'
        k = best[1]; out.append((ix[k - 1], ix[k], ix[(k + 1) % len(ix)])); ix.pop(k)
    return np.array(out + [tuple(ix)])


def inset(P, t):
    """Move every edge of a counter-clockwise polygon inwards by t."""
    d = np.roll(P, -1, 0) - P
    d /= np.linalg.norm(d, axis=1)[:, None]
    n = np.stack([-d[:, 1], d[:, 0]], 1)
    m = np.roll(n, 1, 0)
    return P + t * (n + m) / np.maximum(1 + (n * m).sum(1), .25)[:, None]


def rounded(P, r):
    """Replace each corner by three points on a small arc."""
    e = np.roll(P, -1, 0) - P
    e /= np.linalg.norm(e, axis=1)[:, None]
    p = -np.roll(e, 1, 0)
    return np.stack([P + p * r, P + (p + e) * r * A, P + e * r], 1).reshape(-1, 2)


def volume(V, F):
    c = V.mean(0)
    a, b, d = (V[F[:, i]] - c for i in range(3))
    return float(np.einsum('ij,ij->', a, np.cross(b, d)) / 6)


FINE = [True]  # off for things seen only from afar: no chamfers, straighter beams, tiles without undersides. The shapes' random numbers are the same.
bevel = lambda k: MATERIALS[k].get('bevel', 0) if FINE[0] else 0


class Builder:
    """Accumulates the pieces made of one material."""

    def __init__(s, material):
        s.material, s.move = material, None  # move: see settle.py
        s.V, s.F, s.loc, s.rnd, s.n, s.solids = [], [], [], [], 0, []

    def add(s, V, tris, loc=None, rnd=None, M=None, closed=False):
        V = np.asarray(V, float).reshape(-1, 3)
        if loc is None:
            loc = V + N.uniform(0, 50, 3)
        if rnd is None:
            rnd = R.random()
        if M is not None:
            V = V @ M[:3, :3].T + M[:3, 3]
        tris = np.asarray(tris, int)
        if closed and volume(V, tris) < 0:
            tris = tris[:, ::-1]
        if closed:
            s.solids.append((sum(map(len, s.F)), len(tris)))
        s.V.append(V); s.F.append(tris + s.n); s.loc.append(np.asarray(loc, float).reshape(-1, 3))
        s.rnd.append(np.broadcast_to(np.asarray(rnd, float), (len(V),))); s.n += len(V)

    def arrays(s, bent=False):
        """Points, triangles, local coordinates, random values. bent: as written to the file, long pieces divided and moved."""
        a = tuple(np.concatenate(a) for a in (s.V, s.F, s.loc, s.rnd))
        if bent and s.move: from .settle import divide; V, *r = divide(*a, s.move); return (s.move(V), *r)
        return a


def smooth_normals(V, F):
    """Angle-weighted vertex normals."""
    P = V[F]; n = np.cross(P[:, 1] - P[:, 0], P[:, 2] - P[:, 0]); n /= np.linalg.norm(n, axis=1)[:, None] + 1e-20
    out = np.zeros_like(V)
    for i in range(3):
        a, b = P[:, (i + 1) % 3] - P[:, i], P[:, (i + 2) % 3] - P[:, i]
        c = (a * b).sum(1) / (np.linalg.norm(a, axis=1) * np.linalg.norm(b, axis=1) + 1e-20)
        np.add.at(out, F[:, i], n * np.arccos(np.clip(c, -1, 1))[:, None])
    return out / (np.linalg.norm(out, axis=1)[:, None] + 1e-20)


def skin(m, k):
    """Quads joining k rings of m points."""
    i = (np.arange(k - 1)[:, None] * m + np.arange(m)).reshape(-1, 1); j = (np.arange(k - 1)[:, None] * m + (np.arange(m) + 1) % m).reshape(-1, 1)
    return np.concatenate([np.hstack([i, j, j + m]), np.hstack([i, j + m, i + m])])


class Kit:
    """One object (house, church, prop): builders by material, plus a current transform."""

    def __init__(s, alias=None):
        s.b, s.M, s.alias = {}, np.eye(4), alias or {}  # alias: region-specific material for a generic name
        s.walls, s.later, s.anchors = {}, [], []  # walls awaiting their openings; work to do after that; places for flowers

    def wall(s, k, F, poly, t):
        """Wall of thickness t behind frame F. Openings are added with open(); finish() builds the mesh."""
        s.walls[id(F)] = dict(k=k, F=F, poly=np.array(poly, float), t=t, M=s.M.copy(), holes=[])

    def open(s, F, poly):
        """Cut an opening. Returns False if there is no wall here or the opening does not fit inside it."""
        w = s.walls.get(id(F)); poly = np.array(poly, float)
        if w is None: return False
        P = w['poly']; Q = np.roll(P, -1, 0); e = Q - P; r = poly[:, None] - P[None]; t = np.clip((r * e).sum(-1) / (e * e).sum(-1), 0, 1); near = np.linalg.norm(r - t[..., None] * e, axis=-1).min()
        y = poly[:, 1:2]; dy = np.where(Q[:, 1] == P[:, 1], 1, Q[:, 1] - P[:, 1]); inside = (((P[None, :, 1] > y) != (Q[None, :, 1] > y)) & (poly[:, :1] < e[:, 0] * (y - P[:, 1]) / dy + P[:, 0])).sum(1) % 2 == 1
        if near < .02 or not inside.all(): return False
        if any((poly.min(0) < h.max(0) + .01).all() and (poly.max(0) > h.min(0) - .01).all() for h in w['holes']): return False
        w['holes'].append(poly); return True

    def finish(s):
        M0 = s.M
        for w in s.walls.values():
            P = w['poly']; P = P if area2(P) > 0 else P[::-1]; X, loop = bridge_holes(P, w['holes']); T = clip_loop(X, loop) if len(loop) > 3 else np.array([loop]); n = len(X); V = [w['F'](a, b, d) for d in (-w['t'], 0) for a, b in X]; side = []; i = 0
            for m in [len(P)] + [len(h) for h in w['holes']]:
                for j in range(m): a, b = i + j, i + (j + 1) % m; side += [(a, b, b + n), (a, b + n, a + n)]
                i += m
            s.M = w['M']; s[w['k']].add(V, np.concatenate([T[:, ::-1], T + n, side]), M=s.M, closed=True)
        for M, f in s.later: s.M = M; f()
        s.M = M0; s.later = []

    def __getitem__(s, k):
        return s.b.setdefault(k, Builder(s.alias.get(k, k)))

    def add(s, k, V, loops, sizes, closed=False, **a):
        s[k].add(V, fan(loops, sizes), M=s.M, closed=closed, **a)

    def loft(s, k, rings, cap, loc=None, rnd=None):
        m = len(rings[0]); V = np.concatenate(rings)
        s[k].add(V, np.concatenate([cap[:, ::-1], skin(m, len(rings)), cap + m * (len(rings) - 1)]), M=s.M, loc=loc, rnd=rnd, closed=True)

    def slab(s, k, V, na, nb):
        """Closed plate between two na x nb point grids, listed one after the other."""
        i = (np.arange(na - 1)[:, None] * nb + np.arange(nb - 1)).reshape(-1, 1); T = na * nb
        top = np.concatenate([i + [0, 1, nb + 1], i + [0, nb + 1, nb]])
        rim = [a for a in range(nb)] + [a * nb + nb - 1 for a in range(1, na)] + [(na - 1) * nb + b for b in range(nb - 2, -1, -1)] + [a * nb for a in range(na - 2, 0, -1)]
        side = [t for a, b in zip(rim, rim[1:] + rim[:1]) for t in ((b, a, a + T), (b, a + T, b + T))]
        s[k].add(V, np.concatenate([top, top[:, ::-1] + T, side]), M=s.M, closed=True)

    def box(s, k, lo, hi, j=0, rnd=None):
        """Axis-aligned box; j jitters its corners."""
        lo, hi = np.array(lo, float), np.array(hi, float); J = np.zeros((8, 3))
        if j: J = N.uniform(-j, j, (8, 3))
        P = np.array([(lo[0], lo[1]), (hi[0], lo[1]), (hi[0], hi[1]), (lo[0], hi[1])])
        w = min(bevel(k), .3 * float((hi - lo).min()))
        if w:
            q = [(lo[2], w), (lo[2] + A * w, A * w), (lo[2] + w, 0), (hi[2] - w, 0), (hi[2] - A * w, A * w), (hi[2], w)]
            rings = [np.column_stack([rounded(inset(P, t), max(w - t, .15 * w)), np.full(12, z)]) for z, t in q]
        else:
            rings = [np.column_stack([P, np.full(4, z)]) for z in (lo[2], hi[2])]
        if j:
            for r in rings:
                f = (r - lo) / (hi - lo); x, y, z = f.T
                W = np.stack([(1-x)*(1-y)*(1-z), x*(1-y)*(1-z), x*y*(1-z), (1-x)*y*(1-z), (1-x)*(1-y)*z, x*(1-y)*z, x*y*z, (1-x)*y*z], 1)
                r += W @ J
        s.loft(k, rings, fan(np.arange(len(rings[0])), [len(rings[0])]), rnd=rnd)

    def prism(s, k, poly, d0, d1, F, rnd=None):
        """Extrude a polygon drawn on frame F from depth d0 to d1; the d1 face is chamfered."""
        P = np.array(poly, float); keep = np.linalg.norm(P - np.roll(P, 1, 0), axis=1) > 1e-6; P = P[keep]
        if area2(P) < 0: P = P[::-1]
        w = min(bevel(k), .25 * float(np.linalg.norm(P - np.roll(P, 1, 0), axis=1).min()), .4 * abs(d1 - d0))
        rd = (lambda Q, r: rounded(Q, r)) if w and len(P) <= 8 else (lambda Q, r: Q)
        q = [(d0, 0), (d1 - w, 0), (d1 - A * w, A * w), (d1, w)] if w else [(d0, 0), (d1, 0)]
        flat = [(rd(inset(P, t) if t else P, max(w - t, .15 * w)), d) for d, t in q]
        s.loft(k, [np.array([F(a, b, d) for a, b in Q]) for Q, d in flat], earclip(flat[0][0]), rnd=rnd)

    def path(s, k, F, pts, w, d0, d1, wob=.012, taper=0):
        """Beam of width w along a polyline drawn on frame F, slightly bowed and uneven, with chamfered edges."""
        P = np.array(pts, float); seg = np.linalg.norm(np.diff(P, axis=0), axis=1); c = np.concatenate([[0], np.cumsum(seg)])
        n = max(len(P) * (1 if len(P) < 3 else 3), int(c[-1] / .5) + 2) if FINE[0] else len(P) + 1; t = np.linspace(0, c[-1], n)
        Q = np.stack([np.interp(t, c, P[:, i]) for i in (0, 1)], 1); T = np.gradient(Q, axis=0); T /= np.linalg.norm(T, axis=1)[:, None]
        q = np.stack([-T[:, 1], T[:, 0]], 1)
        ph = R.random() * 9; of = N.uniform(0, 60, 3); d1 = d1 + R.uniform(0, .012)
        e = min(bevel(k), .3 * w * (1 - abs(taper) / 2 if abs(taper) < 1.9 else .1), .3 * abs(d1 - d0), .3 * (t[1] - t[0]))
        st = [(i, 0., 0.) for i in range(n)]  # (station, shift along the beam, section inset)
        if e: st = [(0, 0, e), (0, A * e, A * e), (0, e, 0)] + st[1:-1] + [(n - 1, -e, 0), (n - 1, -A * e, A * e), (n - 1, 0, e)]
        rings, loc = [], []
        for i, sh, ins in st:
            ww = w / 2 * (1 + taper * (t[i] / c[-1] - .5)) * (1 + .06 * math.sin(ph + t[i] * 2.1)); y = wob * math.sin(ph * 2 + t[i] * 1.3)
            S = np.array([(-ww, d0), (ww, d0), (ww, d1), (-ww, d1)])
            if e: S = rounded(inset(S, ins) if ins else S, max(e - ins, .15 * e))
            C = Q[i] + T[i] * sh
            rings.append(np.array([F(*(C + q[i] * (a + y)), d) for a, d in S])); loc += [(t[i] + sh + of[0], a + of[1], d + of[2]) for a, d in S]
        m = len(rings[0]); s.loft(k, rings, fan(np.arange(m), [m]), loc=loc)
