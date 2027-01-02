"""A plan built: its plots as rows for the collapse, which chooses the houses and has them step down
the slope, and the church, bridges, steps, walls and gardens that go with them.

Everything is about the village's middle: x east, y north, metres; z is the height in the scene.
`build` returns what halftimber's own villages do, and what stands around it in `plan.grown`."""
import math
from types import SimpleNamespace
import numpy as np
from scipy import ndimage
from halftimber import planting, props as pr, quarter as qr
from halftimber.buildings import church
from halftimber.gltf import GLB
from halftimber.layout import Box
from halftimber.mesh import FINE, Builder, Kit, frame
from halftimber.regions import use
from halftimber.rng import N, R, seed
from halftimber.settle import age
from halftimber.terrain import smooth
from halftimber.walls import stones
from . import grow as plans, mill
from .ground import Ground
from .land import surveyed
from .lanes import along

WIDEST = 7.4  # a wider plot is two cells of one house
HALF = 300.  # of the clearing (m)


def rows(plan):
    """Each run of plots that share walls as a row of cells."""
    out = []; runs = {}
    for p in plan.plots: runs.setdefault((p.way, p.row), []).append(p)
    for k, run in enumerate(runs.values()):
        parts = [[run[0]]]
        for p in run[1:]:  # the plan leaves out some of a run
            if np.hypot(*(p.corners[0] - parts[-1][-1].corners[1])) < .05: parts[-1].append(p)
            else: parts.append([p])
        for j, part in enumerate(parts):
            F, B, turns = [part[0].corners[0]], [part[0].corners[3]], []
            for p in part:
                a, b, c, d = p.corners
                if np.hypot(*(b - a)) > WIDEST: turns.append(len(F)); F.append((a + b) / 2); B.append((c + d) / 2)
                F.append(b); B.append(c)
            far = float(np.mean([p.far for p in part])) / plan.size; depth = float(np.mean(np.hypot(*(np.array(F) - B).T)))
            r = qr.Row(f'Row{k}-{j}.', np.array(F) - plan.centre, depth, corners=turns, ends={i: b - plan.centre for i, b in enumerate(B)}, far=min(far, 1.), shops=max(0., 1.6 - 2.6 * far), turrets=far < .6)
            r.tall = far < .3; out.append(r)
    return out


def bridge(K, P, Z, w, level, bed):
    """A stone bridge along P, its deck at Z, on as many arches as the water wants."""
    u = P[-1] - P[0]; L = float(np.hypot(*u)); u = u / L; n = np.array([u[1], -u[0]]); s = (P - P[0]) @ u; crown = lambda q: np.interp(q, s, Z) + .05 + .5 * np.sin(np.pi * np.clip(np.asarray(q) / L, 0, 1)); pier = 1.5
    k = max(1, int(round(L / 9.))); span = (L - 4. - (k - 1) * pier) / k; spring = level + .25; foot = min(bed, level - 1.) - 1.5; rise = min(span * .36, max(.6, float(crown(L / 2)) - .75 - spring)); holes = []; outline = [(0, foot)]
    for i in range(k):
        a = 2. + i * (span + pier); arc = [(a + span / 2 - span / 2 * math.cos(t), spring + rise * math.sin(t)) for t in np.linspace(0, math.pi, 17)]; outline += [(a, foot), *arc, (a + span, foot)]
        for y in np.arange(foot, spring + rise + .5, .3): h = span / 2 + .35 if y < spring else (span / 2 + .35) * math.sqrt(max(0., 1 - ((y - spring) / (rise + .4)) ** 2)); holes.append((a + span / 2 - h, y, a + span / 2 + h, y + .3)) if h > .1 else None
    top = np.linspace(L, 0, max(8, int(L))); outline += [(L, foot)] + [(q, float(crown(q)) - .1) for q in top]
    at = lambda side: frame((*(P[0] + n * side * w / 2), 0), (*u, 0), (*n * side, 0)); K.prism('mortar', outline, -w, 0, at(1))
    for side in (1, -1):
        for q in np.arange(0, L - .05, 1.):
            e = min(1., L - q); G = frame(at(side)(q, 0) if side > 0 else at(side)(q + e, 0), (*(u * side), 0), (*(n * side), 0)); stones(K, G, e, float(crown(q + e / 2)) - .05, [(a - q, b, c - q, d) if side > 0 else (q + e - c, b, q + e - a, d) for a, b, c, d in holes], row=.3, ln=(.35, .7), b0=foot + .5); z = float(crown(q + e / 2))
            K.prism('stone', [(.01, z - .1), (e - .01, z - .1), (e - .01, z + .75), (.01, z + .75)], -.36, .03, G); K.prism('sand', [(0, z + .76), (e - .005, z + .76), (e - .005, z + .9), (0, z + .9)], -.42, .09, G)
        for i in range(k):
            a = 2. + i * (span + pier) + span / 2; r = span / 2; m = max(9, int(r * 4))
            for j in range(m): t0, t1 = math.pi * (j + .03) / m, math.pi * (j + .97) / m; K.prism('sand', [(a + q * math.cos(t), spring + (rise + q - r) * math.sin(t)) for q, t in ((r, t0), (r + .42, t0), (r + .42, t1), (r, t1))], -.1, .11, at(side))
    return lambda x, y: crown((np.stack([x, y], -1) - P[0]) @ u)


