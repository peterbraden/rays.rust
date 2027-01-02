"""A village's plan, grown in the order one would: the road through, the site, the square, the
church, water, then lanes one after another from what is there, and plots along them.

After Emilien et al., Procedural Generation of Villages on Arbitrary Terrains (2012)."""
import math
from dataclasses import dataclass, field
import numpy as np
from scipy import ndimage
from scipy.sparse import csr_matrix
from scipy.sparse.csgraph import dijkstra
from .land import noise
from .lanes import Ways, along, ease, resample
from . import mill

ROAD, LANE, PATH = 'road', 'lane', 'path'
WIDTH = {ROAD: 6., LANE: 4., PATH: 2.4}
STAIRS = .2  # the grade from which a way is stepped


@dataclass
class Way:
    kind: str
    P: np.ndarray  # a point each 2 m or so
    far: np.ndarray  # how far each is from the square, by the ways
    name: str = ''


@dataclass
class Plot:
    """Where a house stands: its front from a to b, seen from the street left to right, and its back."""
    corners: np.ndarray  # a, b, behind b, behind a
    far: float
    way: int
    joined: bool = False  # shares a wall with the plot before it on its side
    fall: float = 0.  # how much the ground falls across it
    row: int = 0  # plots side by side with shared walls are of one


@dataclass
class Plan:
    land: object
    seed: int
    size: float = 120.  # metres by the ways over which it thins out
    centre: np.ndarray = None
    ways: list = field(default_factory=list)
    square: np.ndarray = None
    church: tuple = None  # middle, axis
    places: dict = field(default_factory=dict)  # landing, mill
    mill: tuple = None  # middle, way to the water
    plots: list = field(default_factory=list)
    gardens: np.ndarray = None  # on the fine grid: the plot each patch belongs to, or -1

    def points(self):
        return np.concatenate([w.P for w in self.ways]), np.concatenate([w.far for w in self.ways])


def pick(weight, rng):
    """A cell [row, column] at random by weight."""
    p = weight.ravel() / weight.sum()
    return np.unravel_index(rng.choice(len(p), p=p), weight.shape)


def entries(land, rng, k=3):
    """Where roads come in over the land's edges: on easy ground, low, and far apart."""
    n = land.n; i = np.arange(n); m = int(.12 * n)
    sides = [np.stack([i * 0, i], 1), np.stack([i * 0 + n - 1, i], 1), np.stack([i, i * 0], 1), np.stack([i, i * 0 + n - 1], 1)]
    found = []
    for s in sides:
        s = s[m:-m]; z = land.z[s[:, 0], s[:, 1]]; dry = (land.shore[s[:, 0], s[:, 1]] > 25) & (land.above[s[:, 0], s[:, 1]] > 1.5)
        if dry.mean() < .15: continue
        w = dry * np.exp(-land.slope[s[:, 0], s[:, 1]] / .08 - (z - z[dry].min()) / 14)
        a = s[rng.choice(len(s), p=w / w.sum())]; found.append((w.max(), np.array([a[1], a[0]]) * land.cell))
    rng.shuffle(found); found = [p for _, p in found]
    return found[:k]


def site(land, traffic, rng):
    """The middle of the village: level, dry, near the road and water, in the sun, commanding; how
    much each counts is the seed's, and one in three would sooner be safe than handy, and takes the height."""
    r = int(70 / land.cell); mean = lambda f: ndimage.uniform_filter(f, r)
    care = np.exp(rng.normal(0, .6, 4)) * ((.25, .2, 1, 5) if rng.random() < .35 else (1, 1, 1, 1))
    good = -mean(land.slope) / .07 - 3. * mean((land.above < 1.5).astype(float)) - 1.2 * care[0] * np.minimum(traffic, 300) / 90 - care[1] * np.minimum(land.shore, 400) / 130 + 2.5 * care[2] * mean(land.sun) + care[3] * np.clip(land.prominence, -20, 45) / 9
    m = int(.24 * land.n); inside = np.zeros_like(good, bool); inside[m:-m, m:-m] = True
    inside &= (land.shore > 14) & (land.above > 1.5) & (land.slope < .3)
    w = np.where(inside, np.exp(2.2 * (good - good[inside].max())), 0)
    i, j = pick(w, rng); return np.array([j, i]) * land.cell


