"""What grows: flowers in the window boxes, tubs and terraced beds that the builders leave anchors
for, and, for the renderer to grow, where trees stand and how thickly grass does."""
import math
import numpy as np
from .mesh import FINE
from .rng import N, R, seed
from .terrain import AT, lane_edge, smooth, stream_y, vineyard, forest_mask
from .terrain import turf as village_turf


def blades(K, k, C, size, g):
    """Small folded blades at points C, in the scene's own place, with random numbers of their own."""
    m = len(C)
    if not m: return
    a = g.normal(0, 1, (m, 3)); a /= np.linalg.norm(a, axis=1)[:, None]; b = np.cross(a, g.normal(0, 1, (m, 3))); b /= np.linalg.norm(b, axis=1)[:, None]; c = np.cross(a, b); z = (size * g.uniform(.6, 1.25, m))[:, None]
    V = np.stack([C - b * z, C + c * z * .55 + a * z * .18, C + b * z, C - c * z * .55 + a * z * .18], 1).reshape(-1, 3); i = 4 * np.arange(m)[:, None]; K[k].add(V, (i + np.array([[0, 1, 2, 0, 2, 3]])).reshape(-1, 3), loc=V, rnd=np.repeat(g.random(m), 4))


def grow(K):
    """Plant a building's anchors. Call it before age(), so that the plants move with the walls."""
    few = 1. if FINE[0] else .35; wide = few ** -.5  # afar, a third of the blades, as much wider
    for a in K.anchors:
        at = np.array(a['at'], float); g = np.random.default_rng(np.abs(np.round(at * 1000)).astype(int)); u = np.array(a.get('along', (1, 0, 0)), float); out = np.cross(u, (0, 0, 1.))
        if a['kind'] == 'flowerbox':  # some upright, some hanging over the front
            l = a['length']; n = int(230 * l * few); p = g.uniform(-l / 2, l / 2, n); h = np.abs(g.normal(0, .12, n)); d = g.normal(0, .08, n); hang = g.random(n) < .3
            C = at + p[:, None] * u + np.where(hang, a['width'] / 2 + g.uniform(.02, .08, n), d)[:, None] * out; C[:, 2] += np.where(hang, .04 - h * 1.3, .04 + h); f = g.random(n) < .42; blades(K, 'leaf', C[~f], .055 * wide, g); blades(K, 'flower', C[f] + [0, 0, .03], .04 * wide, g)
        elif a['kind'] == 'tub':
            n = int(320 * few); C = g.normal(0, 1, (n, 3)) * [.17, .17, .1] + at + [0, 0, .13]; f = g.random(n) < .4; blades(K, 'leaf', C[~f], .055 * wide, g); blades(K, 'flower', C[f] + [0, 0, .06], .045 * wide, g)
        elif a['kind'] == 'bed':  # a terrace's: herbs and low shrubs
            l, w = max(a['length'], .5), max(a['width'], .4)
            for _ in range(int(l * w / .22)):
                r = g.uniform(.14, .34); c = at + u * g.uniform(-.5, .5) * l - out * g.uniform(-.5, .5) * w; n = int(900 * r * few); C = g.normal(0, .45, (n, 3)) * r + c + [0, 0, r * .8]; C[:, 2] = np.maximum(C[:, 2], c[2] + .01); f = g.random(n) < (.3 if g.random() < .3 else 0.); blades(K, 'leaf', C[~f], .05 * wide, g); blades(K, 'flower', C[f], .035 * wide, g)
    return K


def garden_bed(K, w=3.2, l=1.1):
    """Rows of cabbages and herbs."""
    g = np.random.default_rng(7)
    for i in range(int(w / .32)):
        for y in np.linspace(-l / 2 + .15, l / 2 - .15, 3): blades(K, 'cabbage' if g.random() < .5 else 'leaf', g.normal(0, 1, (26, 3)) * [.07, .07, .05] + [-w / 2 + .16 + i * .32, y, .1], .07, g)


