"""In scripts/: python -m halftimber.tests.test_hillside. The steep village: mesh checks, and whether one can walk it."""
import sys
import numpy as np
from halftimber import hillside as h, stairs
from halftimber.tests import test_mesh as t

def built():
    if not t.CACHE: t.CACHE['g'], t.CACHE['k'], t.CACHE['p'] = h.build(setting=False); t.CACHE['k'] = {**t.CACHE['k'], 'Ground': h.ground()}
    return t.CACHE['g'], t.CACHE['k']
t.built = built
test_solids, test_arrays = t.test_solids_are_watertight_and_face_outwards, t.test_arrays_are_valid

S = h.SITE

def world(q, p):
    K = np.asarray(p, float); c, s = np.cos(q['rot']), np.sin(q['rot']); return np.stack([q['loc'][0] + c * K[..., 0] - s * K[..., 1], q['loc'][1] + s * K[..., 0] + c * K[..., 1], q['z'] + K[..., 2]], -1)

def test_lanes_are_gentle_enough():
    a = np.linspace(S.a, S.b_, 6000); g = [np.abs(np.diff(S.z(i, a)) / np.diff(a * S.front[i])).max() for i in range(1, S.n + 1)]; print('  steepest', *[f'{v:.0%}' for v in g], end=''); assert max(g) <= .125

def test_every_level_is_reached_by_stairs():
    built(); L = t.CACHE['p'].links
    for i in range(S.n): assert any(a == i and b == i + 1 for a, b, _ in L), f'no stair from level {i}'
    print(f'  {len(L)} stairs', end='')

def test_steps_are_even_comfortable_and_end_on_the_lane():
    built(); V = []
    for a, b, q in t.CACHE['p'].links:
        f, w = q['stair'], q['site']; rise = float(S.z(b, w.th) - S.z(a, w.th)); half = rise / 2 if q['link'] == 'imperial' else rise; z = [0] + [s[2] for s in f.steps] + [half]; assert np.allclose(np.diff(z), f.riser), q['name']; V.append((f.riser, f.tread, f.comfort))
        assert .15 <= f.riser <= .18 and f.tread >= .24 and .58 <= f.comfort <= .66, (q['name'], f.riser, f.tread, f.comfort)
        for i, y in ((a, 0), (b, w.run)):  # level lane across the whole foot and head
            r, th = S.polar(w.o + w.v * y + np.outer(np.linspace(*((-1.1, 1.1) if q['link'] != 'imperial' else (-7, 7)), 15), w.u)); assert np.ptp(S.z(i, th)) < .03, (q['name'], i, np.ptp(S.z(i, th)))
    V = np.array(V) * 1000; print('  risers %.0f-%.0f mm, treads %.0f-%.0f mm' % (V[:, 0].min(), V[:, 0].max(), V[:, 1].min(), V[:, 1].max()), end='')

def test_stairs_are_wide_enough():
    w = [min(q.sides[2] - q.sides[0], q.sides[3] - q.sides[1]) for q in S.ways if q.kind != 'bed']; print(f'  {min(w):.2f} m', end=''); assert min(w) > 2.1

def test_headroom_under_the_passages():
    built(); m = np.inf
    for *_, q in t.CACHE['p'].links:
        if q['link'] != 'passage': continue
        K = t.CACHE['k'][q['name']]; V, F, _, _ = K.b['plaster'].arrays(); G = stairs.between(q['site'].sides, q['site'].run, 0)
        for y, d, z in K.flight.steps:
            for u in (.3, .5, .7):
                lo, hi = G(y); A, B, C = (V[F[:, i]] for i in range(3)); p = np.array([lo + (hi - lo) * u + .013, y + d / 2]); s = [(b[:, 0] - a[:, 0]) * (p[1] - a[:, 1]) - (b[:, 1] - a[:, 1]) * (p[0] - a[:, 0]) for a, b in ((A, B), (B, C), (C, A))]; hit = ((s[0] > 0) & (s[1] > 0) & (s[2] > 0)) | ((s[0] < 0) & (s[1] < 0) & (s[2] < 0))
                if hit.any(): w = np.stack([s[1], s[2], s[0]], 1)[hit]; w /= w.sum(1)[:, None]; r = (w * np.stack([A[hit, 2], B[hit, 2], C[hit, 2]], 1)).sum(1); m = min(m, r[r > z].min() - z)
    print(f'  {m:.2f} m', end=''); assert m > 2.05