def grow(land, seed, houses=90):
    rng = np.random.default_rng([seed, 9])
    G = np.stack(np.meshgrid(*[np.arange(land.n) * land.cell] * 2), -1); rough = np.clip(1.1 * noise(*G.transpose(2, 0, 1), 65, rng, 3) + .5, 0, 2)
    plan = Plan(land, seed, size=13. * math.sqrt(houses)); cart = Ways(land, True, rough); rough = 1.6 * np.clip(.9 * noise(*G.transpose(2, 0, 1), 34, rng, 3) + .5, 0, 2)
    ins = entries(land, rng)

    # The roads were there first, and the village grew by them; it drew them a little its way.
    far, way = cart.reach([ins[0]]); old = [way(p) for p in ins[1:]]
    mask = np.ones((land.n, land.n), bool)
    for P in old: q = (P / land.cell).astype(int); mask[q[:, 1], q[:, 0]] = False
    c = plan.centre = site(land, ndimage.distance_transform_edt(mask) * land.cell, rng)
    for p in ins:
        if not plan.ways: far, way = cart.reach([c]); P = way(p); start = 0.
        else:  # along a road already there as far as may be
            at, d = plan.points(); far, way = cart.reach(at, .45 * d); P = way(p); start = None
        add(plan, ROAD, P, start)
    square(plan, rng)

    # What draws the first lanes: the church on its rise, the water.
    near = lambda f, a, b: np.exp(-((f - a) / b) ** 2)
    off = np.hypot(*(G - c).transpose(2, 0, 1)); clear = ways_off(plan)
    foot = Ways(land, False, rough); flat = ndimage.uniform_filter(land.slope, int(28 / land.cell)); dry = (land.above > 1.8) & (land.shore > 16)
    w = near(off, 85, 35) * np.exp(-flat / .09 + land.prominence / 7) * dry * (clear > 24) * (flat < .32)
    if w.sum() > 0:
        i, j = pick(w ** 2, rng); p = G[i, j]; plan.church = (p, rng.uniform(-.12, .12)); reach_out(plan, foot, p, LANE, short=20, name='church'); foot = Ways(land, False, rough + 15. * (np.hypot(*(G - p).transpose(2, 0, 1)) < 23))  # no way through its yard
    run = mill.running(land); lake = land.out.max() > 30
    for name, wanted in (('landing', lake), ('mill', run.any())):
        if not wanted: continue
        shore = land.shore if name == 'landing' else ndimage.distance_transform_edt(~run) * land.cell; best, far, clear = (7, 70, 0) if name == 'landing' else (11, 130, 16)
        w = near(shore, best, 5) * np.exp(-off / far) * (land.slope < .4) * (ways_off(plan) > clear) * (off < 340)
        if name == 'mill': w = w * (off > 45) * (np.abs(G - c).max(-1) < 270) * keep_off(plan, G)
        at, d = plan.points(); w = w * np.exp(-np.minimum(foot.reach(at[d < 1.5 * plan.size], limit=900)[0], 1e4) / 90)  # on the village's own bank
        if w.sum() < 1e-9: continue
        i, j = pick(w ** 2, rng); p = G[i, j]
        if name == 'mill':
            plan.mill = mill.site(land, run, p)
            if plan.mill is None: continue
            p = mill.front(*plan.mill)
        plan.places[name] = p; reach_out(plan, foot, p, LANE, name=name)
        if name == 'mill': foot = Ways(land, False, rough + 15. * (np.hypot(*(G - plan.mill[0]).transpose(2, 0, 1)) < 9) + (15. * (np.hypot(*(G - plan.church[0]).transpose(2, 0, 1)) < 23) if plan.church else 0))  # nor through the mill

    # Lanes from what is there to good ground near it, until there are fronts enough; and every few,
    # a short cut between ends that are near but far apart by the ways.
    for k in range(60):
        fronts = sum(2 * float((np.hypot(*np.diff(w.P, axis=0).T) * np.exp(-(w.far[1:] / (1.45 * plan.size)) ** 4)).sum()) for w in plan.ways if w.kind != PATH)
        if fronts * .55 / 9 > houses: break
        if k % 2 and short_cut(plan, foot, rng): continue
        clear = ways_off(plan); at, d = plan.points(); ok = d < 1.5 * plan.size
        cost, way = foot.reach(at[ok], .6 * d[ok], limit=700)
        reach = rng.choice((38, 46, 62)); w = near(clear, reach, 8) * np.exp(-np.minimum(cost, 1e4) / (.42 * plan.size)) * dry * (flat < .42) * np.exp(-flat / .3 + 1.2 * land.sun) * keep_off(plan, G)
        if w.sum() < 1e-12: break
        i, j = pick(w ** 1.5, rng); p = G[i, j]
        add(plan, LANE, way(p))
    plan.plots = plots(plan, rng, houses); prune(plan); plan.gardens = gardens(plan)
    return plan


