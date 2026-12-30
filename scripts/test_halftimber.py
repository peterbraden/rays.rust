"""Checks of the half-timbered village's meshes (scripts/halftimber):

    uv run --with numpy scripts/test_halftimber.py
"""
import subprocess, sys
from pathlib import Path
import numpy as np
from halftimber import terrain, village
from halftimber.mesh import Kit, earclip, area2, frame, volume

CACHE = {}
def built():
    if not CACHE: CACHE['g'], CACHE['k'], CACHE['p'] = village.build()
    return CACHE['g'], CACHE['k']

def solids():
    for name, K in built()[1].items():
        for mat, b in K.b.items():
            if b.n:
                V, F, _, _ = b.arrays()
                for i, (s, n) in enumerate(b.solids): yield f'{name}.{mat}#{i}', V, F[s:s + n]

def test_solids_are_watertight_and_face_outwards():
    n = 0
    for name, V, F in solids():
        E = np.concatenate([F[:, [0, 1]], F[:, [1, 2]], F[:, [2, 0]]]); m = int(V.shape[0]); f = np.sort(E[:, 0] * m + E[:, 1]); r = np.sort(E[:, 1] * m + E[:, 0])
        assert len(np.unique(f)) == len(f) and np.array_equal(f, r), f'{name}: open or badly wound'
        assert volume(V, F) > 0, f'{name}: inside out'; n += 1
    print(f'  {n:,} solids', end=''); assert n > 1000

def test_arrays_are_valid():
    for name, K in built()[1].items():
        for mat, b in K.b.items():
            if b.n:
                V, F, L, r = b.arrays(); assert np.isfinite(V).all() and np.isfinite(L).all(); assert F.min() >= 0 and F.max() < len(V) and len(L) == len(r) == len(V), (name, mat)

def test_chamfer_removes_only_edges():
    K = Kit(); K.box('stone', (0, 0, 0), (1, .5, .3)); V, F, _, _ = K.b['stone'].arrays(); v = volume(V, F); assert .97 * .15 < v < .15
    assert np.allclose(V.min(0), 0) and np.allclose(V.max(0), (1, .5, .3))

def test_earclip_covers_concave_polygon():
    P = np.array([(0, 0), (4, 0), (4, 3), (2, 1), (0, 3)], float); T = earclip(P); assert np.isclose(sum(area2(P[t]) for t in T), area2(P)) and all(area2(P[t]) > 0 for t in T)

def test_deterministic():
    # a fresh interpreter each time, as the landscape has its own stream
    c = 'from halftimber.village import build;import hashlib;print(hashlib.sha256(b"".join(build()[0].bin)).hexdigest())'; runs = [subprocess.Popen([sys.executable, '-c', c], cwd=Path(__file__).parent, stdout=subprocess.PIPE) for _ in range(2)]; a, b = (r.communicate()[0] for r in runs); assert a and a == b

def test_buildings_do_not_overlap():
    built(); P = CACHE['p'].placed
    for i, a in enumerate(P):
        for b in P[i + 1:]: assert not a['box'].hits(b['box'], .3), (a['model'], b['model'], a['loc'], b['loc'])
    print(f'  {len(P)} buildings', end=''); assert len(P) >= 50

def test_lanes_square_and_stream_are_clear():
    built()
    for q in CACHE['p'].placed:
        if q['model'] == 'Gate': continue
        x, y = q['box'].pts(n=9).T; assert not terrain.in_poly(x, y, terrain.SQUARE).any(), q['model']; assert (np.abs(y - terrain.stream_y(x)) > 3.5).all(), q['model']
        if q['model'] != 'Church': assert all(terrain.dist_path(x, y, l.P).min() > l.w / 2 for l in terrain.LANES), (q['model'], q['loc'])

def test_houses_sit_on_the_ground():
    built(); T = CACHE['p'].terrain
    for q in CACHE['p'].placed:
        x, y = q['box'].pts(n=5).T; d = T.h(x, y) - q['z']; assert d.min() > -1. and d.max() < .9, (q['model'], d.min(), d.max())

def test_door_faces_a_way():
    built()
    for q in CACHE['p'].placed:
        if q.get('street'): f = q['front'] + q['out'] * 1.6; assert terrain.lane_edge(f[:1], f[1:])[0] < 1.2, (q['model'], q['loc'])

def test_trees_stand_clear():
    built(); p = CACHE['p']; T = {k: np.array(v) for k, v in p.plants.items()}; assert set(T) == {'village', 'waterside', 'fruit', 'wood', 'conifer', 'hedge'}
    T['village'] = T['village'][1:]  # the first stands on the market's paving
    for k, P in T.items():
        x, y, h = P.T; assert (h > 3).all() and (h < 16).all() and (terrain.lane_edge(x, y) > .8).all() and (np.abs(y - terrain.stream_y(x)) > 4).all(), k
        assert all((q['box'].dist(x, y) > .3).all() for q in p.placed), k

if __name__ == '__main__':
    bad = 0
    for k, f in list(globals().items()):
        if k.startswith('test_'):
            print(k, end=' ', flush=True)
            try: f(); print(' ok')
            except AssertionError as e: bad += 1; print(' FAILED', e)
    sys.exit(bad)
