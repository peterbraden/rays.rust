"""Checks of what is ours in the half-timbered village (scripts/halftimber): joined houses, collapse and planting.

    uv run --with numpy scripts/test_halftimber.py [PART OF A TEST'S NAME ...]

Those of the meshes, the plan and the other regions are in halftimber/tests, run from scripts/:

    python -m halftimber.tests.test_mesh (REGION=zuerich ... for others than franken), .test_settle, .test_lakes, .test_hillside
"""
import sys
import numpy as np
from halftimber import collapse, grammar, hillside, lakeside, planting, quarter, quay, streets, terrain, village
from halftimber.mesh import Kit, frame, volume
from halftimber.regions import use
from halftimber.tests import test_hillside as hill
from halftimber.walls import rect, window

CACHE = {}
def built():
    if not CACHE: CACHE['g'], CACHE['k'], CACHE['p'] = village.build()
    return CACHE['g'], CACHE['k']

def test_trees_stand_clear():
    built(); p = CACHE['p']; T = {k: np.array(v) for k, v in p.plants.items()}; assert set(T) == {'village', 'waterside', 'fruit', 'wood', 'conifer', 'hedge'}
    T['village'] = T['village'][1:]  # the first stands on the market's paving
    for k, P in T.items():
        x, y, h = P.T; assert (h > 3).all() and (h < 16).all() and (terrain.lane_edge(x, y) > .8).all() and (np.abs(y - terrain.stream_y(x)) > 4).all(), k
        assert all((q['box'].dist(x, y) > .3).all() for q in p.placed), k

def test_trees_elsewhere_stand_clear():
    for region, build in (('ticino', lakeside.build), ('collina', hillside.build)):
        _, _, p = build(setting=False); assert {'olive', 'cypress', 'village', 'wood', 'scrub'} <= set(p.plants)
        for k, P in p.plants.items(): x, y, h = np.array(P).T; bush = k == 'scrub'; assert (h > (.6 if bush else 3)).all() and (h < (2.8 if bush else 17)).all() and all((q['box'].dist(x, y) > (.9 if bush else 2)).all() for q in p.placed), k
        x, y, _ = np.array(p.plants['scrub']).T; assert len(x) > 200 and (planting.open_ground(region, x, y)[0] > 1).all(), region
        colour, earth = planting.sward(region); c = colour(np.array([0., 900.]), np.array([450., 900.])); assert (c[:, 1] > c[:, 2]).all() and c[1, 1] > 1.3 * c[1, 0] and earth(np.array([0.]), np.array([-4.]))[0] > .99  # mould, far woods, the quay
    use('zuerich'); g = np.random.default_rng(1).uniform(-180, 180, (2, 4000)); k, m, b = terrain.turf(*g, np.full(4000, 99.)); assert all((q >= 0).all() and (q <= 1).all() for q in (k, m, b)); use('franken')

def test_window_boxes_are_planted():
    for M in (np.eye(4), np.array([[0, -1, 0, 5], [1, 0, 0, 3], [0, 0, 1, 2], [0, 0, 0, 1.]])):  # in front of the wall, whichever way it faces
        K = Kit(); K.M = M; F = frame((0, 0, 0), (1, 0, 0), (0, -1, 0)); K.wall('plaster', F, rect(0, 0, 3, 3), .3); window(K, F, 1, 1, 2, 2, box=True); K.finish(); planting.grow(K); V = np.concatenate([K.b[k].arrays()[0] for k in ('leaf', 'flower')]); V = (V - M[:3, 3]) @ M[:3, :3]
        assert len(V) > 600 and (V[:, 1] < .15).all() and V[:, 1].mean() < -.15 and abs(V[:, 0].mean() - 1.5) < .1 and V[:, 2].min() > .3 and V[:, 2].max() < 1.7, V.mean(0)

def test_collapse_keeps_every_link_and_backs_out():
    # colouring a ring of five with three colours needs choices undone; with two it cannot be done
    ring = lambda k: collapse.collapse([np.ones(k)] * 5, [(i, (i + 1) % 5, ~np.eye(k, dtype=bool)) for i in range(5)], np.random.default_rng(i_))
    for i_ in range(30): c = ring(3); assert all(c[i] != c[(i + 1) % 5] for i in range(5)); assert ring(2) is None

TOWNS = ('franken', 'schwaben', 'hessen', 'niedersachsen', 'mittelrhein')

def test_facades_are_in_their_regions_hand():
    for region in TOWNS:
        use(region); g = grammar.grammar(); at = g.panels.index; seen = set()
        for sd in range(12):
            rng = np.random.default_rng(sd)
            for n in range(1, 9): assert grammar.facade(n, 2, rng), (region, n)
            for w in (2., 3.4, 4.6, 5.9, 7.3, 10.):
                F = grammar.fitted(w, 3, rng); seen.update(F); assert len(F) == 3
                for f in F:
                    assert f == grammar.mirrored(f) and any(t in 'wb' for t in f), (region, f)
                    if len(f) > 2: assert all(g.follow[at(a), at(b)] for a, b in zip(f, f[1:])) and g.first[at(f[0])], (region, f); assert .7 < w / grammar.weight(f) / g.unit < 1.6, (region, w, f)
                for a, b in zip(F, F[1:]): assert all((p in 'wb') == (q in 'wb') for p, q in zip(a, b)), F
        assert len(seen) > 8, (region, seen)
    use('franken')

