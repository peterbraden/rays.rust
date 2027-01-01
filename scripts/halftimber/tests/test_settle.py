"""In scripts/: python -m halftimber.tests.test_settle [zuerich | ticino | collina ...]. The movement of old buildings: visible, limited, and harmless to the mesh."""
import sys
import numpy as np
from halftimber import hillside, lakeside, village
from halftimber.tests.test_mesh import normals_are_sound

REGION = sys.argv[1] if len(sys.argv) > 1 else 'zuerich'; C = {}
def built():
    if not C: C['g'], C['k'], C['p'] = village.build(REGION) if REGION not in ('ticino', 'collina') else (lakeside if REGION == 'ticino' else hillside).build(setting=False)
    return C['k'], C['p']
moved = lambda: [(n, K) for n, K in built()[0].items() if getattr(K, 'move', None)]
volume = lambda P: np.einsum('ij,ij->i', P[:, 0], np.cross(P[:, 1], P[:, 2])) / 6

def test_divided_mesh_stays_closed_and_the_right_way_out():
    a = b = 0
    for n, K in moved():
        for m, B in K.b.items():
            if not B.n or len(B.solids) == 0: continue
            V, F, *_ = B.arrays(); W, G, *_ = B.arrays(True); a += len(F); b += len(G); edges = lambda F, k: np.stack([F, np.roll(F, -1, 1)], -1).reshape(-1, 2) @ np.array([k, 1], dtype=np.int64)
            open_ = lambda F, k: len(np.setxor1d(edges(F, k), edges(F[:, ::-1], k))); assert (open_(G, len(W)) > 0) == (open_(F, len(V)) > 0), (n, m, 'torn')
            if open_(F, len(V)) == 0: v0, v1 = volume(V[F] - V.mean(0)).sum(), volume(W[G] - W.mean(0)).sum(); assert .85 < v1 / v0 < 1.15, (n, m, v1 / v0)
    print(f'  {b / a - 1:+.0%} triangles', end='')

def test_nothing_folds():
    lo = 9
    for n, K in moved():
        K.zr = getattr(K, 'zr', 7.); W, L = K.size; X = np.random.default_rng(1).uniform((-W / 2 - 1, -2, 0), (W / 2 + 1, L + 1, K.zr), (4000, 3)); h = 1e-3; J = np.stack([(K.move(X + d) - K.move(X - d)) / (2 * h) for d in np.eye(3) * h], 2); lo = min(lo, np.linalg.det(J).min())
    print(f'  smallest local scale {lo:.2f}', end=''); assert lo > .6

def test_ground_and_threshold_stay():
    for n, K in moved(): z0 = (getattr(K, 'levels', None) or [0.])[0]; W, L = K.size; X = np.array([(x, y, z) for x in (-W / 2, 0, W / 2) for y in (0, L / 2, L) for z in (z0 - .5, z0)]); assert np.abs(K.move(X) - X).max() < 1e-6, n

def test_lean_is_visible_and_limited():
    out = []
    for n, K in moved():
        z = (getattr(K, 'levels', None) or [0, .55 * K.zr])[-1]; W, L = K.size; X = np.array([(x, y, z) for x in (-W / 2, W / 2) for y in (0, L)]); d = np.linalg.norm((K.move(X) - X)[:, :2], axis=1).max(); out.append((d / z, d, n)); assert d / z < .07, (n, d, z)
    r = np.array([v[0] for v in out]); print(f'  at the eaves {r.min():.1%} to {r.max():.1%}, middle {np.median(r):.1%}; most: {max(out)[2]} {max(out)[1]:.2f} m', end='')

def test_neighbours_do_not_lean_into_each_other():
    k, p = built(); P = [q for q in p.placed if getattr(k[q['model']], 'move', None) and 'link' not in q]; worst = 9; bad = []
    def walls(q, off):  # outline of the walls at heights above ground, in the plan
        K = k[q['model']]; W, L = K.size; t = np.linspace(0, 1, 12); E = np.concatenate([np.column_stack([-W / 2 + W * t, 0 * t]), np.column_stack([0 * t + W / 2, L * t]), np.column_stack([W / 2 - W * t, 0 * t + L]), np.column_stack([0 * t - W / 2, L - L * t])]); top = (getattr(K, 'levels', None) or [0, .55 * K.zr])[-1]; c, s = np.cos(q['rot']), np.sin(q['rot']); o = {}
        for z in np.arange(0, top + q['z'] - off, 1.):
            if z + off < q['z']: continue
            Y = K.move(np.column_stack([E, np.full(len(E), z + off - q['z'])])); front = q.get('front'); o[round(z)] = Y, c, s
        return o
    for i, a in enumerate(P):
        for b in P[:i]:
            if not a['box'].hits(b['box'], 1.2): continue
            A, B = a['box'].pts(), b['box'].pts(); u = [x['box'].u for x in (a, b)]; g = -9
            for ax in (u[0], [-u[0][1], u[0][0]], u[1], [-u[1][1], u[1][0]]): x, y = A @ ax, B @ ax; g = max(g, x.min() - y.max(), y.min() - x.max())
            if g < .1: continue  # party walls keep their places
            m = sum(max(np.linalg.norm((K.move(X) - X)[:, :2], axis=1).max() for z in (K.levels[-1] if getattr(K, 'levels', None) else 3.,) for W, L in [K.size] for X in [np.array([(x, y, z) for x in (-W / 2, W / 2) for y in (0, L)])]) for K in (k[a['model']], k[b['model']])); worst = min(worst, g - m); bad += [(a['name'], b['name'], round(g, 2), round(m, 2))] if g < m else []
    print(f'  least room left {worst:.2f} m', bad or '', end=''); assert not bad

def test_normals_are_sound(): normals_are_sound(moved(), .012)

if __name__ == '__main__':
    bad = 0
    for k, f in list(globals().items()):
        if k.startswith('test_'):
            print(k, end=' ', flush=True)
            try: f(); print(' ok')
            except AssertionError as e: bad += 1; print(' FAILED', e)
    sys.exit(bad)
