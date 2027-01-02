"""A country: where towns, villages and hamlets are, and the roads between them, worked out only
where it is asked for.

Lazy, and the same whatever was asked before and wherever from: everything is a function of the
seed and of the land within a bounded way of it. So the land is read in fixed tiles, never in the
window asked for; places are numbered by the block of land they are the best of; of places too near
each other the better stands, if nothing better still has already put it out (`stands`, which asks
after those alone); and a road depends on the roads of a higher class about it and on those it meets
at its ends that come before it in an order drawn from the seed (`road`). Answers are kept.

Places settle good ground: level fields, water at hand but not underfoot, the meeting of rivers,
where a river is easily crossed, the foot of a pass, the sun. Then roads join the places, by the
cheapest way over the land (after Galin et al., Procedural Generation of Roads, 2010), which keep to
roads already there; and where those meet or cross a river, hamlets settle in their turn.

x is east, y north, metres; cells are [row: y, column: x], numbered over the whole world."""
import math
from dataclasses import dataclass, field
import numpy as np
from scipy import ndimage
from scipy.sparse import csr_matrix
from scipy.sparse.csgraph import dijkstra
from .lanes import STEPS

CELL = 25.
TILE, MARGIN = 96, 40  # cells: a tile of fields, and how much about it is read for them
BLOCK = 12  # cells: the best of each block is a place somebody might settle
TOWN, VILLAGE, HAMLET = 0, 1, 2
APART = {TOWN: 5200., VILLAGE: 1500., HAMLET: 700.}  # metres between places of a kind
LEAST = {TOWN: 3.4, VILLAGE: 2.3, HAMLET: 3.0}  # how good the place has to be
FAR = {TOWN: 15000., VILLAGE: 4500.}  # the longest road between places
GRADE = {TOWN: .07, VILLAGE: .09, HAMLET: .12}  # what a road of a class climbs without trouble
LAKE = 1e4  # a river's width, for a lake


class Survey:
    """The land from a landscape's `"survey"` with its `"rivers"`: heights, and the water's width and
    discharge, over any window of the world's cells. Where it ends, there is no land (`known`)."""
    def __init__(s, A, spacing, centre, courses):
        k = int(round(CELL / spacing)); assert abs(k * spacing - CELL) < 1e-9, 'the spacing has to divide a cell'
        A = A[::-1].astype(float); n = len(A); lo = np.array([centre[0], -centre[1]]) - (n - 1) / 2 * spacing
        first = np.ceil(lo / CELL - 1e-9).astype(int); skip = np.round((first * CELL - lo) / spacing).astype(int); s.j0, s.i0 = first
        at = np.s_[skip[1]::k, skip[0]::k]; lake = ~np.isnan(A[..., 1]); s.z = np.where(lake, A[..., 1], A[..., 0]); s.z = ndimage.uniform_filter(s.z, k, mode='nearest')[at]
        s.wide = np.where(ndimage.uniform_filter(lake.astype(float), k, mode='nearest')[at] > .5, LAKE, 0.); s.flow = np.zeros_like(s.z); s.level = np.where(s.wide > 0, s.z, np.nan); s.meet = []
        ends = {}
        for c in courses:
            c = np.array(c); P = np.stack([c[:, 0], -c[:, 1]], 1); d = np.concatenate([[0], np.cumsum(np.hypot(*np.diff(P, axis=0).T))])
            t = np.arange(0, d[-1], CELL / 4); x, y, w, q, lv = (np.interp(t, d, v) for v in (P[:, 0], P[:, 1], c[:, 3], c[:, 5], c[:, 2]))
            j, i = np.round(x / CELL).astype(int) - s.j0, np.round(y / CELL).astype(int) - s.i0; ok = (i >= 0) & (j >= 0) & (i < len(s.z)) & (j < s.z.shape[1]); i, j = i[ok], j[ok]
            dry = s.wide[i, j] < LAKE; np.maximum.at(s.wide, (i[dry], j[dry]), w[ok][dry]); np.maximum.at(s.flow, (i, j), q[ok]); s.level[i, j] = np.fmin(s.level[i, j], lv[ok])
            e = tuple(np.round(P[-1] / 15).astype(int)); ends.setdefault(e, []).append((float(c[-1, 5]), P[-1]))
        for e in ends.values():  # where rivers join: as good as the lesser of the two is large
            if len(e) > 1: q = sorted(e, key=lambda v: -v[0]); s.meet.append((*map(float, q[1][1]), q[1][0]))

    def window(s, i0, j0, i1, j1):
        """Cells i0 to i1, j0 to j1: height, river's width, flow, water's level, and whether it is known."""
        n, m = s.z.shape; i, j = np.arange(i0, i1) - s.i0, np.arange(j0, j1) - s.j0; known = ((i >= 0) & (i < n))[:, None] & ((j >= 0) & (j < m)); at = np.ix_(np.clip(i, 0, n - 1), np.clip(j, 0, m - 1))
        return s.z[at], np.where(known, s.wide[at], 0.), np.where(known, s.flow[at], 0.), np.where(known, s.level[at], np.nan), known