def jetty(K, land, p, shore, level, bed, long=17., w=2.1):
    """Planks on piles from a landing out over the water; `shore` is the ground's height at a point."""
    i, j = np.round(p[::-1] / land.cell).astype(int); k = 6; box = np.s_[max(i - k, 0):i + k + 1, max(j - k, 0):j + k + 1]; wet = np.argwhere(land.water[box])
    if not len(wet): return None
    u = (wet.mean(0) + [max(i - k, 0), max(j - k, 0)] - [i, j])[::-1]; u = u / max(np.hypot(*u), 1e-9); n = np.array([u[1], -u[0]]); s = np.arange(0, 40, .5); on = land.at(land.water.astype(float), *(p + u * s[:, None]).T) > .5
    if not on.any(): return None
    a = max(s[on.argmax()] - 3., 0.); top = max(level + .7, shore(p + u * a) + .12); F = frame((*(p + u * a), top), (*u, 0), (*n, 0)); G = lambda x, y, d: F(x, d, -y)  # along, across, up
    for x in np.arange(.1, long, .215): K.prism('wood', [(x - .1, -w / 2 + R.uniform(-.04, .04)), (x + .1, -w / 2 + R.uniform(-.04, .04)), (x + .1, w / 2 + R.uniform(-.04, .04)), (x - .1, w / 2 + R.uniform(-.04, .04))], -.045, R.uniform(0, .008), G)
    for o in (-w / 2 + .25, w / 2 - .25): K.prism('timber', [(0, o - .09), (long, o - .09), (long, o + .09), (0, o + .09)], -.25, -.05, G)
    for x in np.arange(1.5, long + .1, 3.1):
        for side in (-1, 1): o = side * (w / 2 + .06); t = np.linspace(0, 2 * np.pi, 9)[:-1]; K.prism('timber', [(x + .11 * math.cos(v), o + .11 * math.sin(v)) for v in t], min(bed(p + u * (a + x)) - top - 1., -1.2), .75 if x > long - 3.5 else .12, G)
    return p + u * (a + long), u, top


