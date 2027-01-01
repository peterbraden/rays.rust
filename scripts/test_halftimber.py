"""Checks of the half-timbered village's meshes (scripts/halftimber):

    uv run --with numpy scripts/test_halftimber.py
"""
import subprocess, sys
from pathlib import Path
import numpy as np
from halftimber import collapse, quarter, streets, terrain, village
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

def test_collapse_keeps_every_link_and_backs_out():
    # colouring a ring of five with three colours needs choices undone; with two it cannot be done
    ring = lambda k: collapse.collapse([np.ones(k)] * 5, [(i, (i + 1) % 5, ~np.eye(k, dtype=bool)) for i in range(5)], np.random.default_rng(i_))
    for i_ in range(30): c = ring(3); assert all(c[i] != c[(i + 1) % 5] for i in range(5)); assert ring(2) is None

def test_facades_line_up():
    for sd in range(20):
        for n in range(1, 8):
            F = quarter.facade(n, 2, np.random.default_rng(sd)); swap = str.maketrans('/\\', '\\/')
            for f in F: assert len(f) == n and all('w' in (a, b) for a, b in zip(f, f[1:])) and (n < 3 or f == f[::-1].translate(swap)), F
            assert all((a == 'w') == (b == 'w') for a, b in zip(*F)), F

def test_quarters_neighbours_agree():
    T = terrain.Terrain(); seen = set()
    for sd in range(12):
        H = quarter.plan(T, sd); cells = [c for h in H for c in h.cells]; seen.add(tuple(str(c.tile) for c in cells))
        for h in H: assert all(dict(c.tile, place=0) == dict(h.tile, place=0) for c in h.cells) and [c.tile['place'] for c in h.cells] == [(i, h.n) for i in range(h.n)]
        for h in H:
            for o in h.beside: assert o is None or o.tile['colour'] != h.tile['colour']
            for c in h.cells: assert not any(k in c.row.corners for k in ({c.i} if c is h.cells[0] else set()) | ({c.i + 1} if c is h.cells[-1] else set())), 'a corner between two houses'
    assert len(seen) == 12

def test_quarter_leaves_the_ways_clear():
    T = terrain.Terrain(); H = quarter.plan(T, 2); t = np.linspace(0, 1, 9)
    for h in H:
        for c in h.cells:
            (a, b), (p, q) = c.front(), c.back(); P = np.array([(a * (1 - s) + b * s) * (1 - r) + (p * (1 - s) + q * s) * r for s in t for r in t]); x, y = P.T
            assert not terrain.in_poly(x, y, terrain.SQUARE).any(), h.name
            if not h.arch: assert all(terrain.dist_path(x, y, l.P).min() > l.w / 2 for l in terrain.LANES), h.name; continue
            # nothing of the arch house in the lane's middle 3.6 m, up to a loaded cart's height
            K = quarter.raise_house(h, h.beside, np.random.default_rng(0)); V = np.concatenate([B.arrays()[0] for B in K.b.values() if B.n]); low = V[V[:, 2] < h.z + 2.6]; assert terrain.dist_path(low[:, 0], low[:, 1], terrain.LANES[3].P).min() > 1.8

def test_quarters_solids_are_watertight():
    T = terrain.Terrain(); n = 0
    for sd in (2, 4):
        for i, h in enumerate(quarter.plan(T, sd)):
            for mat, b in quarter.raise_house(h, h.beside, np.random.default_rng(i)).b.items():
                V, F, L, r = b.arrays(); assert np.isfinite(V).all() and F.max() < len(V)
                for s, m in b.solids:
                    f = F[s:s + m]; E = np.concatenate([f[:, [0, 1]], f[:, [1, 2]], f[:, [2, 0]]]); u, k = np.unique(E[:, 0] * len(V) + E[:, 1], return_counts=True); assert (k == 1).all() and np.array_equal(u, np.sort(E[:, 1] * len(V) + E[:, 0])), (h.name, mat); assert volume(V, f) > 0, (h.name, mat); n += 1
    print(f'  {n:,} solids', end='')