def keep_off(plan, G):
    if plan.church is None: return 1.
    return np.hypot(*(G - plan.church[0]).transpose(2, 0, 1)) > 34


def ways_off(plan):
    """Metres from the nearest way or the square, on the land's grid."""
    land = plan.land; mask = np.ones((land.n, land.n), bool)
    q = np.clip(np.round(plan.points()[0] / land.cell).astype(int), 0, land.n - 1); mask[q[:, 1], q[:, 0]] = False
    return ndimage.distance_transform_edt(mask) * land.cell


def add(plan, kind, P, start=None, name='', sigma=7.):
    """A way along P, begun where it leaves those there are."""
    P = np.asarray(P, float)
    if plan.ways:
        at, d = plan.points(); off = np.hypot(*(P[:, None] - at[None]).transpose(2, 0, 1))
        k = int(np.flatnonzero(off.min(1) < 4.5)[-1]) if (off.min(1) < 4.5).any() else 0
        if k >= len(P) - 2: return None
        q = int(off[k].argmin()); P = np.vstack([at[q], P[k + 1:]]); start = d[q]
    P = ease(P, sigma); plan.ways.append(Way(kind, P, start + along(P), name)); return plan.ways[-1]


def reach_out(plan, foot, p, kind, short=0., name=''):
    at, d = plan.points(); P = foot.reach(at, .5 * d)[1](p)
    if short:
        s = along(P); P = P[s < max(s[-1] - short, min(s[-1], 8.))]
    return add(plan, kind, P, name=name) if len(P) > 2 else None


def short_cut(plan, foot, rng):
    """A way between two places near one another but far apart by the ways: a lane if there is room
    for houses on it, else a footpath."""
    P, d = plan.points(); ids = np.concatenate([np.full(len(w.P), i) for i, w in enumerate(plan.ways)]); ok = np.flatnonzero(d < 260); gap = np.hypot(*(P[:, None] - P[None]).transpose(2, 0, 1))
    n = len(P); near = gap < 4.6; same = (ids[:, None] == ids[None]) & (np.abs(np.arange(n)[:, None] - np.arange(n)[None]) > 1); near &= ~same
    i, j = np.nonzero(near); by = dijkstra(csr_matrix((gap[i, j] + 1e-3, (i, j)), shape=(n, n)), indices=ok)[:, ok]; gap = gap[np.ix_(ok, ok)]
    w = (gap > 26) & (gap < 125) & (by > 2.3 * gap) & (by > 100) & (d[ok] + d[ok][:, None] < 2.6 * plan.size)
    if not w.any(): return False
    a, b = pick(w * np.minimum(by, 600) / np.maximum(gap, 1), rng); a, b = P[ok[a]], P[ok[b]]; Q = foot.reach([a])[1](b)
    off = np.hypot(*(Q[:, None] - P[None]).transpose(2, 0, 1)).min(1); inside = off[2:-2]
    if len(inside) < 3 or (inside < 6).mean() > .25 or along(Q)[-1] > 2.2 * math.dist(a, b): return False
    k = np.flatnonzero(off < 4.5); k = k[np.argmax(np.diff(k))] if len(k) > 1 else 0  # the longest run of it that is new
    last = k + 1 + int(np.argmax(off[k + 1:] < 4.5)) if (off[k + 1:] < 4.5).any() else len(Q) - 1
    a, b = (int(np.hypot(*(P - q).T).argmin()) for q in (Q[k], Q[last])); Q = np.vstack([P[a], Q[k + 1:last], P[b]])
    if along(Q)[-1] < 14: return False
    Q = ease(Q); s = along(Q); plan.ways.append(Way(LANE if s[-1] > 44 else PATH, Q, np.minimum(d[a] + s, d[b] + s[-1] - s))); return True


def prune(plan):
    """Lanes on which nobody came to live, and that lead to nothing else, were never trodden."""
    while True:
        lived = {p.way for p in plan.plots}; gone = None
        for k, w in enumerate(plan.ways):
            if w.kind == ROAD or w.name or k in lived: continue
            rest = np.concatenate([o.P for i, o in enumerate(plan.ways) if i != k]); off = np.hypot(*(rest[:, None] - w.P[None]).transpose(2, 0, 1))
            if sum(off[:, e].min() < 3 for e in (0, -1)) == 2: continue  # it joins two
            if any(i != k and np.hypot(*(w.P[3:] - o.P[0]).T).min(initial=9) < 3 for i, o in enumerate(plan.ways)): continue
            gone = k; break
        if gone is None: return
        plan.ways.pop(gone)
        for p in plan.plots: p.way -= p.way > gone