def steps(K, P, Z, w):
    """Treads across a way where it is steep, a riser each."""
    s = along(P); g = np.abs(np.gradient(ndimage.gaussian_filter1d(Z, 2.), s)); k = 0
    while k < len(P) - 1:
        if g[k] < plans.STAIRS: k += 1; continue
        e = k
        while e < len(P) - 1 and g[e] >= plans.STAIRS: e += 1
        up = Z[e] > Z[k]; rise = abs(Z[e] - Z[k]); n = int(round(rise / .165)); q = np.linspace(s[k], s[e], 200); z = np.interp(q, s, Z)
        z = np.maximum.accumulate(z) if up else np.minimum.accumulate(z)
        for i in range(n):  # from the foot
            a, b = (Z[k] if up else Z[e]) + rise * i / n, (Z[k] if up else Z[e]) + rise * (i + 1) / n; d0, d1 = (np.interp(v, z if up else z[::-1], q if up else q[::-1]) for v in (a, b)); A, B = (np.array([np.interp(d, s, P[:, j]) for j in (0, 1)]) for d in (d0, d1)); L = np.hypot(*(B - A))
            if L < .1: continue
            u = (B - A) / L; K.prism('granite', [(0, b - .5), (L + .12, b - .5), (L + .12, b + .02), (0, b + .02)], -w, 0, frame((*(A + np.array([u[1], -u[0]]) * w / 2), 0), (*u, 0), (u[1], -u[0], 0)))
        k = e + 1