def landmarks():
    P = village.Planner({n: make() for n, make in dict(Gate=village.gate_tower, Church=village.church, TownHall=village.town_hall, Mill=village.mill).items()}); village.landmarks(P); return P.boxes

def test_streets_stand_clear_and_join():
    B = landmarks(); T = terrain.Terrain(); g = np.linspace(0, 1, 9); seen = set()
    for sd in range(1, 7):
        rs = streets.rows(B, sd); H = quarter.plan(T, sd, rs); cells = [(r, i, Q) for r in rs for i, Q in enumerate(r.quads())]; seen.add(len(cells)); assert len(H) > 40 and sum(len(r.hosts) for r in rs) >= 2 and sum(len(r.arches) for r in rs) == 1, sd
        for k, (r, i, Q) in enumerate(cells):
            x, y = np.array([(Q[0] * (1 - a) + Q[1] * a) * (1 - b) + (Q[3] * (1 - a) + Q[2] * a) * b for a in g for b in g]).T; at = (sd, r.name, i); lane = r.arches.get(i)
            assert not terrain.in_poly(x, y, terrain.SQUARE).any() and (np.abs(y - terrain.stream_y(x)) > 10).all(), at
            assert all(terrain.dist_path(x, y, l.P).min() > l.w / 2 for l in terrain.LANES if l is not lane), at
            for b in B: assert streets.apart(Q, b.pts()[[0, 1, 3, 2]], .5), at
            for q, j, P in cells[k + 1:]:
                if q is not r: assert streets.apart(Q, P, -.16 if r.hosts or q.hosts else .5), (at, q.name, j)
        for r in rs:  # an arcade runs its row's length
            assert len({c.tile['ground'] == 'arcade' for h in H if h.row is r and not h.arch for c in h.cells}) == 1, r.name
        at = [h.cells[h.turret[0]].front()[h.turret[1]] for h in H if h.turret]; assert at and all(np.linalg.norm(a - b) > 24 for k, a in enumerate(at) for b in at[:k]) and all(h.beside[h.turret[1]] is None for h in H if h.turret), 'turrets'
        for h in H:
            for o in h.beside: assert o is None or o.tile['colour'] != h.tile['colour']
            z = T.base(*np.array([(c.front()[0] + c.front()[1]) / 2 for c in h.cells]).T); assert np.ptp(z) < 1.3, h.name

def test_joined_villages_solids_and_trees():
    _, kits, p = village.build(joined=4); n = 0; names = {k for k in p.afar} | {k for k in kits if k.endswith('~')}; assert {k + '~' for k in [*p.afar, *(q['model'] for q in p.placed)]} <= names
    fine, plain = (sum(len(b.arrays()[1]) for k in p.afar for b in kits[k + e].b.values() if b.n) for e in ('', '~')); print(f'  {fine:,} triangles, plain {plain:,}', end=''); assert plain < .45 * fine
    for name in names:
        for mat, b in kits[name].b.items():
            if not b.n: continue
            V, F, _, _ = b.arrays(); assert np.isfinite(V).all() and F.max() < len(V)
            for s, m in b.solids:
                f = F[s:s + m]; E = np.concatenate([f[:, [0, 1]], f[:, [1, 2]], f[:, [2, 0]]]); u = np.sort(E[:, 0] * len(V) + E[:, 1]); assert (np.diff(u) > 0).all() and np.array_equal(u, np.sort(E[:, 1] * len(V) + E[:, 0])) and volume(V, f) > 0, (name, mat); n += 1
    print(f', {n:,} solids', end='')
    for q in p.placed:
        for b in p.joined: assert not q['box'].hits(b, .3), q['model']
    for k, P in p.plants.items(): x, y, _ = np.array(P).T; assert all((b.dist(x, y) > .3).all() for b in p.joined), k

if __name__ == '__main__':
    # name parts of tests to run only those
    bad = 0
    for k, f in list(globals().items()):
        if k.startswith('test_') and (len(sys.argv) < 2 or any(a in k for a in sys.argv[1:])):
            print(k, end=' ', flush=True)
            try: f(); print(' ok')
            except AssertionError as e: bad += 1; print(' FAILED', e)
    sys.exit(bad)