@dataclass(eq=False)
class Place:
    key: tuple  # its block
    p: np.ndarray
    good: float
    draw: float  # the seed's, 0 to 1, for what nothing else settles
    kind: int = None
    why: str = ''


@dataclass(eq=False)
class Road:
    key: tuple
    kind: int
    cells: np.ndarray  # [row, column], from end to end
    new: np.ndarray  # which of them no road was on before it
    cost: float
    wet: list = field(default_factory=list)  # where it crosses a river: a cell in the middle of each bridge


def spread(f, r):
    return ndimage.uniform_filter(f.astype(float), 2 * int(r / CELL) + 1, mode='nearest')


class Country:
    def __init__(s, land, seed):
        s.land, s.seed, s.kept = land, seed, {}; s.count = dict(tiles=0, routes=0)

    def once(s, what, key, make):
        k = (what, key)
        if k not in s.kept: s.kept[k] = make()
        return s.kept[k]

    def draw(s, *key):
        """A number from 0 to 1, the seed's for this key."""
        return float(np.random.default_rng([s.seed, *(int(k) + (1 << 31) for k in key)]).random())

    # The land, a tile at a time.

    def tile(s, a, b):
        return s.once('tile', (a, b), lambda: s._tile(a, b))

    def _tile(s, a, b):
        s.count['tiles'] += 1; i0, j0 = a * TILE - MARGIN, b * TILE - MARGIN; n = TILE + 2 * MARGIN; z, wide, flow, level, known = s.land.window(i0, j0, i0 + n, j0 + n)
        gy, gx = np.gradient(ndimage.gaussian_filter(z, .8), CELL); slope = np.hypot(gx, gy); wet = wide > 0; far = np.full_like(z, 1e3)
        shore, above, big = far, far, np.zeros_like(z)
        if wet.any():
            d, (i, j) = ndimage.distance_transform_edt(~wet, return_indices=True); d = d * CELL; near = d < 800; shore = np.where(near, d, 1e3); above = np.where(near, z - np.where(np.isfinite(level), level, z)[i, j], 1e3); big = np.where(near, np.maximum(np.where(wide >= LAKE, 8., 0.), flow)[i, j], 0.)
        field_ = (slope < .13) & (above > 1.5) & ~wet & known; farm = spread(field_, 450); sun = np.clip(gy / .15, -1, 1)  # leaning to the south
        y, x = (np.arange(i0, i0 + n)[:, None] * CELL, np.arange(j0, j0 + n)[None] * CELL); meet = np.zeros_like(z)
        for px, py, q in s.land.meet:
            if abs(px - x.mean()) < n * CELL and abs(py - y.mean()) < n * CELL: meet = np.maximum(meet, min(1., math.sqrt(q / 2.)) * np.exp(-((x - px) ** 2 + (y - py) ** 2) / (2 * 260. ** 2)))
        river = wet & (wide < LAKE); easy = river * np.exp(-spread(slope, 75) / .06) * np.clip(big / 1.5, 0, 1); ford = ndimage.gaussian_filter(ndimage.maximum_filter(easy, 9), 3)
        broad = ndimage.gaussian_filter(z, 7); hy, hx = np.gradient(broad, CELL); hyy, hyx = np.gradient(hy, CELL); _, hxx = np.gradient(hx, CELL); bend = np.sqrt(np.maximum(hyx ** 2 - hxx * hyy, 0)) * 300; saddle = np.clip(bend / .25, 0, 1) * np.exp(-np.hypot(hx, hy) / .05)
        pass_ = ndimage.gaussian_filter(saddle, 8)
        water = np.exp(-np.maximum(shore - 60, 0) / 260) * (.4 + .6 * np.clip(np.sqrt(big / 4.), 0, 1)); open_ = z - ndimage.uniform_filter(z, 2 * 24 + 1, mode='nearest')
        parts = dict(fields=2.6 * farm, water=1.3 * water, confluence=1.3 * meet, crossing=.9 * ford, **{'pass': .8 * pass_}, sun=.35 * sun)
        good = sum(parts.values()) - 4. * np.maximum(spread(slope, 90) - .05, 0) / .1 - .5 * np.clip(open_ / 40, 0, 2); ok = known & ndimage.minimum_filter(known, 9) & (slope < .2) & (above > 2.) & (shore > 45)
        cut = np.s_[MARGIN:-MARGIN, MARGIN:-MARGIN]; return dict(z=z[cut], wide=wide[cut], known=known[cut], good=np.where(ok, good, -99.)[cut], slope=slope[cut], parts={k: v[cut] for k, v in parts.items()})

    def window(s, name, i0, j0, i1, j1):
        """A field over cells i0 to i1, j0 to j1, from its tiles."""
        out = None
        for a in range(i0 // TILE, (i1 - 1) // TILE + 1):
            for b in range(j0 // TILE, (j1 - 1) // TILE + 1):
                f = s.tile(a, b)[name]; i, j = a * TILE, b * TILE; lo = max(i0, i), max(j0, j); hi = min(i1, i + TILE), min(j1, j + TILE)
                if out is None: out = np.empty((i1 - i0, j1 - j0), f.dtype)
                out[lo[0] - i0:hi[0] - i0, lo[1] - j0:hi[1] - j0] = f[lo[0] - i:hi[0] - i, lo[1] - j:hi[1] - j]
        return out

    # Places.

    def best(s, bi, bj):
        """The best of a block of land, or None."""
        def make():
            i, j = bi * BLOCK, bj * BLOCK; t = s.tile(i // TILE, j // TILE); at = np.s_[i % TILE:i % TILE + BLOCK, j % TILE:j % TILE + BLOCK]; g = t['good'][at]; u, v = np.unravel_index(g.argmax(), g.shape)
            if g[u, v] < 0: return None
            parts = sorted(((float(f[at][u, v]), k) for k, f in t['parts'].items()), reverse=True); r = s.draw(1, bi, bj)
            return Place((bi, bj), np.array([(j + v) * CELL, (i + u) * CELL]), float(g[u, v]) + .5 * (r - .5), r, why=next((k for w, k in parts if k != 'fields' and w > .45), 'fields'))
        return s.once('best', (bi, bj), make)

    def about(s, p, r):
        """The blocks' best within r of p."""
        size = BLOCK * CELL; lo, hi = np.floor((np.asarray(p) - r) / size).astype(int), np.floor((np.asarray(p) + r) / size).astype(int)
        for bi in range(lo[1], hi[1] + 1):
            for bj in range(lo[0], hi[0] + 1):
                q = s.best(bi, bj)
                if q is not None and np.hypot(*(q.p - p)) < r: yield q

    def worth(s, q, kind):
        """How good a place is for a town or village; for a hamlet, with what the roads bring."""
        if kind != HAMLET: return q.good
        def make():
            more = 0.
            for r in s.roads_near(q.p, 420.):
                P = s.points(r); d = np.hypot(*(P - q.p).T); more = max(more, .5 * math.exp(-max(d.min() - 50, 0) / 120))
                ends = [c for c in s.joins(r)]; wet = [np.array([c[1], c[0]]) * CELL for c in r.wet]
                for X, much in ((ends, 1.5), (wet, 1.2)):
                    if X: more = max(more, much * math.exp(-max(float(np.hypot(*(np.array(X) - q.p).T).min()) - 60, 0) / 140))
            return q.good + more
        return s.once('worth', q.key, make)

    def stands(s, q, kind):
        """Whether somebody settled there as a town, a village or a hamlet: good enough, far enough
        from any place of a higher kind, and from better ones of its own that stand themselves."""
        def make():
            w = s.worth(q, kind)
            if w < LEAST[kind]: return False
            if kind and any(s.stands(o, k) for k in range(kind) for o in s.about(q.p, APART[kind])): return False
            over = [(s.worth(o, kind), o.draw, o) for o in s.about(q.p, APART[kind]) if o is not q]
            return not any(s.stands(o, kind) for v, r, o in sorted(over, key=lambda t: (-t[0], t[1])) if (v, r) > (w, q.draw))
        return s.once('stands', (kind, q.key), make)

    def places(s, p, r, kinds=(TOWN, VILLAGE)):
        return [(k, q) for q in s.about(p, r) for k in kinds if s.stands(q, k)]

    # Roads. One is named by its kind and its ends' blocks.

    def links(s, p, kind, q):
        """The places a town's highways, or a village's (or town's) roads, go to: those with no
        third nearer to both (the relative neighbourhood graph)."""
        def make():
            kinds = (TOWN,) if kind == TOWN else (TOWN, VILLAGE); near = sorted((float(np.hypot(*(o.p - q.p))), o.key, o) for _, o in s.places(q.p, FAR[kind], kinds) if o is not q); out = []
            for d, _, o in near:
                if not any(e < d and np.hypot(*(m.p - o.p)) < d for e, _, m in near if m is not o): out.append(o)
            return out
        return s.once('links', (kind, q.key), make)

    def named(s, kind, q):
        """The roads of a kind that end at a place."""
        if kind == VILLAGE and not any(s.stands(q, k) for k in (TOWN, VILLAGE)): return []
        if kind == TOWN and not s.stands(q, TOWN): return []
        return [(kind, *sorted((q.key, o.key))) for o in s.links(q.p, kind, q) if kind == TOWN or not (s.stands(q, TOWN) and s.stands(o, TOWN))]

    def box(s, name):
        """The land a road looks for its way in: cells i0, j0, i1, j1."""
        kind, a, b = name; P = np.array([s.best(*a).p, s.best(*b).p]); d = float(np.hypot(*(P[1] - P[0]))); m = 500. + .22 * d; lo, hi = np.floor((P.min(0) - m) / CELL).astype(int), np.ceil((P.max(0) + m) / CELL).astype(int)
        return int(lo[1]), int(lo[0]), int(hi[1]), int(hi[0])

    def highways(s, box):
        """The highways whose land overlaps a box."""
        i0, j0, i1, j1 = box; c = np.array([j0 + j1, i0 + i1]) / 2 * CELL; r = math.hypot(i1 - i0, j1 - j0) / 2 * CELL; names = {n for k, q in s.places(c, r + FAR[TOWN] * 1.25 + 600, (TOWN,)) for n in s.named(TOWN, q)}
        return sorted(n for n in names if (lambda b: b[0] < i1 and b[2] > i0 and b[1] < j1 and b[3] > j0)(s.box(n)))

    def before(s, name):
        """The roads there when this one is made: of those that meet it at its ends, the ones drawn
        before it, and for a village's, the highways about it."""
        kind, a, b = name; mine = s.turn(name); ends = {n for e in (a, b) for n in s.named(kind, s.best(*e))} - {name}; out = sorted(n for n in ends if s.turn(n) < mine)
        return out + (s.highways(s.box(name)) if kind != TOWN else [])

    def turn(s, name):
        kind, a, b = name; return s.draw(2, kind, *a, *b)

    def road(s, name):
        """The road of this name; None if there is no way, or none worth making."""
        return s.once('road', name, lambda: s._road(name))

    def _road(s, name):
        kind, a, b = name; old = [r for r in map(s.road, s.before(name)) if r]; box = s.box(name); A, B = (np.round(s.best(*e).p[::-1] / CELL).astype(int) for e in (a, b)); return s.route(name, kind, box, [A], B, old)

    def route(s, name, kind, box, sources, goal, old):
        """The cheapest way, with its turns, from any of the sources to the goal; on old roads for less."""
        s.count['routes'] += 1; i0, j0, i1, j1 = box; n, m = i1 - i0, j1 - j0; z, wide, known = (s.window(k, *box) for k in ('z', 'wide', 'known')); slope = s.window('slope', *box); on = np.zeros((n, m), bool)
        for r in old: c = r.cells - [i0, j0]; c = c[(c >= 0).all(1) & (c < [n, m]).all(1)]; on[c[:, 0], c[:, 1]] = True
        i, j = np.mgrid[:n, :m]; N = n * m; cell = (i * m + j).ravel(); rows, cols, costs = [], [], []; g0 = GRADE[kind]; turn = CELL * 1.1
        for d, (dx, dy) in enumerate(STEPS):
            a = np.s_[max(0, -dy):n - max(0, dy), max(0, -dx):m - max(0, dx)]; b = np.s_[max(0, dy):n + min(0, dy), max(0, dx):m + min(0, dx)]; L = CELL * math.hypot(dx, dy); w = np.maximum(wide[a], wide[b])
            if abs(dx) + abs(dy) == 3:  # the cells it passes between
                for hx, hy in ((dx // 2 if abs(dx) == 2 else 0, dy // 2 if abs(dy) == 2 else 0), (dx - (dx // 2 if abs(dx) == 2 else 0), dy - (dy // 2 if abs(dy) == 2 else 0))): w = np.maximum(w, wide[max(0, -dy) + hy:n - max(0, dy) + hy, max(0, -dx) + hx:m - max(0, dx) + hx])
            g = np.abs(z[b] - z[a]) / L; each = 1 + (g / g0) ** 2 + np.where(g > 1.7 * g0, 25 * (g / (1.7 * g0) - 1), 0) + .6 * (slope[b] / .3) ** 2
            c = L * np.where(on[a] & on[b], .3 * np.minimum(each, 6), each) + np.where(w > 0, np.where(on[a] & on[b], 5., np.where(w >= LAKE, 4000., 140. + 9. * w)), 0.); ok = (known[a] & known[b]).ravel()
            rows.append(d * N + cell.reshape(n, m)[a].ravel()[ok]); cols.append(d * N + cell.reshape(n, m)[b].ravel()[ok]); costs.append(c.ravel()[ok])
            for e in ((d + 1) % 16, (d - 1) % 16): rows.append(d * N + cell); cols.append(e * N + cell); costs.append(np.full(N, turn))
        start = 16 * N; src = np.array([(c[0] - i0) * m + c[1] - j0 for c in sources]); rows.append(np.full(16 * len(src), start)); cols.append((np.arange(16)[:, None] * N + src).ravel()); costs.append(np.full(16 * len(src), 1e-3))
        far, back = dijkstra(csr_matrix((np.concatenate(costs), (np.concatenate(rows), np.concatenate(cols))), shape=(start + 1,) * 2), indices=start, return_predecessors=True); g = (goal[0] - i0) * m + goal[1] - j0; ends = far[:start].reshape(16, N)[:, g]
        if not np.isfinite(ends.min()): return None
        k = int(ends.argmin()) * N + g; out = []
        while k != start:
            if not out or out[-1] != k % N: out.append(k % N)
            k = back[k]
        q = np.array(out[::-1]); c = np.stack([q // m, q % m], 1); new = ~on[c[:, 0], c[:, 1]]; river = (wide[c[:, 0], c[:, 1]] > 0) & new; lab, k = ndimage.label(river)
        return Road(name, kind, c + [i0, j0], new, float(ends.min()), [tuple(int(v) for v in (c + [i0, j0])[lab == e][(lab == e).sum() // 2]) for e in range(1, k + 1)])

    def points(s, r): return r.cells[:, ::-1] * CELL

    def joins(s, r):
        """Where a road leaves or meets one that was there before it."""
        k = np.flatnonzero(np.diff(r.new.astype(int))); return [s.points(r)[i] for i in k]

    def roads_near(s, p, r):
        """The highways and roads through r about p."""
        b = np.floor((np.asarray(p)[::-1] - r) / CELL).astype(int), np.ceil((np.asarray(p)[::-1] + r) / CELL).astype(int); box = (int(b[0][0]), int(b[0][1]), int(b[1][0]), int(b[1][1]))
        names = set(s.highways(box)) | {n for k, q in s.places(p, r + FAR[VILLAGE] * 1.25 + 600) for n in s.named(VILLAGE, q)}; out = []
        for n in sorted(names):
            c = s.box(n)
            if c[0] < box[2] and c[2] > box[0] and c[1] < box[3] and c[3] > box[1]:
                R = s.road(n)
                if R and ((R.cells >= b[0]) & (R.cells <= b[1])).all(1).any(): out.append(R)
        return out

    def lane(s, q):
        """A hamlet's way to the road nearest by."""
        def make():
            c = np.round(q.p[::-1] / CELL).astype(int); old = s.roads_near(q.p, 1100.); k = 52; box = (int(c[0]) - k, int(c[1]) - k, int(c[0]) + k, int(c[1]) + k); on = {tuple(e) for r in old for e in r.cells if (e >= c - k).all() and (e < c + k).all()}
            return s.route((HAMLET, q.key, q.key), HAMLET, box, sorted(on), c, old) if on else None
        return s.once('lane', q.key, make)

    def view(s, x0, y0, x1, y1):
        """All there is in a window: places (kind, place) and the roads through it."""
        c, r = np.array([x0 + x1, y0 + y1]) / 2, max(x1 - x0, y1 - y0) / 2; inside = lambda P, m=0.: ((P >= [x0 - m, y0 - m]) & (P <= [x1 + m, y1 + m])).all(-1)
        places = [(k, q) for k, q in s.places(c, r * 1.5, (TOWN, VILLAGE, HAMLET)) if inside(q.p)]; roads = [R for R in s.roads_near(c, r) if inside(s.points(R)).any()]
        lanes = [L for k, q in s.places(c, r * 1.5 + 1300, (HAMLET,)) if inside(q.p, 1300.) for L in [s.lane(q)] if L and inside(s.points(L)).any()]
        return places, roads + lanes
