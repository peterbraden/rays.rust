"""Site plan of the steep village: lanes that climb and bend, and what stands between them. Geometry only, no meshes.

Everything is polar about the centre of the bay: t is the angle clockwise from north, r the distance. Lane i runs in front of
row i. f(i, t) is its upper edge, where the fronts of row i stand; b(i, t) is the lower edge of lane i + 1, where row i ends;
z(i, t) is its height. Each house is then fitted: depth from b - f, storey height from the difference of the two lanes.
"""
import math
from types import SimpleNamespace as NS
import numpy as np

pi = math.pi


class Site:
    def __init__(s, rc, span, plan, widths, doors, d0=11., l0=3., first=3.8, rise=5.8, pitch=12.2, climb=4.4, wall=16.2, steepest=.12, bend=1.7):
        s.rc, s.plan, s.widths, s.doors, s.n, s.wall = rc, plan, widths, doors, len(plan), wall; s.a, s.b_ = np.radians(span); s.c = np.array([0., -rc]); s.climb, s.steepest, s.bend = climb, steepest, bend
        s.front = [rc] + [rc + d0 + l0 + pitch * i for i in range(s.n)]; s.level = [0.] + [first + rise * i for i in range(s.n)]; s.top = s.front[-1] + 38.; s.rows = [s.row(i) for i in range(s.n)]; s.knots = [None] + [s.profile(i) for i in range(1, s.n + 1)]; s.fit()

    # ---- the lanes
    def f(s, i, t):
        if i == 0: return s.rc + 0 * np.asarray(t, float)
        m = np.asarray(t, float) * s.front[i]; return s.front[i] + s.bend * np.sin(2 * pi * m / 54 + .45 * i) + .45 * np.sin(2 * pi * m / 25 + 1.1 * i)

    def w(s, i, t): m = np.asarray(t, float) * s.front[i]; return 2.75 + .3 * np.sin(m / 7 + i)
    def b(s, i, t): return s.f(i + 1, t) - s.w(i + 1, t)

    def ideal(s, i, t):
        t = np.clip(t, s.a, s.b_); m = t * s.front[i]; return s.level[i] + s.climb * ((s.b_ - t) / (s.b_ - s.a)) ** 1.1 + .22 * np.sin(2 * pi * m / 38 + 2 * i)

    def z(s, i, t): return 0. * np.asarray(t, float) if i == 0 else np.interp(t, *s.knots[i])

    def at(s, r, t): return s.c + r * np.array([math.sin(t), math.cos(t)])
    def polar(s, p): q = np.asarray(p) - s.c; return np.hypot(q[..., 0], q[..., 1]), np.arctan2(q[..., 0], q[..., 1])

    # ---- plan
    def block(s, i, t0, W):
        """Straight group of houses whose two front corners lie on the lane; moved back where the lane bulges into it."""
        p = s.at(float(s.f(i, t0)), t0); lo, hi = t0 - .6, t0 + .6
        for _ in range(40):
            h = (lo + hi) / 2; r, t = s.polar(p + W * np.array([math.cos(h), -math.sin(h)])); lo, hi = (h, hi) if r > s.f(i, t) else (lo, h)
        u, v = np.array([math.cos(h), -math.sin(h)]), np.array([math.sin(h), math.cos(h)]); r, t = s.polar(p + np.outer(np.linspace(0, W, 25), u)); return NS(p=p + v * max(0., float((s.f(i, t) - r).max())), u=u, v=v, th=h, W=W, t0=t0, t1=float(t[-1]))

    def slot(s, i, c, A=None, B=None):
        """Space between two blocks as seen from a stair at angle c: distance of both walls from its axis, below and above."""
        o = s.at(float(s.f(i, c)), c); u, v = np.array([math.cos(c), -math.sin(c)]), np.array([math.sin(c), math.cos(c)]); run = float(s.b(i, c) - s.f(i, c)); out = []
        for q, e in ((A, 1), (B, 0)):
            if q is None: d = s.b_ if e == 0 else s.a; p, w = s.at(s.front[i], d), np.array([math.sin(d), math.cos(d)])
            else: p, w = q.p + q.u * q.W * e, q.v
            out += [float((p + w * ((y - (p - o) @ v) / (w @ v)) - o) @ u) for y in (0., run)]
        return NS(o=o, th=c, u=u, v=v, run=run, sides=out, clear=min(out[2] - out[0], out[3] - out[1]), bottom=out[2] - out[0])

    def row(s, i):
        G = lambda e: sum(s.widths[n] + .02 for n in e); start = s.a
        for _ in range(12):
            t = start; out = []; prev = None; want = None
            for e in s.plan[i]:
                if not isinstance(e, list): want = e; continue
                W = G(e)
                if prev is None: B = s.block(i, t, W)
                else:
                    w = want[1] or s.wall; lo, hi = 0., .16
                    for _ in range(30):
                        g = (lo + hi) / 2; B = s.block(i, prev.t1 + g, W); q = s.slot(i, prev.t1 + g / 2, prev, B); lo, hi = (g, hi) if q.clear < w else (lo, g)
                    q.kind = want[0]; out.append(q)
                B.kind = 'houses'; B.names = e; out.append(B); prev = B
            rest = (s.b_ - prev.t1) - (start - s.a)
            if abs(rest) < 1e-4: break
            start += rest / 2
        assert start > s.a + .8 / s.front[i], (i, 'row too long by', (s.a - start) * 2 * s.front[i]); A, B = out[0], out[-1]
        for q in (s.slot(i, (s.a + A.t0) / 2, None, A), s.slot(i, (B.t1 + s.b_) / 2, B, None)): q.kind = 'bed'; out.append(q)
        return out

    # ---- heights
    def profile(s, i):
        """The ideal climb, made level at the foot and the head of every stair."""
        I = []
        for j, foot in ((i, 1), (i - 1, 0)):
            if j >= s.n: continue
            for q in s.rows[j]:
                if q.kind in ('houses', 'bed'): continue
                e = max(abs(v) for v in q.sides) + .15; e = 12.5 if q.kind == 'imperial' and not foot else e; I.append([q.th - e / s.front[i], q.th + e / s.front[i]])
        I.sort(); M = []
        for q in I:
            if M and q[0] < M[-1][1] + 1. / s.front[i]: M[-1][1] = max(M[-1][1], q[1])
            else: M.append(q)
        seg = []  # nodes: a level stretch, or a point on a slope
        for p, q in M: seg.append((max(p, s.a), min(q, s.b_)))
        for p, q in zip([s.a] + [m[1] for m in M], [m[0] for m in M] + [s.b_]):
            if q - p > .012: n = max(2, int((q - p) / .03)); seg += [(v, v) for v in np.linspace(p, q, n + 1)[(1 if p > s.a else 0):(-1 if q < s.b_ else None)]]
        seg.sort(); A = np.array(seg); m = len(A); r = s.front[i]; want = np.array([float(np.mean(s.ideal(i, np.linspace(p, q, 9)))) for p, q in A]); wt = .02 + (A[:, 1] - A[:, 0]) * 3; L = np.maximum((A[1:, 0] - A[:-1, 1]) * r, .05); y = want.copy(); g = s.steepest
        for _ in range(400):  # as close to the ideal as a lane of limited gradient can get
            d = np.diff(y) / L; o = np.abs(d) > g; o = o if _ == 0 else o | held; held = o; Q = np.diag(wt); e = wt * want
            for k in np.nonzero(o)[0]: c = 60. / L[k] ** 2; h = np.sign(d[k]) * g * .97 * L[k]; Q[k, k] += c; Q[k + 1, k + 1] += c; Q[k, k + 1] -= c; Q[k + 1, k] -= c; e[k] -= c * h; e[k + 1] += c * h
            n = np.linalg.solve(Q, e)
            if np.abs(n - y).max() < 1e-5: break
            y = n
        return A.ravel() + np.tile([0, 1e-7], m), np.repeat(y, 2)

    def fit(s):
        """Floor level, depth and height of the ground behind for every house; rise for every stair."""
        s.houses = []; s.ways = []; k = 0
        for i, row in enumerate(s.rows):
            for q in row:
                if q.kind != 'houses':
                    q.row = i; q.z = float(s.z(i, q.th)); q.rise = float(s.z(i + 1, q.th)) - q.z; s.ways.append(q); continue
                x = 0.
                for j, n in enumerate(q.names):
                    w = s.widths[n]; back = (0., .45, .2, .6, 0., .3)[k % 6] if i and len(q.names) > 1 else 0.; k += 1; p = q.p + q.u * (x + .01) + q.v * back; X = p + np.outer(np.linspace(0, w, 9), q.u); D = 14.
                    while True:
                        r, t = s.polar(X + q.v * D)
                        if (r <= s.b(i, t)).all(): break
                        D -= .02
                    door = s.doors[n]; z = 0. if i == 0 else float(s.z(i, s.polar(p + q.u * door[0])[1])); r, t = s.polar(p + q.u * door[1] + q.v * D); _, t = s.polar(p + q.u * door[1] + q.v * D)
                    s.houses.append(NS(name=n, row=i, p=p, u=q.u, v=q.v, th=q.th, W=w, D=D, z=z, rise=float(s.z(i + 1, t)) - z, side=(j == 0, j == len(q.names) - 1), rear=s.polar(X[[0, -1]] + q.v * D))); x += w + .02

    def edge(s, i, t):
        """Lower edge of the made ground of lane i + 1: against the backs of the houses, or across the head of a stair."""
        r = s.b(i, t).copy(); line = lambda p, v: ((p - s.c) @ v) / (np.sin(t) * v[0] + np.cos(t) * v[1])
        for q in s.rows[i]:
            if q.kind != 'houses': o = q.o + q.v * q.run; m = np.abs(t - q.th) < (max(abs(v) for v in q.sides)) / s.front[i]; r = np.where(m, line(o, q.v), r)
        for h in s.houses:
            if h.row == i: m = (t >= h.rear[1][0]) & (t <= h.rear[1][1]); r = np.where(m, line(h.p + h.v * (h.D - .15), h.v), r)
        return r

    def report(s):
        t = np.linspace(s.a, s.b_, 4000); g = [np.abs(np.gradient(s.z(i, t), t * s.front[i])).max() for i in range(1, s.n + 1)]; hill = [h for h in s.houses if h.row]
        return dict(grade=[round(float(v), 3) for v in g], climb=[round(float(np.ptp(s.z(i, t))), 2) for i in range(1, s.n + 1)], depth=[round(v, 2) for v in (min(h.D for h in s.houses), max(h.D for h in s.houses))], storey=[round(v / 2, 2) for v in (min(h.rise for h in hill), max(h.rise for h in hill))], riva=[(h.name, round(h.rise, 2), round(h.D, 1)) for h in s.houses if not h.row], ways=[(q.kind, q.row, round(q.rise, 2), round(q.run, 2), [round(v, 1) for v in q.sides]) for q in s.ways], heading=[[round(math.degrees(q.th - (q.t0 + q.t1) / 2)) for q in r if q.kind == 'houses'] for r in s.rows])