def square(plan, rng):
    """The road widened to one side, at its most level, and a lane round the back of it."""
    land, w = plan.land, plan.ways[0]; best = None
    # Both ways along the roads from the middle: the first two roads make one line through it.
    line = w.P; s0 = 0.
    other = next((o for o in plan.ways[1:] if o.far[0] < 12), None)
    if other is not None: line = np.vstack([other.P[::-1], w.P]); s0 = along(other.P)[-1]
    s = along(line); at = lambda q: np.array([np.interp(q, s, line[:, k]) for k in (0, 1)])
    for _ in range(40):
        long = rng.uniform(34, 52); deep = rng.uniform(17, 27); a = s0 + rng.uniform(-long, 0) if other is not None else rng.uniform(0, 10); b = a + long
        if a < 0 or b > s[-1]: continue
        front = np.array([at(q) for q in np.linspace(a, b, 12)]); t = front[-1] - front[0]; t /= np.linalg.norm(t)
        for side in (-1, 1):
            n = side * np.array([t[1], -t[0]]); taper = rng.uniform(-.25, .25, 2); c, d = front[-1] + n * deep * (1 + taper[0]) - t * rng.uniform(0, 7), front[0] + n * deep * (1 + taper[1]) + t * rng.uniform(0, 7)
            Q = np.vstack([front, c, d]); g = np.linspace(0, 1, 7)[:, None, None]; fill = (front * (1 - g) + np.linspace(d, c, 12) * g).reshape(-1, 2); z = land.height(*fill.T)
            bad = np.ptp(z) + 30 * (land.at(land.water.astype(float), *fill.T) > .2).any() + 4 * (land.at(land.above, *fill.T) < 1.2).any() - .07 * deep - .03 * long
            if best is None or bad < best[0]: best = (bad, Q, np.vstack([front[0], d, c, front[-1]]))
    if best is None: return
    plan.square = best[1]; add_round(plan, best[2])


def add_round(plan, P):
    at, d = plan.points(); start = d[np.hypot(*(at - P[0]).T).argmin()]; P = ease(P, 2.); plan.ways.append(Way(LANE, P, np.minimum(start + along(P), 60.), 'square'))


def inside(Q, x, y):
    """Whether points are in a polygon."""
    out = np.zeros(np.shape(x), bool)
    for (ax, ay), (bx, by) in zip(Q, np.roll(Q, -1, 0)):
        cut = (ay > y) != (by > y)
        out ^= cut & (x < (bx - ax) * (y - ay) / np.where(by == ay, 1e-9, by - ay) + ax)
    return out


def overlap(P, Q):
    """How deep two convex plots lie in one another (m; less than 0: how far apart, along an edge's normal)."""
    e = np.concatenate([np.roll(P, -1, 0) - P, np.roll(Q, -1, 0) - Q]); n = np.stack([-e[:, 1], e[:, 0]], 1) / np.hypot(*e.T)[:, None]; p, q = P @ n.T, Q @ n.T
    return float((np.minimum(p.max(0), q.max(0)) - np.maximum(p.min(0), q.min(0))).min())


class Taken:
    """The ground in use, a metre to a cell, about the village."""
    def __init__(self, plan, reach=330.):
        self.land = land = plan.land.finer(1.); self.n = land.n
        free = np.ones((land.n, land.n), bool); self.room = np.full((land.n, land.n), 1e3)
        for kind in WIDTH:
            P = [resample(w.P, .7) for w in plan.ways if w.kind == kind]
            if not P: continue
            q = np.round(np.concatenate(P)).astype(int).clip(0, land.n - 1); m = np.ones_like(free); m[q[:, 1], q[:, 0]] = False
            self.room = np.minimum(self.room, ndimage.distance_transform_edt(m) - WIDTH[kind] / 2)  # to the nearest way's edge
        self.y, self.x = np.mgrid[:land.n, :land.n].astype(float)
        if plan.square is not None: self.room = np.minimum(self.room, ndimage.distance_transform_edt(~inside(plan.square, self.x, self.y)) - .9)
        self.used = land.shore < 5
        self.used |= land.above < 1.1
        if plan.church: self.used |= np.hypot(self.x - plan.church[0][0], self.y - plan.church[0][1]) < 19
        if plan.mill: self.used |= np.hypot(self.x - plan.mill[0][0], self.y - plan.mill[0][1]) < 13
        self.owner = np.full((land.n, land.n), -1)
        P = [resample(w.P, .5) for w in plan.ways]; self.line = np.concatenate(P); self.half = np.concatenate([np.full(len(q), WIDTH[w.kind] / 2) for q, w in zip(P, plan.ways)])

    def off_ways(self, Q):
        """Whether a plot clears every way, by their lines: the grid is only good to half a metre."""
        e = (Q[:, None] + (np.roll(Q, -1, 0) - Q)[:, None] * np.linspace(0, 1, 12, endpoint=False)[:, None]).reshape(-1, 2); k = np.hypot(*(self.line - Q.mean(0)).T) < 16
        return not k.any() or (np.hypot(*(self.line[k][:, None] - e[None]).transpose(2, 0, 1)).min(1) - self.half[k]).min() > .25

    def cells(self, Q):
        lo, hi = np.floor(Q.min(0)).astype(int).clip(0, self.n - 1), np.ceil(Q.max(0)).astype(int).clip(0, self.n - 1)
        box = np.s_[lo[1]:hi[1] + 1, lo[0]:hi[0] + 1]; return box, inside(Q, self.x[box], self.y[box])