def paving(G, plan, decks):
    """Setts on the square, and on the ways about it that carts use and nobody climbs by steps."""
    K = Kit(); w, l = .215, .19; C, D = [], []; c = plan.centre; done = []
    for way, P, Z, wet, far in G.ways:
        s = along(P); q = np.arange(0, s[-1], l); g = np.abs(np.gradient(ndimage.gaussian_filter1d(Z, 2.), s)); keep = (np.interp(q, s, far) < .8 * plan.size) & (np.interp(q, s, g) < plans.STAIRS) if way.kind != plans.PATH else q < 0
        p = np.stack([np.interp(q, s, P[:, k]) for k in (0, 1)], 1); t = np.gradient(ndimage.gaussian_filter1d(p, 6., axis=0, mode='nearest'), axis=0); t /= np.hypot(*t.T)[:, None]; m = np.stack([-t[:, 1], t[:, 0]], 1); W = plans.WIDTH[way.kind]
        for i in range(int(W / w) + 1):
            o = -W / 2 + (i + .5 * (np.arange(len(q)) % 2)) * w; e = p + m * o[:, None]; ok = keep.copy()
            if plan.square is not None: ok &= ~plans.inside(plan.square - c, *e.T)
            C.append(e[ok]); D.append(t[ok]); done.append(np.full(ok.sum(), len(done) // 1000))
    if plan.square is not None:  # in arcs about its middle
        o = (plan.square - c).mean(0)
        for r in np.arange(2.2, 45, l): n = int(2 * np.pi * r / w); a = (np.arange(n) + R.random()) * 2 * np.pi / n; e = o + r * np.stack([np.cos(a), np.sin(a)], 1); ok = plans.inside(plan.square - c, *e.T); C.append(e[ok]); D.append((e - o)[ok] / r)
    C, D = np.concatenate(C), np.concatenate(D); _, one = np.unique(np.round(C / .2).astype(int), axis=0, return_index=True); one.sort(); C, D = C[one], D[one]; m = len(C)  # one sett in a place where ways meet
    def z(x, y):
        h = G.base(x, y)
        for P, W, deck in decks: u = P[-1] - P[0]; L = np.hypot(*u); u = u / L; q = np.stack([x, y], -1) - P[0]; on = (q @ u > 0) & (q @ u < L) & (np.abs(q @ [u[1], -u[0]]) < W / 2 + .2); h = np.where(on, deck(x, y), h)
        return h
    pr.setts(K, C + N.normal(0, .01, C.shape), D, N.uniform(.42, .5, m) * w, N.uniform(.42, .5, m) * l, z); return K


def ground_mesh(G):
    """The clearing's ground, with an apron hanging from its edge to close it to the land about."""
    n = G.n; i = (np.arange(n - 1)[:, None] * n + np.arange(n - 1)).reshape(-1, 1); V = np.stack([G.x.ravel(), G.y.ravel(), G.z.ravel() - .05 * smooth((.4 - G.room.ravel()) / .5)], 1); B = Builder('ground'); F = np.concatenate([i + [0, 1, n + 1], i + [0, n + 1, n]])
    k = np.arange(n); rim = np.concatenate([k[:-1], k[:-1] * n + n - 1, (n - 1) * n + k[:0:-1], k[:0:-1] * n]); m = len(rim); low = len(V) + np.arange(m); nxt = np.roll(np.arange(m), -1)
    V = np.vstack([V, V[rim] - [0, 0, 3.]]); F = np.vstack([F, np.stack([rim, low, low[nxt]], 1), np.stack([rim, low[nxt], rim[nxt]], 1)]); B.add(V, F); return B


def build(region, survey, spacing, sd, houses=90, afar=True, log=lambda *a: None):
    use(region); A = np.load(survey); land = surveyed(A, spacing); A = A[::-1].astype(float); plan = plans.grow(land, sd, houses); edge = HALF + 2.
    plan.centre = np.round(np.clip(plan.centre, edge, land.size - edge)); G = Ground(plan, HALF, A[..., 0], spacing); c = plan.centre; log(len(plan.plots), 'plots'); stands = plan.mill and mill.stand(*plan.mill, A[..., 1], A[..., 0], spacing); g, kits = GLB(), {}; town, env, life = (g.node(n) for n in ('Buildings', 'Surroundings', 'Life')); p = SimpleNamespace(placed=[], boxes=[], yards=[], afar={})

    joined = qr.plan(G, sd, rows(plan))
    for h in joined: h.row.corners = set() if all(abs(qr.turns(a, b)) < .03 for a, b in zip(h.row.t, h.row.t[1:])) else h.row.corners  # two cells of a straight house have no hip between them
    for (h, colours), K in zip(qr.tints(joined), qr.raise_all(joined, sd, afar)):
        for e, k in zip(('', '~'), K): kits[h.name + e] = k; g.kit(h.name + e, k, town, tints=colours)
        p.afar[h.name] = np.mean([b.c for b in h.boxes()], 0)
    p.joined = [b for h in joined for b in h.boxes()]; p.boxes = list(p.joined); log(len(joined), 'houses'); G.dig([(np.array([*q.front(), *q.back()[::-1]]), h.z) for h in joined for q in h.cells])

    if plan.church:
        at, a = plan.church[0] - c, plan.church[1]; u = np.array([math.cos(a), math.sin(a)]); v = np.array([-u[1], u[0]])
        for e, fine in (('', True), ('~', False)): FINE[0] = fine; seed(5); kits['Church' + e] = K = church(); age(K, 5, 'monument', 1.); g.kit('Church' + e, K, town, (*(at - u * 9.2), G.church), a - math.pi / 2, tints=dict(plaster=(.8, .77, .69)))
        FINE[0] = True; p.afar['Church'] = at; p.boxes.append(Box(at, u, 9.6, 4.5)); seed(43); K = kits['ChurchyardWall'] = Kit(); ways = np.concatenate([q[1] for q in G.ways]); ring = [at + 14.6 * np.array([math.cos(t), math.sin(t)]) for t in np.linspace(0, 2 * np.pi, 43)]; gap = np.array([np.hypot(*(ways - q).T).min() for q in ring]); k = int(gap[:-1].argmin()); ring = ring[:-1]; ring = ring[k:] + ring[:k]; pr.dry_wall(K, ring[1:], G.base); g.kit('ChurchyardWall', K, env)
        seed(44); stone = {}
        for n in ('Grave1', 'Grave2'): K = kits[n] = Kit(); pr.gravestone(K); stone[n] = g.model(n, K)
        for i in range(-3, 4):
            for side in (-9.4, -7, 7, 9.4):
                if R.random() < .75: q = at + u * (i * 2.4) + v * side; g.place(stone[R.choice(('Grave1', 'Grave2'))], f'Grave.{i}.{side}', life, (*q, float(G.base(*q))), a + math.pi / 2 + R.uniform(-.08, .08))
    milled = None
    if stands:
        C, r, level = stands; C = C - c; milled = (C, r, level); z = mill.prepare(G, C, r, level)

        def put_mill(name, loc, rot, house): g.kit(name, kits[name], town if house else env, loc, rot, tints=dict(plaster=(.83, .78, .68)) if house else {})
        mill.build(C, r, level, z, kits, put_mill); p.afar['Mill'] = C; p.boxes.append(mill.box(C, r)); log('a mill')
    elif plan.mill: log('no place for the mill')
    pier = None; decks = []; K = kits['Bridges'] = Kit(); seed(211)
    for way, P, Z, wet, far in G.ways:
        k = 0
        while k < len(P):
            if not wet[k]: k += 1; continue
            e = k
            while e < len(P) - 1 and wet[e]: e += 1
            lo, hi = max(0, k - 6), min(len(P) - 1, e + 6); ends = P[[lo, hi]]; mid = P[(k + e) // 2] + c; level = float(land.height(*mid)); i, j = np.round(mid[::-1] / spacing).astype(int)
            if k > 0 and e < len(P) - 1 and not any(np.hypot(*(ends.mean(0) - q[0].mean(0))) < 8 for q in decks): w = plans.WIDTH[way.kind]; line = np.stack([ends[0] + (ends[1] - ends[0]) * t for t in np.linspace(0, 1, 20)]); decks.append((ends, w, bridge(K, line, np.linspace(Z[lo], Z[hi], 20), w, level, float(A[i, j, 0]))))
            k = e + 1
    if K.b: g.kit('Bridges', K, env)
    if 'landing' in plan.places:
        q = plan.places['landing']; cell = lambda v, k: float(A[(*np.clip(np.round(np.asarray(v)[::-1] / spacing).astype(int), 0, len(A) - 1), k)]); i, j = np.round(q[::-1] / spacing).astype(int); near_ = A[max(i - 40, 0):i + 40, max(j - 40, 0):j + 40, 1]
        if np.isfinite(near_).any():
            seed(212); K = kits['Jetty'] = Kit()
            pier = jetty(K, land, q, lambda v: float(G.base(*(v - c))), float(np.nanmedian(near_)), lambda v: cell(v, 0))
            if pier: g.kit('Jetty', K, env, (*-c, 0.))
    seed(45); K = kits['Steps'] = Kit()
    for way, P, Z, wet, far in G.ways:
        if way.kind != plans.ROAD: steps(K, P, Z, plans.WIDTH[way.kind])
    if K.b: g.kit('Steps', K, env)
    seed(3); kits['Paving'] = paving(G, plan, decks); g.kit('Paving', kits['Paving'], env); g.node('Ground', env, mesh=g.mesh('Ground', ground_mesh(G), colour=(.1, .1, .1)))
    if plan.square is not None: seed(41); o = (plan.square - c).mean(0); kits['Fountain'] = planting.grow(pr.fountain()); g.kit('Fountain', kits['Fountain'], env, (*o, float(G.base(*o)) + .03)); p.boxes.append(Box(o, (1, 0), 2.6, 2.6)); p.square = o

    # ---- gardens, trees ----
    seed(71); I = {}
    for n, make in dict(Barrel=pr.barrel, Tub=pr.flower_tub, Bench=pr.bench, Fence=pr.fence_panel, Bed=planting.garden_bed, Woodpile=pr.woodpile).items(): K = kits[n] = Kit(); make(K); I[n] = g.model(n, planting.grow(K))
    count = [0]; facing = lambda d: math.atan2(d[0], -d[1])

    def put(n, x, y, rot=0.): count[0] += 1; g.place(I[n], f'{n}.{count[0]}', life, (float(x), float(y), float(G.base(x, y))), rot)
    for h in joined:
        for at, out, dx, w in h.doors:
            s = np.array([-out[1], out[0]])
            for k, x in enumerate((-dx + .5, w - dx - .5)):
                if abs(x) > 1.4 and R.random() < .7: put(('Tub', 'Barrel', 'Bench')[(k + len(h.name) + int(dx * 10)) % 3], *(at + s * x + out * .4), facing(out))
    clear = lambda x, y, m: bool(G.at(G.room, x, y) > m) and not bool(G.at(G.wet.astype(float), x, y) > .05) and abs(x) < HALF - 2 and abs(y) < HALF - 2
    P = planting.Plants(p.boxes, clear); gardens = np.full((G.n, G.n), 0.)
    for h in joined:
        for q in h.cells:
            (a, b), (e, f) = q.front(), q.back(); o = (e - a) / np.hypot(*(e - a)); w, d = R.uniform(4.5, 6), R.uniform(6, 10); m = (e + f) / 2 + o * (1.2 + d / 2); b = Box(m, (-o[1], o[0]), w / 2, d / 2); cs = [b.c + b.u * i * b.hw + b.v * j * b.hl for i, j in ((-1, -1), (1, -1), (1, 1), (-1, 1))]; zs = [float(G.base(*k)) for k in cs]
            if R.random() > .6 or np.ptp(zs) > 2.2 or not all(clear(*k, .5) for k in cs) or any(min(float(B.dist(*k)) for k in [*cs, b.c]) < .3 for B in p.boxes): continue
            p.boxes.append(b); gardens = np.maximum(gardens, b.dist(G.x, G.y) < .05)
            for j in range(int(b.hl * 2 / 1.9)): put('Bed', *(b.c - b.u * (b.hw - 2.2) + b.v * (-b.hl + 1.3 + j * 1.8)), math.atan2(b.u[1], b.u[0]))
            for a, e in zip(cs, cs[1:] + cs[:1]):
                L = np.hypot(*(e - a)); n = max(1, round(L / 2)); t = (e - a) / L
                for i in range(n): put('Fence', *(a + t * L * i / n), math.atan2(t[1], t[0]))
    near = ndimage.distance_transform_edt(np.array(plan.gardens < 0)) if plan.gardens is not None else None
    if plan.church:
        for s1, s2, h in ((1, 1, 12), (-1, 1, 9), (1, -1, 13)): q = plan.church[0] - c + u * s1 * 9.5 + v * s2 * 9.5; P.plant('village', *q, h, 2.5)
    spot = lambda far=1.: (R.uniform(-1, 1) * (HALF - 3) * far, R.uniform(-1, 1) * (HALF - 3) * far); where = lambda x, y: tuple(np.round(np.array([y + c[1], x + c[0]])).astype(int).clip(0, near.shape[0] - 1)); shore = lambda x, y: float(land.at(land.shore, x + c[0], y + c[1]))
    for _ in range(3600):
        x, y = spot(); off = near[where(x, y)]
        if off == 0 and R.random() < .35 and P.clear(x, y, 2.): P.plant('fruit' if R.random() < .8 else 'village', x, y, R.uniform(4, 5.5), 2)
        elif shore(x, y) < 14 and R.random() < .55 and P.clear(x, y, 3.): P.plant('waterside', x, y, R.uniform(8, 13), 2.4)
        elif 0 < off < 30 and R.random() < .4 and planting.rough(x, y, 31) > .5 and P.clear(x, y, 2.5): P.plant('fruit', x, y, 4.8, 2.2)
    # The woods stand where nobody has cleared them: about the village's fields, closing in towards
    # the edge, where the landscape's own begin; on steep ground nearer.
    for _ in range(15000):
        x, y = spot(); off = near[where(x, y)]
        if off <= 26: continue
        edge = HALF - max(abs(x), abs(y)); steep = float(land.at(land.slope, x + c[0], y + c[1])); wild = off / 130. + max(0., 1 - edge / 90.) * .8 + min(steep, .6) * .7 + 1.1 * (float(planting.rough(x / 3, y / 3, 33)) - .5)
        if wild > .95 and shore(x, y) > 9 and P.clear(x, y, 2.2): P.plant('wood' if R.random() < .7 else 'conifer', x, y, R.uniform(10, 18), 1.9)
    p.plants = P

    # ---- what covers the ground ----
    rgb = [ndimage.gaussian_filter(A[..., k], 1.) for k in (2, 3, 4)]; house = np.full((G.n, G.n), 99.)
    for b in p.joined + p.boxes[len(p.joined):len(p.joined) + bool(plan.church) + bool(stands)]:
        x0, y0 = b.c; r = b.hw + b.hl + 12; i0, i1, j0, j1 = (int(np.clip((q + HALF) / G.cell, 0, G.n)) for q in (y0 - r, y0 + r, x0 - r, x0 + r)); s = np.s_[i0:i1, j0:j1]; house[s] = np.minimum(house[s], b.dist(G.x[s], G.y[s]))

    silt = ndimage.gaussian_filter(G.wet.astype(float), 1.5)  # the bed of a lake, and its margin

    def colour(x, y):
        """The landscape's own colours at the edge, greener where the village grazes and mows."""
        q = [(np.asarray(y) + c[1]) / spacing, (np.asarray(x) + c[0]) / spacing]; C = np.stack([ndimage.map_coordinates(k, q, order=1, mode='nearest') for k in rgb], -1);
        mown = smooth((HALF - np.maximum(np.abs(x), np.abs(y))) / 60.) * .6; n = planting.rough(x, y, 11); green = np.array([.062, .092, .024]) * (1 - n[..., None]) + np.array([.11, .135, .038]) * n[..., None]; C = C * (1 - mown[..., None]) + green * mown[..., None]; bed = smooth(G.at(silt, x, y))[..., None]; return C * (1 - bed) + np.array([.17, .15, .105]) * (.8 + .4 * n[..., None]) * bed

    def earth(x, y):
        room, near_, bed = (G.at(f, x, y) for f in (G.room, house, gardens)); ragged = .5 * (planting.patches(x, y, 1.7, 16) - .5); return np.maximum(np.maximum(1 - smooth((room + ragged) / .9), .8 * (1 - smooth((near_ + ragged) / 1.2))), .7 * bed)

    def turf(x, y):
        room, near_, bed = (G.at(f, x, y) for f in (G.room, house, gardens)); i = [(np.asarray(y) + c[1]), (np.asarray(x) + c[0])]; plot = ndimage.map_coordinates(near, i, order=1, mode='nearest'); on = smooth((room - .2) / .8) * smooth((near_ - .3) / .8) * (1 - bed) * ~(G.at(G.wet.astype(float), x, y) > .2); kept = 1 - smooth((plot - 3) / 8); bank = ndimage.map_coordinates(land.shore, [q / land.cell for q in i], order=1, mode='nearest'); rush = (1 - smooth((bank - 3) / 5)) * on
        return on * kept * (1 - rush), on * (1 - kept) * (1 - rush), rush
    p.grown = SimpleNamespace(plan=plan, ground=G, colour=colour, earth=earth, turf=turf, houses=joined, half=HALF, mill=milled, decks=decks, pier=pier and (pier[0] - c, *pier[1:])); p.terrain = G; return g, kits, p


def place(p, survey):
    """Where in the scene the village's middle stands, x and z; and views of it, in its own frame."""
    (x, z), half = survey['center'], survey['size'] / 2; c = p.grown.plan.centre; p.grown.cameras = views(p); return round(float(x - half + c[0]), 3), round(float(z + half - c[1]), 3)


def views(p):
    """Cameras about a grown village: from above, from the land about it, in the square and up a lane."""
    G = p.grown.ground; plan = p.grown.plan; c = plan.centre; H = lambda q: float(G.base(*np.asarray(q, float))); made = {}; houses = np.array([b.c for b in p.joined]); mid = houses.mean(0); z = H(mid); gx, gy = (float(G.at(k, *mid)) for k in np.gradient(ndimage.gaussian_filter(G.z, 30 / G.cell), G.cell)[::-1])
    down = -np.array([gx, gy]); down = down / np.hypot(*down) if np.hypot(*down) > .02 else np.array([0., -1.]); sun = np.array([-.79, -.62])  # the sun's side of it is lit
    def seen(eye, at):  # whether the ground lets it be seen
        t = np.linspace(.03, .9, 50)[:, None]; L = eye * (1 - t) + at * t; return bool((G.base(L[:, 0], L[:, 1]) + 1. < L[:, 2]).all())
    reach = float(np.percentile(np.hypot(*(houses - mid).T), 80)); turn = lambda v, a: np.array([v[0] * math.cos(a) - v[1] * math.sin(a), v[0] * math.sin(a) + v[1] * math.cos(a)])
    dirs = sorted((turn(np.array([1., 0]), a) for a in np.linspace(0, 2 * np.pi, 48, endpoint=False)), key=lambda d: -(d @ down * 1.2 + d @ sun))
    for name, off, up, lens, aim in (('aerial', 1.75, .95, 32, 0), ('panorama', 2.1, .3, 38, 6)):
        for d in dirs:
            q = mid + d * min(reach * off, .93 * HALF / max(abs(d))); eye = np.array([*q, max(H(q) + 5, z + reach * up)]); at = np.array([*mid, z + aim])
            if seen(eye, at): made[name] = dict(position=eye.tolist(), target=at.tolist(), lens=lens, ground=z); break
    def walk(name, way, at, ahead, lens=24):
        P = way[1]; k = int(np.clip(at, 0, len(P) - 1)); e = int(np.clip(k + ahead, 0, len(P) - 1)); eye = [*P[k], H(P[k]) + 1.75]; made[name] = dict(position=[float(v) for v in eye], target=[*map(float, P[e]), H(P[e]) + 3.4], lens=lens, ground=eye[2])
    if plan.square is not None:
        Q = plan.square - c; o = Q.mean(0); k = max(Q, key=lambda q: (q - o) @ sun + .4 * np.hypot(*(q - o))); eye = o + (k - o) * .93; t = o - (k - o) * .8; made['square'] = dict(position=[*map(float, eye), H(eye) + 1.75], target=[*map(float, t), H(t) + 4.], lens=21, ground=H(o))
    if p.grown.pier:  # from a boat off the landing
        (q, u, top), v = p.grown.pier, mid - p.grown.pier[0]; eye = q + u * 24 + np.array([-u[1], u[0]]) * (14 if u[0] * v[1] - u[1] * v[0] > 0 else -14); made['water'] = dict(position=[*map(float, eye), top + 1.6], target=[*map(float, q + (mid - q) * .7), top + 7.], lens=27, ground=top)
    if p.grown.mill:  # from over the water, upstream or down, whichever has the sun: early in the afternoon, as an evening's leaves its valley in the shade
        C, r, level = p.grown.mill; high = float(np.clip(math.degrees(math.atan2(r[0], r[1])) % 360, 140, 235)); sun = np.array([math.sin(math.radians(high)), math.cos(math.radians(high))]); v = np.array([-r[1], r[0]]); v = v if v @ sun > 0 else -v; eye = C + r * 17 + v * 15; made['mill'] = dict(position=[*map(float, eye), max(H(eye), level) + 2.], target=[*map(float, C + r * 2), level + 4.2], lens=27, ground=level, sun=dict(elevation=50, azimuth=high))
    best = sorted(G.ways, key=lambda w: -float((np.hypot(*(w[1][:, None] - houses[None]).transpose(2, 0, 1)).min(1) < 9).mean() * min(len(w[1]), 90) * (1 + 3 * min(float(np.ptp(w[2][:90])) / 12, 1)) * (w[0].kind == plans.LANE and w[0].name != 'square')))
    for name, w in zip(('lane', 'lane2'), best): up = w[2][-1] > w[2][0]; n = len(w[1]); walk(name, w, 6 if up else n - 7, 32 if up else -32)
    roads = [w for w in G.ways if w[0].kind == plans.ROAD]; w = roads[0]; i = int(np.flatnonzero(w[4] < 1.1 * plan.size)[-1]); walk('road', w, i, -45, 28); return made


def settle(scene, base, p):
    """Put a scene of the village into the landscape it was grown on: the land of `base`, less the
    clearing where the village's own ground is, and its sky and weather. Its mesh needn't be finest
    under the camera, which stands in the clearing."""
    land = next(o for o in base['objects'] if o['type'] == 'landscape'); x, z = place(p, land['survey']); land = {k: v for k, v in land.items() if k != 'survey'}
    land.update(clearing=dict(center=[x, z], size=2 * HALF), displacement=False, min_spacing=1.5, resolution=256); scene['objects'] = [land] + [o for o in base['objects'] if o['type'] not in ('landscape', 'skysphere')] + scene['objects']
