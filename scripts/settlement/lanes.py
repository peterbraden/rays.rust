"""Ways over the land: cheapest paths that mind the climb and the bends.

After Galin et al., Procedural Generation of Roads (2010): a path's cost is its length, weighted by
its own grade (so it slants along a slope rather than climb it), by the slope it is cut into and by
water. A state is a cell and a heading, and turning costs, so that a zigzag has a few long legs
rather than many short ones."""
import numpy as np
from scipy.ndimage import gaussian_filter1d
from scipy.sparse import csr_matrix
from scipy.sparse.csgraph import dijkstra

STEPS = [(1, 0), (2, 1), (1, 1), (1, 2), (0, 1), (-1, 2), (-1, 1), (-2, 1), (-1, 0), (-2, -1), (-1, -1), (-1, -2), (0, -1), (1, -2), (1, -1), (2, -1)]
TURN = 2.6  # metres' worth for each 22.5 degrees, on foot
CART = 7.  # and for a cart with its team


class Ways:
    """What it costs to go about a land, by cart (`road`) or also on foot, by stairs."""
    def __init__(self, land, road, rough=0.):
        """rough: how much harder each cell is for what the heights don't show: a wet hollow, an oak, somebody's field."""
        self.land, n = land, land.n
        rough = np.broadcast_to(rough, (n, n))
        self.n, self.m = n, n * n
        j, i = np.meshgrid(np.arange(n), np.arange(n))
        cell = (i * n + j).ravel()
        wet = np.where(land.water, 24 * (1 + (land.out / 9) ** 3), 0.)
        rows, cols, costs = [], [], []
        for d, (dx, dy) in enumerate(STEPS):
            i_, j_ = i + dy, j + dx
            ok = (i_ >= 0) & (i_ < n) & (j_ >= 0) & (j_ < n)
            a, b = (i[ok], j[ok]), (i_[ok], j_[ok])
            length = land.cell * np.hypot(dx, dy)
            grade = np.abs(land.z[b] - land.z[a]) / length
            dry = ~(land.water[a] | land.water[b])
            cart = 1 + (grade / .09) ** 2
            each = np.where(grade > .17, cart + 30 * (grade / .17 - 1), cart) if road else np.minimum(1 + (grade / .13) ** 2, 3.2 + 7 * grade)
            each = np.where(dry, each, 1.) + .5 * (land.slope[b] / .4) ** 2 + np.maximum(wet[a], wet[b]) + .8 * ((land.above[b] < 1.3) & dry) + rough[b]
            rows.append(d * self.m + cell[ok.ravel()]); cols.append(d * self.m + (b[0] * n + b[1])); costs.append(length * each)
            for e in ((d + 1) % 16, (d - 1) % 16):
                rows.append(d * self.m + cell); cols.append(e * self.m + cell); costs.append(np.full(self.m, CART if road else TURN))
        self.edges = [np.concatenate(q) for q in (rows, cols, costs)]

    def cells(self, points):
        q = np.clip(np.round(np.asarray(points, float).reshape(-1, 2) / self.land.cell).astype(int), 0, self.n - 1)
        return q[:, 1] * self.n + q[:, 0]

    def reach(self, sources, cost=None, limit=np.inf):
        """From any of these points, each at a `cost` to begin with: what it costs to come to every
        cell, and a function giving the way to a point, from its source."""
        src = self.cells(sources)
        src, first = np.unique(src, return_index=True)
        cost = np.zeros(len(src)) if cost is None else np.asarray(cost, float)[first]
        start = 16 * self.m
        rows, cols, costs = self.edges
        k = len(src)
        rows = np.concatenate([rows, np.full(16 * k, start)])
        cols = np.concatenate([cols, (np.arange(16)[:, None] * self.m + src).ravel()])
        costs = np.concatenate([costs, np.tile(cost + 1e-3, 16)])
        far, before = dijkstra(csr_matrix((costs, (rows, cols)), shape=(start + 1,) * 2), indices=start, return_predecessors=True, limit=limit)
        far = far[:start].reshape(16, self.m)

        def way(point):
            c = self.cells(point)[0]
            s = int(far[:, c].argmin()) * self.m + c
            assert np.isfinite(far[:, c].min()), 'no way there'
            out = []
            while s != start:
                if not out or out[-1] != s % self.m: out.append(s % self.m)
                s = before[s]
            q = np.array(out[::-1])
            return np.stack([q % self.n, q // self.n], 1) * self.land.cell
        return far.min(0).reshape(self.n, self.n), way


def along(P):
    """Distance along a line at each of its points."""
    return np.concatenate([[0.], np.cumsum(np.hypot(*np.diff(P, axis=0).T))])


def resample(P, step=2.):
    s = along(P)
    t = np.linspace(0, s[-1], max(2, int(round(s[-1] / step)) + 1))
    return np.stack([np.interp(t, s, P[:, k]) for k in (0, 1)], 1)


def ease(P, sigma=7.):
    """A path off the grid: a smooth line between the same ends."""
    P = resample(np.asarray(P, float))
    if len(P) < 5: return P
    k = min(sigma / 2., len(P) / 6)
    # Reflected through its ends, so that they stay and it leaves them as it came.
    m = len(P) - 1
    Q = np.concatenate([2 * P[0] - P[m:0:-1], P, 2 * P[-1] - P[-2::-1]])
    return resample(gaussian_filter1d(Q, k, axis=0)[m:2 * m + 1])
