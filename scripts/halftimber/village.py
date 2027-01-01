"""The village: house designs, landmarks and life. Lanes and terrain are in terrain.py, the placement solver in layout.py."""
import math
import numpy as np
from . import props as pr
from . import quarter as qr
from . import streets
from .buildings import barn, bridge, church, gate_tower, house, town_hall
from .gltf import GLB
from .layout import Box, Planner, plan
from .mesh import FINE, Builder, Kit
from .palette import PLASTERS, ROOFS
from .rng import N, R, seed
from .terrain import (BRIDGE, CHURCH, CHURCH_DIR, FOUNTAIN, KNOLL, LANES, SQUARE, WATER, Terrain, forest_mask, ground_colour, in_poly, lane_edge, stream_y)

O = dict(lit=.12, box=.7)  # share of lit windows, share of windows with flower boxes
# Front bays: w window, d door, m "man" figure, x cross, / \ braces, . plain. eaves=True: long side to the street.
TOWN = {
    'Inn': dict(W=8.4, L=11, ground='stone', hg=3.0, floors=1, hu=2.65, front=['mwwwwm'], opt=O, sign=True, dorm=2, chim=(-1.4, .45), ivy=(0, .7, 3.4, 2.0)),
    'Bakery': dict(W=7.2, L=10, ground='timber', hg=2.75, floors=1, hu=2.5, pitch=56, front=['/wmw\\'], gfront='/wdw\\', opt=dict(O, under='v'), chim=(1.2, .4), sign=True),
    'Weaver': dict(W=7.4, L=9.5, ground='plaster', hg=2.8, floors=2, hu=2.45, jet=.28, pitch=55, front=['/wwww\\', 'xwmwx'], opt=dict(O, box=.5), door=1.3, shut='shutgreen'),
    'Tanner': dict(W=8.8, L=10, ground='stone', hg=2.9, floors=2, hu=2.45, jet=.3, pitch=53, front=['mw.ww.wm', '/wwwwww\\'], opt=O, door=-2.0, hip=2.1, chim=(1.5, .6)),
    'Apothecary': dict(W=6.8, L=10, ground='plaster', hg=2.9, floors=2, hu=2.4, jet=.25, pitch=57, front=['xwwwx', '/wmw\\'], opt=dict(O, box=.9), door=1.1, shut='shutred'),
    'Merchant': dict(W=7.8, L=12, ground='plaster', hg=3.0, floors=1, hu=2.6, jet=0, pitch=54, front=['/w.w.mm.w.w\\'], opt=O, eaves=True, dorm=2, shut='shutgreen', chim=(-.8, .3)),
    'Saddler': dict(W=7.4, L=11, ground='stone', hg=2.8, floors=1, hu=2.5, jet=0, pitch=55, front=['mw.wxxw.wm'], opt=O, eaves=True, hip=1.9, dorm=2, chim=(.8, .7), door=1.0),
}
COTTAGES = {
    'Smith': dict(W=7.6, L=9, ground='timber', hg=2.7, floors=1, hu=2.5, pitch=56, front=['/w.w.w\\'], gfront='.wd.w.', opt=O),
    'Cooper': dict(W=8.2, L=9, ground='stone', hg=2.7, floors=1, hu=2.45, jet=.3, pitch=52, front=['x.wmw.x'], opt=O, door=-1.6, hip=2.0, chim=(1.3, .5), ivy=(0, 7.5, 2.8, 1.6)),
    'Sexton': dict(W=6.6, L=8.5, ground='timber', hg=2.7, floors=0, pitch=57, gfront='/wdw\\', opt=O, hip=1.8),
    'Potter': dict(W=7.0, L=10, ground='timber', hg=2.7, floors=0, jet=0, pitch=54, gfront='/w.wdw.w\\', opt=O, eaves=True, dorm=1, chim=(-.9, .4)),
    'Farmer': dict(W=8.0, L=12, ground='stone', hg=2.6, floors=0, jet=0, pitch=53, opt=O, eaves=True, hip=2.2, dorm=2, chim=(-1, .6), door=1.5),
}


