"""Building lines for a whole village of joined houses: rows of cells along the square and every lane.

Each side of a way is walked with the street on the right. Where a strip as deep as a house is
clear of ways, water, landmarks and earlier rows, a row may stand; it is divided into plots at the
way's corners and between them, broken by alleys (more of them further out), runs up against the
back of a row it meets, and crosses a narrow lane on an arch. What stands on the cells is
quarter.py's to choose.
"""
import math
import numpy as np
from .quarter import Row, right, turns, unit
from .rng import R, seed
from .terrain import AT, dist_path, in_poly, stream_y

WIDEST, NARROWEST, ALONE = 7.6, 4.3, 3.3  # plots (m); ALONE: the least beside a corner, as its house has two


def apart(P, Q, gap):
    """Whether two convex polygons stand at least gap apart."""
    for A in (P, Q):
        for a, b in zip(A, np.roll(A, -1, 0)):
            n = unit(right(b - a)); p, q = P @ n, Q @ n
            if max(q.min() - p.max(), p.min() - q.max()) >= gap: return True
    return False


class Line:
    """A building line: a polyline by its length, the street on its right."""
    def __init__(s, name, P, depth, reach, off_lane=None):
        s.name, s.P, s.depth, s.reach, s.lane = name, np.array(P, float), depth, reach, off_lane; d = np.diff(s.P, axis=0); l = np.linalg.norm(d, axis=1); s.c = np.concatenate([[0], np.cumsum(l)]); s.L = float(s.c[-1]); s.t = d / l[:, None]
        s.bends = [] if off_lane is not None else [(float(s.c[i]), turns(s.t[i - 1], s.t[i])) for i in range(1, len(s.t))]
    def at(s, d): return np.array([np.interp(d, s.c, s.P[:, k]) for k in (0, 1)])
    def way(s, d): i = int(np.clip(np.searchsorted(s.c, d, 'right') - 1, 0, len(s.t) - 1)); return s.t[i]
    def strip(s, a, b): t = s.way((a + b) / 2); m = s.at((a + b) / 2); h = (b - a) / 2; n = right(t) * s.depth; return np.array([m - t * h, m + t * h, m + t * h - n, m - t * h - n])


def lines():
    """The square's sides, clockwise from the Bruecke's mouth, then both sides of each lane."""
    S = AT.square[::-1]; out = []
    t = [unit(b - a) for a, b in zip(S, np.roll(S, -1, 0))]; n = [right(q) for q in t]; S = np.array([p - (n[i - 1] + n[i]) / (1 + n[i - 1] @ n[i]) * .3 for i, p in enumerate(S)])
    k = int(np.argmin(np.linalg.norm(S - (-3, 18.5), axis=1))); S = np.roll(S, -k, 0); mouth = S[-1] + (S[0] - S[-1]) * .72; out.append(Line('Square', [mouth, *S, mouth], 6.8, 99))
    for i in (0, 1, 2, 3, 5, 4):
        l = AT.lanes[i]; off = l.w / 2 + .5
        for sd in (1, -1): out.append(Line(l.name + ('L' if sd > 0 else 'R'), (l.P + l.N * sd * off)[::sd], 6.6 if l.paved else 5.8, 68 if l.paved else 50, l))
    return out