def plots(plan, rng, houses):
    """Plots down both sides of every way, the oldest first: narrow and wall to wall by the square,
    wide and apart at the edges, and only as deep as the slope lets a house be."""
    T = Taken(plan); land = T.land; made = []; row = 0
    for k, w in enumerate(plan.ways):
        if w.kind == PATH or len(w.P) < 4: continue
        for side in (1, -1):  # to the right, then the left, each walked with the street on its right
            P = resample(w.P[::side], 1.); far = np.interp(along(P), along(w.P[::side]), w.far[::side]); t = np.gradient(ndimage.gaussian_filter1d(P, 2., axis=0, mode='nearest'), axis=0); t /= np.hypot(*t.T)[:, None]
            n = np.stack([-t[:, 1], t[:, 0]], 1); F = P + n * (WIDTH[w.kind] / 2 + .6); i = 0; last = None; shared = None
            while i < len(P) - 5:
                core = float(np.exp(-(far[i] / plan.size) ** 2)); wide = rng.uniform(6, 8.5) * core + rng.uniform(9, 13.5) * (1 - core); j = min(i + int(round(wide)), len(P) - 1)
                if j - i < 5: break
                plot = None
                if far[i] < 330:
                    for deep in ((shared,) if last == i and core > .25 else (rng.uniform(7.2, 9.2), 7., 6.)):
                        Q = np.array([F[i], F[j], F[j] + n[j] * deep, F[i] + n[i] * deep]); front, back = np.hypot(*(Q[1] - Q[0])), np.hypot(*(Q[2] - Q[3]))
                        if front < 4.8 or back < 3.6 or back > 2.2 * front or (Q[1] - Q[0]) @ (Q[2] - Q[3]) < 0: continue
                        box, m = T.cells(Q)
                        if m.sum() < 20 or T.used[box][m].any() or T.room[box][m].min() < .2: continue
                        z = land.z[box][m]; fall = float(np.ptp(z))
                        if fall > 5. or not T.off_ways(Q) or any(overlap(Q, o.corners) > .05 for o in made if np.hypot(*(o.corners[0] - Q[0])) < 40): continue
                        plot = Plot(Q, float(far[(i + j) // 2]), k, last == i and made[-1].joined is not None and core > .25, fall, row); shared = deep; break
                if plot is not None and rng.random() < .55 + .45 * core:
                    if not (last == i): row += 1; plot.row = row
                    T.used[box] |= m; made.append(plot); last = j if core > .25 and rng.random() < .93 else None
                    i = j if last is not None else j + int(rng.uniform(1.5, 3) if core > .25 else rng.uniform(3, 9))
                else: i += 2 if plot is None else int(wide); last = None
            row += 1
    order = np.argsort([p.far + rng.uniform(0, 45) for p in made])[:houses]; return [made[i] for i in sorted(order)]


def gardens(plan, deep=26.):
    """What lies behind each house to the next fence, way or steep ground."""
    T = Taken(plan)
    for k, p in enumerate(plan.plots): box, m = T.cells(p.corners); T.owner[box] = np.where(m, k, T.owner[box])
    off, (i, j) = ndimage.distance_transform_edt(T.owner < 0, return_indices=True); near = T.owner[i, j]
    blocks, _ = ndimage.label(T.room > .2)  # a garden isn't across a way from its house
    return np.where((off < deep) & (blocks == blocks[i, j]) & (blocks > 0) & ~T.used & (T.land.slope < .62), near, -1)
