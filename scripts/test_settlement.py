"""Checks of villages grown on a land (scripts/settlement).

    uv run --with numpy --with scipy --with pillow scripts/test_settlement.py [valley|lake|hill ...]
"""
import sys
from concurrent.futures import ProcessPoolExecutor
import numpy as np
from scipy import ndimage
from settlement import chart, grow, land, lanes


def check(name, seed, houses):
    """One village: its plots, its ways and where it stands."""
    L = land.LANDS[name](1); before = L.z.copy(); p = grow.grow(L, seed, houses); at = (name, seed, houses)
    assert np.array_equal(L.z, before), 'the land was changed'
    assert .8 * houses <= len(p.plots) <= houses, (*at, len(p.plots))
    F = L.finer(.5); y, x = np.mgrid[:F.n, :F.n] * .5; used = np.zeros((F.n, F.n), 'i2')
    trod = np.zeros_like(used, bool)
    for w in p.ways:
        q = np.round(lanes.resample(w.P, .4) * 2).astype(int).clip(0, F.n - 1); m = np.ones_like(trod); m[q[:, 1], q[:, 0]] = False
        lo, hi = (q.min(0) - 12).clip(0), q.max(0) + 13; box = np.s_[lo[1]:hi[1], lo[0]:hi[0]]
        trod[box] |= ndimage.distance_transform_edt(m[box]) * .5 < grow.WIDTH[w.kind] / 2 - .3
    trod |= grow.inside(p.square, x, y)
    for k, a in enumerate(p.plots):
        Q = a.corners; middle = Q.mean(0); Q = middle + (Q - middle) * .93; lo, hi = np.floor(Q.min(0) * 2).astype(int), np.ceil(Q.max(0) * 2).astype(int) + 1; box = np.s_[lo[1]:hi[1], lo[0]:hi[0]]
        m = grow.inside(Q, x[box], y[box])
        assert not used[box][m].any(), (*at, k, 'on another house'); used[box] |= m
        assert not trod[box][m].any(), (*at, k, 'on a way'); assert not F.water[box][m].any(), (*at, k, 'in the water')
        fall, front = np.ptp(F.z[box][m]), np.hypot(*(a.corners[1] - a.corners[0])); assert fall < 5.3 and 4.8 <= front < 18, (*at, k, fall, front)
        u, v = a.corners[1] - a.corners[0], a.corners[3] - a.corners[0]; assert u[0] * v[1] - u[1] * v[0] > 0, (*at, k, 'inside out')
        assert np.hypot(*(p.ways[a.way].P - (a.corners[0] + a.corners[1]) / 2).T).min() < 6, (*at, k, 'not on its way')
    for k, w in enumerate(p.ways):  # every way is come to by another
        rest = np.concatenate([o.P for i, o in enumerate(p.ways) if i != k]); gap = np.hypot(*(rest[:, None] - w.P[None]).transpose(2, 0, 1)).min()
        assert gap < 3, (*at, w, gap); assert np.isfinite(w.far).all() and (w.far >= 0).all()
        if p.church and w.name != 'church' and w.kind != grow.ROAD: assert np.hypot(*(w.P - p.church[0]).T).min() > 14, (*at, 'a way through the churchyard')
    road = [np.abs(np.diff(ndimage.gaussian_filter1d(L.height(*lanes.resample(w.P, 2.).T), 4))) / 2 for w in p.ways if w.kind == grow.ROAD]; steep = float(np.mean(np.concatenate(road) > .2)); assert steep < .06, (*at, 'steep road', steep)
    return at, steep, p.centre, [tuple(a.corners.ravel()) for a in p.plots], sum(w.kind != grow.ROAD for w in p.ways)


if __name__ == '__main__':
    names = sys.argv[1:] or list(land.LANDS); bad = 0
    jobs = [(n, s, h) for n in names for s, h in ((1, 90), (1, 90), (5, 90), (6, 30), (7, 160), (8, 60))]
    with ProcessPoolExecutor(4) as pool:
        made = {}
        for job, f in [(j, pool.submit(check, *j)) for j in jobs]:
            try:
                at, steep, centre, plots, ways = f.result(); print(*at, f'ok: {len(plots)} houses, {ways} lanes, {steep:.1%} of its roads steep')
                if job in made: assert made[job] == plots, (*job, 'not the same twice')
                made[job] = plots
            except AssertionError as e: bad += 1; print('FAILED', e)
    assert len({str(p) for p in made.values()}) == len(made), 'seeds alike'
    chart.draw(grow.grow(land.hill(1), 1, 20), 300, 1)
    sys.exit(bad)