def test_joined_windows_are_openings():
    for region in TOWNS[1:]:
        use(region); h = quarter.plan(terrain.Terrain(), 2)[1]; b = quarter.raise_house(h, h.beside, np.random.default_rng(1)).b
        assert 'leaded' not in b and 'glass' in b and ('brickwork' in b) == (region == 'niedersachsen'), (region, sorted(b))
    use('franken')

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
            assert not terrain.in_poly(x, y, terrain.AT.square).any(), h.name
            if not h.arch: assert all(terrain.dist_path(x, y, l.P).min() > l.w / 2 for l in terrain.AT.lanes), h.name; continue
            # nothing of the arch house in the lane's middle 3.6 m, up to a loaded cart's height
            K = quarter.raise_house(h, h.beside, np.random.default_rng(0)); V = np.concatenate([B.arrays()[0] for B in K.b.values() if B.n]); low = V[V[:, 2] < h.z + 2.6]; assert terrain.dist_path(low[:, 0], low[:, 1], terrain.AT.lanes[3].P).min() > 1.8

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
    use('franken')
    P = village.Planner({n: make() for n, make in dict(Gate=village.gate_tower, Church=village.church, TownHall=village.town_hall, Mill=village.mill).items()}); village.landmarks(P); return P.boxes

def test_streets_stand_clear_and_join():
    B = landmarks(); T = terrain.Terrain(); g = np.linspace(0, 1, 9); seen = set()
    for sd in range(1, 7):
        rs = streets.rows(B, sd); H = quarter.plan(T, sd, rs); cells = [(r, i, Q) for r in rs for i, Q in enumerate(r.quads())]; seen.add(len(cells)); assert len(H) > 40 and sum(len(r.hosts) for r in rs) >= 2 and sum(len(r.arches) for r in rs) == 1, sd
        for k, (r, i, Q) in enumerate(cells):
            x, y = np.array([(Q[0] * (1 - a) + Q[1] * a) * (1 - b) + (Q[3] * (1 - a) + Q[2] * a) * b for a in g for b in g]).T; at = (sd, r.name, i); lane = r.arches.get(i)
            assert not terrain.in_poly(x, y, terrain.AT.square).any() and (np.abs(y - terrain.stream_y(x)) > 10).all(), at
            assert all(terrain.dist_path(x, y, l.P).min() > l.w / 2 for l in terrain.AT.lanes if l is not lane), at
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

def test_quays_neighbours_agree():
    follow, _ = quay.learn(); seen = set()
    for sd in range(60):
        R = quay.row(62.2, sd); D = [d for _, d, _ in R]; seen.add(str([(d['arches'], [(f['kind'], f['n'], f['balcony']) for f in d['floors']], c) for _, d, c in R]))
        assert abs(sum(w for w, *_ in R) - 62.2) < 1e-6 and sum(d['altana'] for d in D) <= 1 and any(f['kind'] == 'loggia' for d in D for f in d['floors']), sd
        for w, d, c in R:
            k = [None] + [(f['kind'], f['balcony']) for f in d['floors']] + [None]; assert all(follow[p] for p in zip(k, k[1:])), (sd, k)
            assert all(1.8 <= w / f['n'] <= 3.8 for f in d['floors']) and not (d['decor'] is not None and d['floors'][d['decor'] + 1]['balcony'])
        for (_, a, c), (_, b, e) in zip(R, R[1:]):
            first = [tuple(d['floors'][0][k] for k in ('kind', 'balcony', 'hood')) for d in (a, b)]; assert c[0] != e[0] and first[0] != first[1], sd
            top = [sum(f['h'] for f in d['floors']) for d in (a, b)]; assert abs(top[0] - top[1]) > .35, sd
            assert not any(f['kind'] == g['kind'] == 'loggia' for f, g in zip(a['floors'], b['floors'])), sd
    assert len(seen) == 60
    for sd in range(40):  # the hill village's shore backs onto a lane, whose people pass under the eaves
        for h, (d, _) in zip(hillside.SITE.houses, hillside.shore(sd)): over = 3.9 + sum(f['h'] for f in d['floors']) - h.rise; assert over > 2.6, (sd, h.name, over)

def test_quays_solids_are_watertight():
    n = 0
    for build, sd in ((lakeside.build, 1), (lakeside.build, 2), (hillside.build, 1)):
        _, kits, p = build(joined=sd, setting=False); new = [k for k in kits if k.startswith('Casa' if build is lakeside.build else 'Riva')]; assert len(new) > 5
        for name in new:
            assert 'leaded' not in kits[name].b, name  # every window is an opening
            for mat, b in kits[name].b.items():
                if not b.n: continue
                V, F, _, _ = b.arrays(); assert np.isfinite(V).all() and F.max() < len(V)
                for s, m in b.solids:
                    f = F[s:s + m]; E = np.concatenate([f[:, [0, 1]], f[:, [1, 2]], f[:, [2, 0]]]); u = np.sort(E[:, 0] * len(V) + E[:, 1]); assert (np.diff(u) > 0).all() and np.array_equal(u, np.sort(E[:, 1] * len(V) + E[:, 0])) and volume(V, f) > 0, (name, mat); n += 1
        if build is hillside.build: hill.t.CACHE.update(k=kits, p=p, g=None); hill.test_front_and_back_doors_meet_their_lanes(); hill.test_eaves_clear_the_upper_lane()
        else:
            for i, q in enumerate(p.placed): assert all(not q['box'].hits(o['box'], 0.) for o in p.placed[:i]), q['name']
    print(f'  {n:,} solids', end='')

if __name__ == '__main__':
    # name parts of tests to run only those
    bad = 0
    for k, f in list(globals().items()):
        if k.startswith('test_') and (len(sys.argv) < 2 or any(a in k for a in sys.argv[1:])):
            print(k, end=' ', flush=True)
            try: f(); print(' ok')
            except AssertionError as e: bad += 1; print(' FAILED', e)
    sys.exit(bad)