class Plants(dict):
    """Kind of tree -> where each stands and how tall: [(x, y, height)]."""
    def __init__(s, boxes, ways): s.boxes, s.ways, s.taken = boxes, ways, []  # ways(x, y, m): whether clear of roads and water by m
    def clear(s, x, y, m): return s.ways(x, y, m) and all(float(b.dist(x, y)) > m for b in s.boxes) and all(math.hypot(x - a, y - b) > c + m for a, b, c in s.taken)
    def plant(s, kind, x, y, height, r=3.5): s.taken.append((x, y, r)); s.setdefault(kind, []).append((float(x), float(y), height * R.uniform(.88, 1.12)))


def village(p, gardens):
    """Trees of a village on a stream: in it, along the water, orchards, and woods and hedges on the hills."""
    seed(51); wl = AT.weinland; P = Plants(p.boxes, lambda x, y, m: float(lane_edge(np.array([x]), np.array([y]))[0]) > m and abs(y - float(stream_y(x))) > 4.4 and not (wl and bool(vineyard(x, y))))
    if wl: P.plant('village', *AT.linden, 12.5); (x, y), hx, hy, _ = AT.terrace; [P.plant('village', x + a * hx, y + b * hy, h, 2.5) for a, b, h in ((-.86, .8, 12), (-.86, -.75, 10), (.8, .8, 9))]
    else:
        u = AT.church_dir; v = np.array([-u[1], u[0]]); P.plant('village', -9.5, 35.5, 10.5, 2.5); P.plant('village', *(AT.knoll + u * 11 + v * 9.5), 11.5); P.plant('village', *(AT.knoll - u * 12 - v * 9.5), 14); P.plant('village', *(AT.knoll - u * 11 + v * 9), 8.5)
    for _ in range(700):
        x, y = R.uniform(-110, 110), R.uniform(-105, 125); near = abs(y - float(stream_y(x))) < 11
        if -48 < x < 24 and y < -57 or -20 < x < 16 and y < -33: continue  # keep the approach open
        if (near and R.random() < .35 or R.random() < .16) and P.clear(x, y, 4.2): P.plant('waterside' if near else 'village', x, y, R.uniform(8, 13), 2.2 if near else 4)
    for i in range(6):  # orchard east of the mill
        for j in range(5):
            x, y = 50 + i * 6 + R.uniform(-.6, .6), -18 + j * 6 + R.uniform(-.6, .6)
            if P.clear(x, y, 1.6): P.plant('fruit', x, y, 4.4, 1.5)
    seed(57); n = 60000; a = N.random(n) * 2 * np.pi; r = np.sqrt(N.uniform(118 ** 2, 430 ** 2, n)); x, y = r * np.cos(a), 20 + r * np.sin(a); free = lane_edge(x, y); w = np.abs(y - stream_y(x)); vines = vineyard(x, y) if wl else np.zeros(n, bool)
    wood = (forest_mask(x, y) + N.normal(0, .22, n) > 1.0) & (w > 16) & (free > 6) & (N.random(n) < np.interp(r, [120, 250, 430], [1, .75, .45])) & ~vines; hedge = (np.abs((x * np.cos(1.9) + y * np.sin(1.9)) % 57) < 1.6) & (N.random(n) < .8) & (w > 20) & (free > 5) & ~vines & ~(wl & (y > 80))
    for k in np.flatnonzero(wood | hedge): P.setdefault('hedge' if not wood[k] else 'wood' if R.random() < .4 else 'conifer', []).append((float(x[k]), float(y[k]), R.uniform(8, 14) if wood[k] else R.uniform(4, 7)))
    if wl:  # vines in rows down the slope
        X, Y = (q.ravel() for q in np.meshgrid(np.arange(-190, 190, 1.9), np.arange(80, 200, 1.15))); k = vineyard(X, Y) & (lane_edge(X, Y) > 1.2)
        for b in p.boxes: k &= b.dist(X, Y) > 1.
        m = int(k.sum()); P['vine'] = [(float(a), float(b), float(h)) for a, b, h in zip(X[k] + N.normal(0, .06, m), Y[k] + N.normal(0, .12, m), N.uniform(1.35, 1.75, m))]
    for q, b in gardens:
        if R.random() < .7: P.plant('fruit', *(b.c + b.u * (b.hw - 1.8)), 4, 1)
    return P


