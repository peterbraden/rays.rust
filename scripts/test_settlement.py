"""Checks of villages grown on a land (scripts/settlement).

    uv run --with numpy --with scipy --with pillow scripts/test_settlement.py [valley|lake|hill ...]
"""
import sys
from concurrent.futures import ProcessPoolExecutor
import numpy as np
from scipy import ndimage
from halftimber import quarter
from halftimber.regions import use
from settlement import chart, ground, grow, land, lanes, mill, village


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


def check_houses(name, seed, houses):
    """One village's houses on its ground, before anything is built: what they stand on and who reaches their doors."""
    L = land.LANDS[name](1); p = grow.grow(L, seed, houses); edge = village.HALF + 2; p.centre = np.round(np.clip(p.centre, edge, L.size - edge)); use('franken'); at = (name, seed, houses)
    G = ground.Ground(p, village.HALF, L.z, L.cell); joined = quarter.plan(G, seed, village.rows(p)); fronts = []
    for h in joined:
        for q in h.cells:
            (a, b), (e, f) = q.front(), q.back(); Q = np.array([(a * (1 - s) + b * s) * (1 - t) + (e * (1 - s) + f * s) * t for s in np.linspace(0, 1, 7) for t in np.linspace(0, 1, 7)]); z = G.base(*Q.T)
            assert z.min() > h.z - h.deep + .2, (*at, h.name, 'hangs in the air', float(h.z - h.deep - z.min()))
            out = np.array([b[1] - a[1], a[0] - b[0]]) / np.hypot(*(b - a)); fronts.append(h.z - G.base(*((a + b) / 2 + out * 1.2)))
    fronts = np.abs(np.array(fronts, float)); assert np.median(fronts) < .4 and fronts.max() < 2.2, (*at, 'doors off the street', np.median(fronts), fronts.max())
    before = G.z.copy(); G.dig([(np.array([*q.front(), *q.back()[::-1]]), h.z) for h in joined for q in h.cells]); assert (G.z <= before + 1e-9).all()
    for h in joined:  # no grass in the parlour
        for q in h.cells: m = np.mean([*q.front(), *q.back()], 0); assert G.at(G.z, *m) < h.z + .01, (*at, h.name, 'the slope comes in')
    far = (G.room > 12) & (np.min([np.hypot(G.x - (h.cells[0].front()[0])[0], G.y - (h.cells[0].front()[0])[1]) for h in joined], 0) > 45)
    if p.church: far &= np.hypot(G.x - (p.church[0] - p.centre)[0], G.y - (p.church[0] - p.centre)[1]) > 20
    assert far.any() and np.allclose(G.z[far], G.natural[far]), (*at, 'land changed far from the village'); moved = np.abs(G.lived - G.natural)
    return at, len(joined), float(fronts.max()), float(moved.max()), float(max(h.deep for h in joined))


def check_survey():
    """A survey read back: north up, the water's level where there is water, no more land than there is."""
    n = 401; A = np.zeros((n, n, 5), '<f4'); A[..., 0] = np.linspace(40, 0, n)[:, None]; A[..., 1] = np.nan; A[-60:, :, 1] = 8.  # high in the north, a lake at the south
    L = land.surveyed(A, 1.); assert L.cell == 4. and L.n == 101 and L.z[-3, 50] > L.z[40, 50] and abs(L.height(200., 10.) - 8) < .01 and L.water[2, 50] and not L.water[60, 50]


def check_mill(name, seed, houses):
    """A village by a stream has a mill: on dry ground clear of ways and houses, a lane to its door, its wheel in the water."""
    L = land.LANDS[name](1); p = grow.grow(L, seed, houses); at = (name, seed, houses); run = mill.running(L)
    if name == 'lake': assert not run.any() and p.mill is None, (*at, 'a mill on a lake'); return at, None
    assert run.any()
    if p.mill is None: return at, None
    F = L.finer(1.); found = mill.stand(*p.mill, np.where(F.water, F.z, np.nan), F.z, 1.); assert found, (*at, 'no place on the bank'); C, r, level = found; b = mill.box(C, r)
    assert all(b.dist(*a.corners.T).min() > .5 for a in p.plots), (*at, 'the mill in a house')
    off = min(float(b.dist(*w.P.T).min()) for w in p.ways if w.name != 'mill'); assert off > 2, (*at, 'the mill on a way', off)
    door = float(np.hypot(*(np.concatenate([w.P for w in p.ways]) - mill.front(C, r)).T).min()); assert door < 10, (*at, 'no way to the door', door)
    edge = village.HALF + 2; p.centre = np.round(np.clip(p.centre, edge, L.size - edge)); C = C - p.centre; G = ground.Ground(p, village.HALF, F.z, 1.); before = G.z.copy(); z = mill.prepare(G, C, r, level); b = mill.box(C, r)
    W = C + r * (mill.DEEP / 2 + mill.OFF); wheel = np.array([W + b.v * t for t in np.linspace(-2, 2, 9)]); assert G.at(G.wet.astype(float), *wheel.T).mean() > .8 and G.at(G.z, *wheel.T).max() < level - .6, (*at, 'the wheel is aground')
    assert z > level + 1 and abs(float(G.base(*mill.front(C, r))) - z) < .3, (*at, 'the door hangs'); moved = np.abs(G.z - before); assert (moved[b.dist(G.x, G.y) > 12] < .01).all(); return at, float(moved[~G.wet].max())


if __name__ == '__main__':
    names = sys.argv[1:] or list(land.LANDS); bad = mills = 0; check_survey()
    jobs = [(n, s, h) for n in names for s, h in ((1, 90), (1, 90), (5, 90), (6, 30), (7, 160), (8, 60))]
    with ProcessPoolExecutor(4) as pool:
        made = {}
        for job, f in [(j, pool.submit(check, *j)) for j in jobs]:
            try:
                at, steep, centre, plots, ways = f.result(); print(*at, f'ok: {len(plots)} houses, {ways} lanes, {steep:.1%} of its roads steep')
                if job in made: assert made[job] == plots, (*job, 'not the same twice')
                made[job] = plots
            except AssertionError as e: bad += 1; print('FAILED', e)
        for f in [pool.submit(check_houses, n, s, h) for n in names for s, h in ((1, 40), (4, 90))]:
            try: at, k, off, moved, deep = f.result(); print(*at, f'ok: {k} built, doors within {off:.1f} m of the street, ground moved up to {moved:.1f} m, foundations to {deep:.1f} m')
            except AssertionError as e: bad += 1; print('FAILED', e)
        for f in [pool.submit(check_mill, n, s, 60) for n in names for s in (1, 2, 3, 4)]:
            try: at, moved = f.result(); mills = mills + (moved is not None); print(*at, 'ok: no mill' if moved is None else f'ok: a mill, its yard moved by up to {moved:.1f} m')
            except AssertionError as e: bad += 1; print('FAILED', e)
        assert mills or 'valley' not in names, 'no mills at all'
    assert len({str(p) for p in made.values()}) == len(made), 'seeds alike'
    chart.draw(grow.grow(land.hill(1), 1, 20), 300, 1)
    sys.exit(bad)