def test_houses_do_not_overlap():
    built(); p = [q for q in t.CACHE['p'].placed if 'link' not in q]
    for i, a in enumerate(p):
        for b in p[:i]: assert not a['box'].hits(b['box'], -.02), (a['name'], b['name'])

def test_lanes_stay_open():
    built(); m = np.inf; th = np.linspace(S.a, S.b_, 3000)
    for i in range(1, S.n):
        back = np.full(len(th), 0.); front = np.full(len(th), np.inf)
        for q in t.CACHE['p'].houses:
            w = q['site']; r, a = S.polar(w.p + np.outer(np.linspace(0, w.W, 60), w.u)); front = np.where((th > a[0]) & (th < a[-1]) & (w.row == i), np.interp(th, a, r), front); r, a = S.polar(w.p + w.v * w.D + np.outer(np.linspace(0, w.W, 60), w.u)); back = np.where((th > a[0]) & (th < a[-1]) & (w.row == i - 1), np.interp(th, a, r), back)
        k = np.isfinite(front) & (back > 0); m = min(m, (front - back)[k].min())
    print(f'  narrowest {m:.2f} m', end=''); assert m > 2.2

def test_front_and_back_doors_meet_their_lanes():
    built(); n = [0, 0]
    for q in t.CACHE['p'].houses:
        w = q['site']; K = t.CACHE['k'][q['name']]; found = [0, 0]
        for wall in K.walls.values():
            F = wall['F']; d = (F(0, 0, 1) - F(0, 0, 0))[1]
            if abs(d) < .9: continue
            for o in wall['holes']:
                e = o[o[:, 1].argmin()]; c = o[:, 0].mean(); x = world(q, F(c, e[1], 0)); r, a = S.polar(x[:2]); lane = float(S.z(w.row + (d > 0), a))
                if d > 0: assert x[2] > lane - .02, (q['name'], 'opening below ground')
                if o[:, 1].ptp() > 1.8 if hasattr(o, 'ptp') else np.ptp(o[:, 1]) > 1.8:
                    if d > 0 and abs(x[2] - lane) < .3: found[1] += 1
                    if d < 0 and abs(x[2] - lane) < .3 and F(0, 0, 0)[2] < 1: found[0] += 1
        assert found[0] >= 1, (q['name'], 'no front door'); n[0] += 1; n[1] += found[1]; assert w.row == 0 or found[1] == 1, (q['name'], found)
    print(f'  {n[0]} front, {n[1]} back', end='')

def test_eaves_clear_the_upper_lane():
    built(); m = np.inf
    for q in t.CACHE['p'].houses:
        K = t.CACHE['k'][q['name']]; w = q['site']
        for k in ('coppo', 'serramento', 'wood', 'copper'):
            if k not in K.b or not K.b[k].n: continue
            V = K.b[k].arrays(True)[0]; V = V[V[:, 1] > w.D + .3]
            if len(V): X = world(q, V); r, a = S.polar(X[:, :2]); m = min(m, (X[:, 2] - S.z(w.row + 1, a)).min())
    print(f'  {m:.2f} m', end=''); assert m > 2.

def test_normals_and_colours(): t.normals_are_sound(built()[1].items(), .012)

if __name__ == '__main__':
    bad = 0
    for k, f in list(globals().items()):
        if k.startswith('test_'):
            print(k, end=' ', flush=True)
            try: f(); print(' ok')
            except AssertionError as e: bad += 1; print(' FAILED', e)
    sys.exit(bad)