def lakeside(p):
    """Trees about the quay's houses: olives and a few shade trees on the terrace, woods up the hill."""
    seed(51); P = Plants([q['box'] for q in p.placed], lambda x, y, m: True)
    for _ in range(260):
        x, y = R.uniform(-90, 100), R.uniform(23, 60)
        if P.clear(x, y, 3.2): southern(P, x, y)
    seed(57); n = 30000; x, y = N.uniform(-650, 650, n), 58 + 700 * N.random(n) ** 1.5; return slope(P, x, y, (y - 64) / 25)


def hillside(p):
    """Trees of the steep village: olives by the houses' ends and above the top lane, then woods."""
    from .hillside import RC, SITE, TOP
    a, b = SITE.a, SITE.b_; polar = lambda x, y: (np.hypot(x, np.asarray(y) + RC), np.arctan2(x, np.asarray(y) + RC)); seed(51); P = Plants([q['box'] for q in p.placed], lambda x, y, m: True)
    for _ in range(900):
        x, y = R.uniform(-120, 130), R.uniform(0, 110); q, t = polar(x, y); off = (t < a - .05 or t > b + .05) and q > RC + 26 or q > TOP + 14
        if off and P.clear(x, y, 3.): southern(P, x, y)
    seed(57); n = 42000; q, t = RC + 40 + 620 * N.random(n) ** 1.3, N.uniform(-1.3, 1.3, n); inside = (t > a - .06) & (t < b + .06); x, y = q * np.sin(t), q * np.cos(t) - RC; return slope(P, x, y, np.where(inside, q - TOP - 24, q - RC - 75) / 25)


def southern(P, x, y): kind, lo, hi = R.choices((('olive', 4, 6), ('cypress', 8, 14), ('village', 7, 11)), (5, 2, 3))[0]; P.plant(kind, x, y, R.uniform(lo, hi), 2.4)


def slope(P, x, y, d):
    """Woods where d is over 0, closed by 1."""
    k = (N.random(len(x)) < np.clip(d, 0, 1)) & (np.sin(x * .03 + 1) + np.sin(y * .037 + x * .01) > -1.5)
    for b in P.boxes: k &= b.dist(x, y) > 5
    for i in np.flatnonzero(k): P.setdefault('wood' if R.random() < .85 else 'conifer', []).append((float(x[i]), float(y[i]), R.uniform(8, 15)))
    return P


def turf(region, p, x, y, houses):
    """How thickly grass grows: kept short, left long, and rushes at the water."""
    if region == 'ticino': on = smooth((y - 21.) / 1.) ; d = y - 46
    elif region == 'collina':
        from .hillside import RC, SITE, TOP
        q, t = np.hypot(x, y + RC), np.arctan2(x, y + RC); out = (t < SITE.a - .02) | (t > SITE.b_ + .02); on = np.where(out, smooth((q - RC - 35) / 3), smooth((q - TOP - 1.5) / 2)); d = q - TOP - 12
    else:
        k, m, b = village_turf(x, y, houses)
        for o in getattr(p, 'yards', ()): f = smooth((o.dist(x, y) - .2) / .8); k, m = k * f, m * f
        return k, m, b
    on = on * smooth((houses - .25) / .7) * (1 - smooth((np.hypot(x, y - 20) - 118) / 8)); long = smooth(d / 12); return on * (1 - long), on * long, 0. * x
