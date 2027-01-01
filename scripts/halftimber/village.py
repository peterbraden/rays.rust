"""The village: buildings, paving and small things. What grows is in planting.py, joined houses in quarter.py and streets.py. House designs per region are in regions.py, lanes and terrain are in terrain.py, the placement solver in layout.py."""
import math
import numpy as np
from . import planting
from . import props as pr
from . import quarter as qr
from . import rhine, streets
from .buildings import barn, bridge, church, gate_tower, house, mill, parsonage, town_hall, village_hall, vine_hut, weinland_church
from .gltf import GLB
from .layout import Box, Planner, plan
from .mesh import FINE, Builder, Kit
from .regions import use
from .settle import age
from .rng import N, R, seed
from .terrain import AT, WATER, Terrain, ground_colour, in_poly, lane_edge, stream_y


def ground_mesh(T, boxes, yards=()):
    """One height grid: 0.8 m cells in the village, growing coarser towards the hills."""
    def ax(a, b, lo, hi):
        far = lambda d, s, e: np.concatenate([np.arange(d, d + 140, 2.8), np.geomspace(d + 140, e, 34)]) if s > 0 else -np.concatenate([np.arange(-d, -d + 140, 2.8), np.geomspace(-d + 140, -e, 34)])[::-1]
        return np.concatenate([far(a, -1, lo)[:-1], np.arange(a, b, .8), far(b, 1, hi)])
    xs, ys = ax(*AT.fine, -620, 620), ax(-104, 104, -620, 620); X, Y = np.meshgrid(xs, ys); x, y = X.ravel(), Y.ravel(); h = T.h(x, y)
    paved = lane_edge(x, y, True); h -= .07 * (1 - np.clip((paved + .6) / .8, 0, 1)); d = np.full(len(x), 99.)
    for b in boxes: d = np.minimum(d, b.dist(x, y))
    n = len(xs); i = (np.arange(len(ys) - 1)[:, None] * n + np.arange(n - 1)).reshape(-1, 1); B = Builder('ground'); B.add(np.stack([x, y, h], 1), np.concatenate([i + [0, 1, n + 1], i + [0, n + 1, n]])); return B, ground_colour(x, y, d, yards)


AGES = dict(WallTower=('monument', 1.), Church=('monument', 1.), Bridge=('monument', 0.), Pfarrhaus=('masonry', .8), Gemeindehaus=('timber', .6), Rebhuesli=('timber', .8), Gate=('monument', 1.), TownHall=('timber', .8))  # kind of movement and its strength; the rest are timber


MILL = {True: 21., False: 19.}  # where along the stream, in the Weinland and elsewhere


def landmarks(p):
    """What stands where it must in a town."""
    g = AT.lanes[0]; k = int(np.argmin(abs(g.P[:, 1] + 33))); p.put('Gate', g.P[k], -g.T[k], force=True); p.put('Church', AT.church, AT.church_dir, force=True)
    if 'WallTower' in p.models:  # stretch of town wall on both sides of the gate
        gt = g.T[k]; gs = np.array([-gt[1], gt[0]])
        for s in (-1, 1): c = g.P[k] + gs * s * (3.8 + REACH + 2.8) + gt * 5.6; p.put("WallTower", c + gt * 1.2, gt, force=True); p.boxes.append(Box(g.P[k] + gs * s * (3.8 + REACH / 2) + gt * 5.6, gs, REACH / 2, 1.6))
    p.boxes.append(Box(AT.knoll, AT.church_dir, 16.5, 13.5)); mx = MILL[False]
    p.put('Mill', (mx, float(stream_y(mx)) + 14.6), (0, 1), force=True); a, b = AT.square[3], AT.square[4]; t = (b - a) / np.linalg.norm(b - a); n = np.array([-t[1], t[0]]); p.put('TownHall', a + t * 6.6 - n * .3, n, force=True)


REACH = 11.5  # of the town wall, either side of the gate