def ground_mesh(T, boxes):
    """One height grid: 0.8 m cells in the village, growing coarser towards the hills."""
    def ax(a, b, lo, hi):
        far = lambda d, s, e: np.concatenate([np.arange(d, d + 140, 2.8), np.geomspace(d + 140, e, 34)]) if s > 0 else -np.concatenate([np.arange(-d, -d + 140, 2.8), np.geomspace(-d + 140, -e, 34)])[::-1]
        return np.concatenate([far(a, -1, lo)[:-1], np.arange(a, b, .8), far(b, 1, hi)])
    xs, ys = ax(-72, 84, -620, 620), ax(-104, 104, -620, 620); X, Y = np.meshgrid(xs, ys); x, y = X.ravel(), Y.ravel(); h = T.h(x, y)
    paved = lane_edge(x, y, True); h -= .07 * (1 - np.clip((paved + .6) / .8, 0, 1)); d = np.full(len(x), 99.)
    for b in boxes: d = np.minimum(d, b.dist(x, y))
    n = len(xs); i = (np.arange(len(ys) - 1)[:, None] * n + np.arange(n - 1)).reshape(-1, 1); B = Builder('ground'); B.add(np.stack([x, y, h], 1), np.concatenate([i + [0, 1, n + 1], i + [0, n + 1, n]])); return B, ground_colour(x, y, d)


MILL = 19.  # where along the stream
mill = lambda: house(W=8.2, L=11, ground='stone', hg=3.2, floors=1, hu=2.5, jet=0, pitch=53, front=['/w.wmmw.w\\'], opt=O, eaves=True, hip=2.0, dorm=2, chim=(-1, .3))

def landmarks(p):
    g = LANES[0]; k = int(np.argmin(abs(g.P[:, 1] + 33))); p.put('Gate', g.P[k], -g.T[k], force=True); p.put('Church', CHURCH, CHURCH_DIR, force=True); p.boxes.append(Box(KNOLL, CHURCH_DIR, 16.5, 13.5))
    p.put('Mill', (MILL, float(stream_y(MILL)) + 14.6), (0, 1), force=True); a, b = SQUARE[3], SQUARE[4]; t = (b - a) / np.linalg.norm(b - a); n = np.array([-t[1], t[0]]); p.put('TownHall', a + t * 6.6 - n * .3, n, force=True)