class Streets:
    """boxes: landmarks already standing."""
    def __init__(s, boxes): s.blocks = [b.pts()[[0, 1, 3, 2]] for b in boxes]; s.rows = []

    def clear(s, Q, over=None, against=None, gap=1.):
        """Whether a cell may stand on Q. over: a lane it may span; against: a row it may touch."""
        g = np.linspace(0, 1, 7); x, y = np.array([(Q[0] * (1 - a) + Q[1] * a) * (1 - b) + (Q[3] * (1 - a) + Q[2] * a) * b for a in g for b in g]).T
        if in_poly(x, y, AT.square).any() or (abs(y - stream_y(x)) < 11).any(): return False
        if any(l is not over and dist_path(x, y, l.P).min() < l.w / 2 + .2 for l in AT.lanes): return False
        return all(apart(Q, b, gap) for b in s.blocks) and all(apart(Q, c, -.15 if r is against else gap) for r in s.rows for c in r.quads())

    def runs(s, line):
        """Stretches of the line where a row's depth is clear."""
        out, a = [], None; near = lambda d: math.hypot(*(line.at(d) - AT.fountain)) < line.reach
        for d in np.arange(.5, line.L - .5, .25):
            ok = near(d) and s.clear(line.strip(d - .5, d + .5))
            if ok and a is None: a = d - .5
            if not ok and a is not None: out.append((a, d - .5 + .25)); a = None
        return out + ([(a, line.L)] if a is not None else [])

    def back(s, line, d, way):
        """The back of an earlier row which the line meets within a few metres of d: where along
        the line, its point there and the one behind it, the row and its cell."""
        for q in np.arange(0, 4, .05):
            e = d + way * q
            if not 0 <= e <= line.L: return None
            f = line.at(e); n = right(line.way(e))
            for r, row in enumerate(s.rows):
                for i, (a, b) in enumerate(zip(row.B, row.B[1:])):
                    u = unit(b - a); k = (f - a) @ u
                    if abs(turns(u, f - a)) > .04 or not -1.1 < k < np.linalg.norm(b - a) + 1.1: continue
                    h = u if u @ n < 0 else -u
                    if h @ -n < .8: continue
                    out = right(row.t[i]) * -.02; p = f + h * line.depth / (h @ -n)  # a hair behind it
                    if not on(row, p): continue
                    return e, f + out, p + out, r, i
        return None

    def arch(s, line):
        """Where a house on an arch can carry the line over a narrow lane."""
        for l in AT.lanes:
            if l is line.lane or l.w > 4.5: continue
            e = (l.P[:, None] - np.array([line.at(d) for d in np.arange(0, line.L, .25)])[None]); d = float(np.argmin((e ** 2).sum(-1).min(0))) * .25
            if (e ** 2).sum(-1).min() > .2 or abs(l.T[np.argmin((e ** 2).sum(-1).min(1))] @ right(line.way(d))) < .85: continue
            for w in (7.4, 7., 6.6, 6.4):
                for k in sorted(np.arange(-.8, .81, .2), key=abs):
                    t = line.way(d); a = line.at(d) + t * (k - w / 2); b = a + t * w; n = right(t) * line.depth; over = [q for q, _ in line.bends if d + k - w / 2 < q < d + k + w / 2]
                    if all(min(q - d - k + w / 2, d + k + w / 2 - q) < 1.3 for q in over) and s.clear(np.array([a, b, b - n, a - n]), over=l): yield d + k - w / 2, d + k + w / 2, a, b, l, over; break
                else: continue
                break

    def divide(s, line, a, b):
        """Stations from a to b: the line's corners, and plots of uneven width between."""
        fixed = [a] + [q for q, turn in line.bends if a + ALONE <= q <= b - ALONE and abs(turn) > .1] + [b]; out = [a]
        for p, q in zip(fixed, fixed[1:]):
            n = max(1, math.ceil((q - p) / WIDEST), round((q - p) / R.uniform(5.1, 6.3))); n = max(1, min(n, int((q - p) / NARROWEST)), math.ceil((q - p) / (WIDEST + .6))); w = np.array([R.uniform(.85, 1.15) for _ in range(n)]); out += list(p + (q - p) * np.cumsum(w / w.sum()))
        return out

    def alleys(s, a, b, line):
        """Break a stretch into rows."""
        out = []
        while True:
            k = float(np.interp(math.hypot(*(line.at(a) - AT.fountain)), [22, 65], [1, .3])); e = a + R.uniform(24, 46) * k; g = R.uniform(1.4, 2.6) + R.uniform(0, 7) * (1 - k)
            if b - e < 9 + g: return out + [(a, b)]
            out.append((a, e)); a = e + g

    def add(s, line, pts, corners, hosts, ends, arches):
        """A row of these stations, less any cell that doesn't fit, breaking it."""
        if len(pts) < 2: return
        row = Row(f'{line.name}{sum(r.name.startswith(line.name) for r in s.rows)}.', pts, line.depth, corners=corners, hosts=hosts, ends=ends); row.arches = arches; row.tall = line.name == 'Square'; row.far = float(np.linalg.norm(row.F.mean(0) - AT.fountain)) / 65
        paved = line.lane is None or line.lane.paved; row.shops = max(0., 2.4 - 2. * row.far) * paved; row.arcade = 2. * row.tall; row.turrets = paved and row.far < .8
        n = len(pts) - 1
        for i, Q in enumerate(row.quads()):
            host = s.rows[hosts[0][0]] if i == 0 and 0 in hosts else s.rows[hosts[-1][0]] if i == n - 1 and -1 in hosts else None; w, v = np.linalg.norm(Q[1] - Q[0]), np.linalg.norm(Q[2] - Q[3])
            if w >= 2.9 and v >= 2.4 and s.clear(Q, arches.get(i), host, .8): continue
            if i in arches: return
            cut = lambda lo, hi: dict(corners=[c - lo for c in corners if lo < c < hi], arches={k - lo: l for k, l in arches.items() if lo <= k < hi})
            s.add(line, pts[:i + 1], hosts={k: h for k, h in hosts.items() if k == 0 and i}, ends={k: e for k, e in ends.items() if k == 0 and i}, **cut(0, i))
            s.add(line, pts[i + 1:], hosts={k: h for k, h in hosts.items() if k == -1 and i < n - 1}, ends={k: e for k, e in ends.items() if k == -1 and i < n - 1}, **cut(i + 1, n)); return
        s.rows.append(row)

    def build(s, line):
        arches = list(s.arch(line)) if line.name == 'Square' else []; runs = s.runs(line)
        for A, B, pa, pb, l, over in arches:  # an arch joins what stands either side, but at a bend
            keep = []; before = after = None
            for a, b in runs:
                if b > A - 3 and a < A and not any(q < (A + B) / 2 for q in over): before = a
                elif b > A - 1 and a < A: keep.append((a, A - 1.5))
                if a < B + 3 and b > B and not any(q > (A + B) / 2 for q in over): after = b
                elif a < B + 1 and b > B: keep.append((B + 1.5, b))
                if b <= A - 3 or a >= B + 3: keep.append((a, b))
            pre = s.divide(line, before, A) if before is not None and A - before > ALONE else [A]; post = s.divide(line, B, after) if after is not None and after - B > ALONE else [B]
            pts = [line.at(q) for q in pre[:-1]] + [pa, pb] + [line.at(q) for q in post[1:]]; d = pre[:-1] + [A, B] + post[1:]
            s.add(line, pts, [i for i, q in enumerate(d) if any(abs(q - e) < .01 and abs(t) > .3 for e, t in line.bends)], {}, {}, {len(pre) - 1: l}); runs = keep
        for a, b in runs:
            ha, hb = s.back(line, a, -1), s.back(line, b, 1); a, b = ha[0] if ha else a, hb[0] if hb else b; parts = s.alleys(a, b, line)
            for k, (p, q) in enumerate(parts):
                if q - p < NARROWEST: continue
                d = s.divide(line, p, q); pts = [line.at(e) for e in d]; hosts, ends = {}, {}
                for h, e, hit in ((ha, 0, k == 0), (hb, -1, k == len(parts) - 1)):
                    if h and hit: pts[e] = h[1]; ends[e] = h[2]; hosts[e] = (h[3], h[4])
                s.add(line, pts, [i for i, e in enumerate(d) if any(abs(e - f) < .01 and abs(t) > .3 for f, t in line.bends)], hosts, ends, {})


def on(row, p):
    """Whether p is on the row's back."""
    return any(abs(turns(unit(b - a), p - a)) < .3 and -.5 < (p - a) @ unit(b - a) < np.linalg.norm(b - a) + .5 for a, b in zip(row.B, row.B[1:]))


def rows(boxes, sd):
    seed(sd); s = Streets(boxes)
    for l in lines(): s.build(l)
    return s.rows
