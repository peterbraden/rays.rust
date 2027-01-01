"""In scripts/: python -m halftimber.tests.test_lakes. The mesh checks of test_mesh, on the lake set."""
import sys
import numpy as np
from halftimber import lakes, lakeside
from halftimber.mesh import Kit
from halftimber.tests import test_mesh as t

def built():
    if not t.CACHE: t.CACHE['g'], t.CACHE['k'], t.CACHE['p'] = lakeside.build(setting=False)
    return t.CACHE['g'], t.CACHE['k']
t.built = built
test_solids, test_arrays = t.test_solids_are_watertight_and_face_outwards, t.test_arrays_are_valid

def test_openings():
    n = {k: sum(len(w['holes']) for w in K.walls.values()) for k, K in built()[1].items()}; print(' ', n, end=''); assert min(n.values()) >= 10
    assert [k for k, K in built()[1].items() if 'leaded' in K.b] == ['Villa']  # only the blind round windows of its tower

def test_open_sheets_face_the_viewer():
    up = lambda b: (lambda V, F: np.cross(V[F[:, 1]] - V[F[:, 0]], V[F[:, 2]] - V[F[:, 0]])[:, 2].sum())(*b.arrays()[:2])
    for p in (((0, 0, 0), (3, 0, 0), (3, 2, 1), (0, 2, 1)), ((3, 4, 0), (0, 4, 0), (0, 2, 1), (3, 2, 1))): K = Kit(); lakes.coppi(K, *p); assert up(K.b['coppo']) > 0
    K = Kit(); lakes.groin_vault(K, 0, 0, 3, 3, 2, 1); assert up(K.b['lime']) < 0

def test_normals_and_colours(): t.normals_are_sound(built()[1].items(), .012)

def test_buildings_do_not_overlap():
    built(); p = t.CACHE['p'].placed
    for i, a in enumerate(p):
        for b in p[:i]: assert not a['box'].hits(b['box'], 0.), (a['name'], b['name'])

def test_deterministic():
    from halftimber.rng import seed
    s, f = lakeside.HOUSES['CasaLoggia'][:2]; seed(s); a = f(); seed(s); b = f(); assert all(np.array_equal(a.b[m].arrays()[0], b.b[m].arrays()[0]) for m in a.b if a.b[m].n)

if __name__ == '__main__':
    bad = 0
    for k, f in list(globals().items()):
        if k.startswith('test_'):
            print(k, end=' ', flush=True)
            try: f(); print(' ok')
            except AssertionError as e: bad += 1; print(' FAILED', e)
    sys.exit(bad)