def build(log=lambda *a: None, quarter=None, joined=None):
    """Returns (GLB, kits by name, planner). quarter: the seed of a quarter of joined houses (quarter.py)
    to stand at the square's corner, in place of houses of their own there. joined: the seed of a whole village of them, along every lane (streets.py), with cottages and
    barns of their own beyond."""
    g, kits, T = GLB(), {}, Terrain(); town = g.node('Buildings'); env = g.node('Surroundings')

    streeted, chosen = joined is not None, quarter if joined is None else joined

    def new(name, make, sd):
        for n, fine in ((name, True), (name + '~', False))[:1 + (streeted and name != 'Bridge')]: FINE[0] = fine; seed(sd); kits[n] = make()
        FINE[0] = True; log(name)
    for i, (n, s) in enumerate({**TOWN, **COTTAGES}.items()): new(n, lambda: house(**s), 11 + 12 * i)
    new('Barn', barn, 201); new('GreatBarn', lambda: barn(10, 15, 4.0, 48), 203); new('TownHall', town_hall, 205); new('Gate', gate_tower, 207); new('Church', church, 5); new('Mill', mill, 209); new('Bridge', bridge, 211)

    # ---- where things stand ----
    p = Planner(kits); landmarks(p); seed(77)
    joined = qr.plan(T, chosen, streets.rows(p.boxes, chosen) if streeted else None) if chosen is not None else []; p.joined = [b for h in joined for b in h.boxes()]; p.boxes += p.joined
    plan(kits, list(TOWN), list(COTTAGES), ['Barn', 'GreatBarn'])(p); log(len(p.placed), 'buildings')
    for q in p.placed:
        f = q['front'] + q['out'] * .3; q['z'] = float(T.base(*f)); T.pads.append((q['box'].c, q['box'].u, q['box'].hw + .3, q['box'].hl + .3, q['z']))
    T.pads += [(b.c, b.u, b.hw + .3, b.hl + .3, h.z) for h in joined if not h.arch for b in h.boxes()]
    # a walled garden behind some houses on the lanes
    gardens = []
    for q in p.placed:
        W, L = kits[q['model']].size; dp = W if kits[q['model']].eaves else L; w = R.uniform(7, 10); d = R.uniform(6, 9); c = q['front'] - q['out'] * (dp + .8 + d / 2); b = Box(c, (-q['out'][1], q['out'][0]), w / 2, d / 2)
        if q.get('street') and p.free(b, .5, .8): p.boxes.append(b); gardens.append((q, b))

    if streeted:
        for h in joined:
            for c in h.cells:
                (a, b), (e, f) = c.front(), c.back(); w, d = R.uniform(4.5, 6), R.uniform(5, 8); o = (e - a) / np.linalg.norm(e - a); m = (e + f) / 2 + o * (.9 + d / 2); b = Box(m, (-o[1], o[0]), w / 2, d / 2)
                if R.random() < .5 and p.free(b, .4, .8): p.boxes.append(b); gardens.append((None, b))

    # ---- buildings ----
    seed(31); models = {n: g.model(n, K) for n, K in kits.items()}; last = None; count = {}
    for q in p.placed:
        m = q['model']; count[m] = i = count.get(m, 0) + 1; c = R.choice([c for c in PLASTERS if c != last]); last = c; c = PLASTERS[1] if m in ('Church', 'TownHall', 'Gate') else c; r = ROOFS[0] if m in ('TownHall', 'Gate') else R.choice(ROOFS)
        for e in ('', '~')[:1 + streeted]: g.place(models[m + e], f'{m}{i}{e}', town, (*q['loc'], q['z']), q['rot'], None, dict(plaster=c, tile=r, cap=r, slate=(1, 1, 1), slatecap=(1, 1, 1)))
    p.afar = {}  # where the joined houses, each built in its place, stand. In a joined village every building is also built plain, its name ending in ~
    for (h, colours), K in zip(qr.tints(joined), qr.raise_all(joined, chosen, streeted)):
        kits[h.name] = K[0]; log(h.name); g.kit(h.name, K[0], town, tints=colours)
        if streeted: n = h.name + '~'; kits[n] = K[1]; p.afar[h.name] = np.mean([b.c for b in h.boxes()], 0); g.kit(n, K[1], town, tints=colours)
    g.place(models['Bridge'], 'Bridge', town, (*BRIDGE, 0))

    # ---- ground, paving, water ----
    B, col = ground_mesh(T, [q['box'] for q in p.placed] + p.joined); g.node('Ground', env, mesh=g.mesh('Ground', B, colour=col)); seed(3); kits['Paving'] = pr.paving(T.road); g.kit('Paving', kits['Paving'], env); g.kit('Stream', pr.stream(), env); log('ground')
    seed(41); kits['Fountain'] = pr.fountain(); g.kit('Fountain', kits['Fountain'], env, (*FOUNTAIN, float(T.h(*FOUNTAIN)) + .03))
    K = kits['MillWheel'] = Kit(); pr.mill_wheel(K); my = float(stream_y(MILL)); g.kit('MillWheel', K, env, (MILL, my + 4.0, WATER + 1.75))
    K = Kit(); seed(43)  # churchyard wall with an opening at the path
    u = CHURCH_DIR; v = np.array([-u[1], u[0]]); P = [KNOLL + u * a * 16 + v * b * 13 for a, b in ((1, .25), (1, 1), (-1, 1), (-1, -1), (1, -1), (1, -.25))]; W = []
    for a, b in zip(P[:-1], P[1:]): n = max(1, int(np.linalg.norm(b - a) / 2.2)); W += [a + (b - a) * i / n for i in range(n)]
    pr.dry_wall(K, W + [P[-1]], T.h); kits['ChurchyardWall'] = K; g.kit('ChurchyardWall', K, env)

    # ---- planting: where trees stand and how tall, for the renderer to grow ----
    seed(51); plants = {}; taken = []
    clear = lambda x, y, m: float(lane_edge(np.array([x]), np.array([y]))[0]) > m and all(float(b.dist(x, y)) > m for b in p.boxes) and abs(y - float(stream_y(x))) > 4.4 and all(math.hypot(x - a, y - b) > c + m for a, b, c in taken)

    def plant(kind, x, y, height, r=3.5): taken.append((x, y, r)); plants.setdefault(kind, []).append((float(x), float(y), height * R.uniform(.88, 1.12)))
    plant('village', -9.5, 35.5, 10.5, 2.5); plant('village', *(KNOLL + u * 11 + v * 9.5), 11.5); plant('village', *(KNOLL - u * 12 - v * 9.5), 14); plant('village', *(KNOLL - u * 11 + v * 9), 8.5)
    for _ in range(700):
        x, y = R.uniform(-110, 110), R.uniform(-105, 125); near = abs(y - float(stream_y(x))) < 11
        if -48 < x < 24 and y < -57 or -20 < x < 16 and y < -33: continue  # keep the approach open
        if (near and R.random() < .35 or R.random() < .16) and clear(x, y, 4.2): plant('waterside' if near else 'village', x, y, R.uniform(8, 13), 2.2 if near else 4)
    for i in range(6):  # orchard east of the mill
        for j in range(5):
            x, y = 50 + i * 6 + R.uniform(-.6, .6), -18 + j * 6 + R.uniform(-.6, .6)
            if clear(x, y, 1.6): plant('fruit', x, y, 4.4, 1.5)
    seed(57); a = N.random(60000) * 2 * np.pi; r = np.sqrt(N.uniform(118 ** 2, 430 ** 2, 60000)); x, y = r * np.cos(a), 20 + r * np.sin(a)
    ok = (forest_mask(x, y) + N.normal(0, .22, 60000) > 1.0) & (np.abs(y - stream_y(x)) > 16) & (lane_edge(x, y) > 6) & (N.random(60000) < np.interp(r, [120, 250, 430], [1, .75, .45])); hedge = (np.abs((x * np.cos(1.9) + y * np.sin(1.9)) % 57) < 1.6) & (N.random(60000) < .8) & (np.abs(y - stream_y(x)) > 20) & (lane_edge(x, y) > 5)
    for k in np.flatnonzero(ok | hedge): plants.setdefault('hedge' if not ok[k] else 'wood' if R.random() < .4 else 'conifer', []).append((float(x[k]), float(y[k]), R.uniform(8, 14) if ok[k] else R.uniform(4, 7)))
    log({k: len(v) for k, v in plants.items()}, 'trees')

    # ---- village life ----
    seed(71); life = g.node('Life', env)

    def thing(name, make, *a): K = kits[name] = Kit(); make(K, *a); return g.model(name, K)
    I = {n: thing(n, *a) for n, a in dict(Barrel=(pr.barrel,), Tub=(pr.flower_tub,), Bench=(pr.bench,), Woodpile=(pr.woodpile,), HayCart=(pr.hay_cart,), Fence=(pr.fence_panel,), Bed=(pr.garden_bed,), StallRed=(pr.stall, 'clothred'), StallBlue=(pr.stall, 'clothblue'), StallGreen=(pr.stall, 'clothgreen'), Crate=(pr.crate,), Grave1=(pr.gravestone,), Grave2=(pr.gravestone,)).items()}; c = [0]

    def put(n, x, y, rot=0., s=None, dz=0.): c[0] += 1; g.place(I[n], f'{n}.{c[0]}', life, (x, y, float(T.h(x, y)) + dz), rot, s)
    facing = lambda d: math.atan2(d[0], -d[1])
    for (dx, dy), n in zip(((9.2, -8.2), (3.2, 10.2), (-2.4, -9.6), (-10.5, 4.0)), ('StallRed', 'StallBlue', 'StallGreen', 'StallGreen')): d = -np.array((dx, dy)) / math.hypot(dx, dy); put(n, FOUNTAIN[0] + dx, FOUNTAIN[1] + dy, facing(d), None, .04)
    put('HayCart', 14.6, 30.5, 1.9, None, .04); put('HayCart', 31, -58, .5)
    for q in p.placed:
        if not q.get('street'): continue
        K = kits[q['model']]; w = (K.size[1] if K.eaves else K.size[0]) / 2; o = q['out']; s = np.array([-o[1], o[0]]); r = facing(o)
        if q['model'] in ('Barn', 'GreatBarn'): put('Woodpile', *(q['front'] + s * (w - 1.3) + o * .35), r); continue
        for sg in (-1, 1):
            k = R.random(); at = q['front'] + s * sg * (w - .55) + o * .45
            if k < .2: put('Barrel', *at, R.random() * 6)
            elif k < .5: put('Tub', *at, R.random() * 6)
            elif k < .64: put('Bench', *(at - s * sg * .5), r)
            elif k < .72: put('Crate', *at, r)
    for h in joined:
        for at, out, dx, w in h.doors:
            s = np.array([-out[1], out[0]])
            for k, x in enumerate((-dx + .5, w - dx - .5)):
                if abs(x) > 1.3: put(('Tub', 'Barrel', 'Bench')[(k + len(h.name) + int(dx * 10)) % 3], *(at + s * x + out * .45), facing(out))
    for q, b in gardens:
        cs = [b.c + b.u * i * b.hw + b.v * j * b.hl for i, j in ((-1, -1), (1, -1), (1, 1), (-1, 1))]
        for a, e in zip(cs, cs[1:] + cs[:1]):
            L = np.linalg.norm(e - a); n = max(1, round(L / 2)); t = (e - a) / L
            for i in range(n): put('Fence', *(a + t * L * i / n), math.atan2(t[1], t[0]), None)
        for j in range(int(b.hl * 2 / 1.9)): put('Bed', *(b.c - b.u * (b.hw - 2.2) + b.v * (-b.hl + 1.3 + j * 1.8)), math.atan2(b.u[1], b.u[0]))
        if R.random() < .7: plant('fruit', *(b.c + b.u * (b.hw - 1.8)), 4, 1)
    for i in range(-4, 4):
        for sg in (-1, 1):
            for r in (8.6, 10.8):
                if R.random() < .75: x, y = KNOLL + u * (i * 2.5 + R.uniform(-.2, .2)) + v * sg * r; put(R.choice(('Grave1', 'Grave2')), x, y, facing(u) + R.uniform(-.08, .08))
    p.gardens = gardens; p.terrain = T; p.plants = plants; return g, kits, p