def build(region='franken', log=lambda *a: None, quarter=None, joined=None):
    """Returns (GLB, kits by name, planner). quarter: the seed of a quarter of joined houses (quarter.py)
    to stand at a town's square, in place of houses of their own there. joined: the seed of a whole town of them, along every lane (streets.py), with cottages and
    barns of their own beyond."""
    st = use(region); streeted, chosen = joined is not None, quarter if joined is None else joined; assert chosen is None or not AT.weinland, 'joined houses stand in a town'
    g, kits, T = GLB(), {}, Terrain(); town = g.node('Buildings'); env = g.node('Surroundings')

    def new(name, make, sd):
        kind, s = AGES.get(name, ('timber', 1.))
        for n, fine in ((name, True), (name + '~', False))[:1 + (streeted and name != 'Bridge')]: FINE[0] = fine; seed(sd); kits[n] = K = planting.grow(make()); age(K, sd, kind, s) if s else None
        FINE[0] = True; log(name)
    for i, (n, s) in enumerate({**st.town, **st.cottages, **st.farms}.items()): new(n, lambda: house(**s), 11 + 12 * i)
    wl = AT.weinland; barns = ['Barn', 'GreatBarn']
    if wl:
        new('Barn', barn, 201); new('Schopf', lambda: barn(6, 7.5, 2.7, 47), 203); new('Gemeindehaus', village_hall, 205); new('Church', weinland_church, 5); new('Pfarrhaus', parsonage, 207); new('Rebhuesli', vine_hut, 213); barns = ['Barn', 'Schopf']
        new('Mill', mill, 209); new('Bridge', lambda: bridge(w=4.7, crown=AT.crown, ry=.42), 211)
    else:
        new('Barn', barn, 201); new('GreatBarn', lambda: barn(10, 15, 4.0, 48), 203); new('TownHall', town_hall, 205); new('Gate', gate_tower, 207); new('WallTower', rhine.wall_tower, 215) if region == 'mittelrhein' else None; new('Church', church, 5); new('Mill', mill, 209); new('Bridge', bridge, 211)

    # ---- where things stand ----
    if wl:
        p = Planner(kits); (tc, thx, thy, tz) = AT.terrace; tc = np.array(tc); p.put('Church', AT.church, AT.church_dir, force=True); p.boxes.append(Box(tc, (1, 0), thx + 1, thy + 1)); p.put('Gemeindehaus', *AT.hall, force=True)
        p.put('Pfarrhaus', (-64, 47), (0, -1), force=True); mx = MILL[wl]; p.put('Mill', (mx, float(stream_y(mx)) + 14.6), (0, 1), force=True); seed(79)
        for x, y in ((62, 118), (-64, 121), (8, 143)): p.put('Rebhuesli', (x, y), (.1, -1), force=True)
    else:
        p = Planner(kits); landmarks(p); mx = MILL[wl]; seed(77)
    joined = qr.plan(T, chosen, streets.rows(p.boxes, chosen) if streeted else None) if chosen is not None else []; p.joined = [b for h in joined for b in h.boxes()]; p.boxes += p.joined
    if 'WallTower' in kits and not joined:  # the houses with turrets get corners that are seen from the lane and the square
        for n, f, o in (('Zwillingsgiebel', (-6.6, -2.8), (.98, -.18)), ('Erkerhaus', (10.1, 17.9), (.03, 1.))): p.put(n, f, np.array(o), street=True)
    plan(p, dict(town=list(st.town), cottages=list(st.cottages), farms=(list(st.farms) if wl else list(st.cottages) + barns), back=barns + list(st.cottages))); log(len(p.placed), 'buildings')
    for q in p.placed:
        f = q['front'] + q['out'] * .3; q['z'] = float(T.base(*f)); T.pads.append((q['box'].c, q['box'].u, q['box'].hw + .3, q['box'].hl + .3, q['z']))
    T.pads += [(b.c, b.u, b.hw + .3, b.hl + .3, h.z) for h in joined if not h.arch for b in h.boxes()]
    if wl:
        T.pads.append((tc, (1, 0), thx, thy, tz, .7))
        for q in p.placed:
            if q['model'] == 'Church': q['z'] = tz
        T.pads = [a for a in T.pads if not np.allclose(a[0], next(q['box'].c for q in p.placed if q['model'] == 'Church'))]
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

    # forecourts between house and road
    yards = []
    if wl:
        for q in p.placed:
            if q.get('street'):
                d = float(lane_edge(*[np.array([v]) for v in q['front']])[0]); w = (q['box'].hl if kits[q['model']].eaves else q['box'].hw); yards.append(Box(q['front'] + q['out'] * d / 2, (-q['out'][1], q['out'][0]), w * .94, max(d / 2, .3))); q['yard'] = d

    # ---- buildings ----
    seed(31); models = {}; last = None; count = {}
    for q in p.placed:
        m = q['model']; count[m] = i = count.get(m, 0) + 1; c = R.choice([c for c in st.plasters if c != last]); last = c; bk = (1.05, 1., .95) if wl else c; r = R.choice(st.roofs)
        if m in ('TownHall', 'Gate', 'Gemeindehaus'): c, r = st.plasters[0], st.roofs[0]
        wall = ((.88, .87, .83) if wl else (.8, .77, .69)) if m == 'Church' else (.42, .37, .3) if st.brick else c; q['name'] = f'{m}{i}'; q['tints'] = dict(plaster=wall, brickwork=bk, tile=r, cap=r, pantile=r, slate=r, slatecap=r)
        for e in ('', '~')[:1 + streeted]:
            if m + e not in models: models[m + e] = g.model(m + e, kits[m + e])
            g.place(models[m + e], q['name'] + e, town, (*q['loc'], q['z']), q['rot'], None, q['tints'])
    p.afar = {}  # where the joined houses, each built in its place, stand. In a joined village every building is also built plain, its name ending in ~
    for (h, colours), K in zip(qr.tints(joined), qr.raise_all(joined, chosen, streeted)):
        kits[h.name] = K[0]; log(h.name); g.kit(h.name, K[0], town, tints=colours)
        if streeted: n = h.name + '~'; kits[n] = K[1]; p.afar[h.name] = np.mean([b.c for b in h.boxes()], 0); g.kit(n, K[1], town, tints=colours)
    if 'WallTower' in kits:
        g0 = AT.lanes[0]; k = int(np.argmin(abs(g0.P[:, 1] + 33))); gt = g0.T[k]; gs = np.array([-gt[1], gt[0]])
        for s in (-1, 1):
            a = g0.P[k] + gs * s * 3.7 + gt * 5.6; b = a + gs * s * (REACH + .3); a, b = (a, b) if s < 0 else (b, a); d = (b - a) / np.linalg.norm(b - a); z = [float(T.h(*q)) for q in (a, b)]; zb = max(z); seed(220 + s); n = f'TownWall{(s + 3) // 2}'; kits[n] = K = rhine.town_wall(float(np.linalg.norm(b - a)), low=(z[0] - zb, z[1] - zb)); age(K, 220 + s, 'monument', 1., (False, False)); g.kit(n, K, town, (*a, zb), math.atan2(d[1], d[0]))
    g.kit('Bridge', kits['Bridge'], town, (*AT.bridge, 0))

    # ---- ground, paving, water ----
    B, col = ground_mesh(T, [q['box'] for q in p.placed] + p.joined, yards); g.node('Ground', env, mesh=g.mesh('Ground', B, colour=col)); seed(3); kits['Paving'] = pr.paving(T.road); g.kit('Paving', kits['Paving'], env); g.kit('Stream', pr.stream(), env); log('ground')
    seed(41); kits['Fountain'] = K = Kit() if wl else pr.fountain()
    if wl: pr.trough(K, 3.3, 2.7, .78)
    g.kit('Fountain', kits['Fountain'], env, (*AT.fountain, float(T.h(*AT.fountain)) + .03), -.35 if wl else 0.)
    K = kits['MillWheel'] = Kit(); pr.mill_wheel(K); my = float(stream_y(mx)); g.kit('MillWheel', K, env, (mx, my + 4.0, WATER + 1.75))
    K = Kit(); seed(43)  # churchyard wall with an opening at the path
    u = AT.church_dir; v = np.array([-u[1], u[0]])
    if wl: P = [tc + (x * thx, y * thy) for x, y in ((1, .42), (1, 1), (-1, 1), (-1, -1), (1, -1), (1, .06))]
    else: P = [AT.knoll + u * a * 16 + v * b * 13 for a, b in ((1, .25), (1, 1), (-1, 1), (-1, -1), (1, -1), (1, -.25))]
    w_ = []
    for a, b in zip(P[:-1], P[1:]): n = max(1, int(np.linalg.norm(b - a) / 2.2)); w_ += [a + (b - a) * i / n for i in range(n)]
    pr.dry_wall(K, w_ + [P[-1]], T.h, top=tz + .85 if wl else None, t=.6 if wl else .5); kits['ChurchyardWall'] = K; g.kit('ChurchyardWall', K, env)

    if wl:  # steps from the church path up to the terrace
        K = Kit(); seed(45); xe = tc[0] + thx; low = float(T.base(xe + 5, 55.1)); n = int(np.ceil((tz - low) / .165)); r = (tz - low) / n
        for i in range(n): K.box('sand', (xe - .5, 52.9, low - .8), (xe + .3 + (n - i) * .33, 57.3, low + r * (i + 1)), .008)
        for y in (52.7, 57.5): K.prism('stone', [(xe - .4, low - 1), (xe + n * .33 + .5, low - 1), (xe + n * .33 + .5, low + .75), (xe + .2, tz + .85), (xe - .4, tz + .85)], -.22, .22, lambda a, b, d, y=y: np.array([a, y + d, b]))
        kits['ChurchSteps'] = K; g.kit('ChurchSteps', K, env)

    p.plants = planting.village(p, gardens); log({k: len(v) for k, v in p.plants.items()}, 'trees')

    # ---- village life ----
    seed(71); life = g.node('Life', env)

    def thing(name, make, *a): K = kits[name] = Kit(); make(K, *a); return g.model(name, planting.grow(K))
    I = {n: thing(n, *a) for n, a in dict(Barrel=(pr.barrel,), Tub=(pr.flower_tub,), Bench=(pr.bench,), Woodpile=(pr.woodpile,), HayCart=(pr.hay_cart,), Fence=(pr.fence_panel,), Bed=(planting.garden_bed,), StallRed=(pr.stall, 'clothred'), StallBlue=(pr.stall, 'clothblue'), StallGreen=(pr.stall, 'clothgreen'), Crate=(pr.crate,), Grave1=(pr.gravestone,), Grave2=(pr.gravestone,)).items()}; c = [0]

    def put(n, x, y, rot=0., s=None, dz=0.): c[0] += 1; g.place(I[n], f'{n}.{c[0]}', life, (x, y, float(T.h(x, y)) + dz), rot, s)
    facing = lambda d: math.atan2(d[0], -d[1])
    if wl:
        for n, f_, *a in (('Trough', pr.trough), ('SmallTrough', pr.trough, 2.0, 1.0, .6), ('Dung', pr.dung_heap), ('TreeBench', pr.tree_bench), ('Steps', pr.steps)): I[n] = thing(n, f_, *a)
        put('TreeBench', *AT.linden); put('HayCart', -4.5, 13.6, .3); put('HayCart', 24, -36, .4); put('HayCart', -40, -30, 2.0)
        for q in p.placed:  # farmyards
            K = kits[q['model']]; d = q.get('yard', 0)
            if d < 1.8 or not q.get('street'): continue
            o = q['out']; s = np.array([-o[1], o[0]]); w = (K.size[1] if K.eaves else K.size[0]) / 2; far = q['model'] in st.farms or q['model'] == 'Weinbauer'
            if far:
                if d > 3.2: put('Dung', *(q['front'] + s * (w - 1.7) + o * 1.75), facing(o))
                if R.random() < .55: put('Trough' if d > 3.6 else 'SmallTrough', *(q['front'] + s * -(w - 3.4) + o * min(d - .9, 2.6)), facing(o))
                if R.random() < .5: put('Woodpile', *(q['front'] + s * -(w - 1.3) + o * .4), facing(o))
    else:
        for (dx, dy), n in zip(((9.2, -8.2), (3.2, 10.2), (-2.4, -9.6), (-10.5, 4.0)), ('StallRed', 'StallBlue', 'StallGreen', 'StallGreen')): d = -np.array((dx, dy)) / math.hypot(dx, dy); put(n, AT.fountain[0] + dx, AT.fountain[1] + dy, facing(d), None, .04)
        put('HayCart', 14.6, 30.5, 1.9, None, .04); put('HayCart', 31, -58, .5)
    for q in p.placed:
        if not q.get('street'): continue
        K = kits[q['model']]; w = (K.size[1] if K.eaves else K.size[0]) / 2; o = q['out']; s = np.array([-o[1], o[0]]); r = facing(o)
        if q['model'] in ('Barn', 'GreatBarn', 'Schopf'): put('Woodpile', *(q['front'] + s * (w - 1.3) + o * .35), r); continue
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
        for j in range(int(b.hl * 2 / 1.9)): put('Bed', *(b.c - b.u * (b.hw - 2.2) + b.v * (-b.hl + 1.3 + j * 1.8)), math.atan2(b.u[1], b.u[0]))
        cs = [b.c + b.u * i * b.hw + b.v * j * b.hl for i, j in ((-1, -1), (1, -1), (1, 1), (-1, 1))]
        for a, e in zip(cs, cs[1:] + cs[:1]):
            L = np.linalg.norm(e - a); n = max(1, round(L / 2)); t = (e - a) / L
            for i in range(n): put('Fence', *(a + t * L * i / n), math.atan2(t[1], t[0]), None)
    if wl:
        for i in range(12):
            for j in range(3):
                if R.random() < .85: put(R.choice(('Grave1', 'Grave2')), *(tc + (-15 + i * 2.1 + R.uniform(-.1, .1), 5.2 + j * 2.5)), R.uniform(-.06, .06))
    for i in range(-4, 4) if not wl else ():
        for sg in (-1, 1):
            for r in (8.6, 10.8):
                if R.random() < .75: x, y = AT.knoll + u * (i * 2.5 + R.uniform(-.2, .2)) + v * sg * r; put(R.choice(('Grave1', 'Grave2')), x, y, facing(u) + R.uniform(-.08, .08))
    p.gardens = gardens; p.terrain = T; p.yards = yards; return g, kits, p
