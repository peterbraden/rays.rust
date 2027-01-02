"""A steep lake village on lanes that climb and bend, with a belle epoque quarter on the shore.

lanes.py lays out the site. Every house on the hill is then built to measure: its depth fills the space between two lanes and its
storeys are as high as they must be for the front door to meet one lane and the back door, two storeys up, the next.
"""
import math
from types import SimpleNamespace
import numpy as np
from . import belle, lakes, planting, stairs
from .gltf import GLB
from .lakeside import BRICK, BROWN, CREAM, FR, GREEN, GREY, LOG, OCHRE, ROSE, SIENNA, SKY, SM, STRAW, WHITE, WIN, sheet
from .lanes import Site
from .layout import Box
from .mesh import Builder, Kit
from .settle import age
from .rng import N, R, seed
from .walls import stones

RC = 130.  # distance from the centre of the bay to the front of the first row
SPAN = (-22.5, 12.)  # degrees covered by the lanes
C = np.array([0., -RC])
SAGE, PEACH, LEMON, STONEGREY = (.5, .53, .38), (.72, .43, .24), (.74, .6, .24), (.5, .47, .4)

# lake front: width, wall, trim, shutters, and what townhouse() needs; h is the height of the first floor
RIVA = dict(
    RivaStretta=(5.8, BRICK, CREAM, GREEN, lambda h: dict(arches=2, low=.9, floors=[FR(h or 3.3, n=2, balcony='long'), WIN(3.0, n=2), WIN(2.9, n=2)], chim=(.3,))),
    RivaOcra=(9.6, OCHRE, WHITE, BROWN, lambda h: dict(arches=3, floors=[FR(h or 3.6, n=3, balcony='mid', hood='hood'), WIN(n=3), SM(n=3)], decor=1)),
    RivaPalazzo=(14.2, STRAW, WHITE, BROWN, lambda h: dict(arches=5, support='column', floors=[FR(h or 4.2, n=5, balcony='mid', hood='triangle'), WIN(3.7, n=5, hood='segment'), SM(2.0, n=5)], decor=1, chim=(.2, .85), altana=True)),
    RivaLoggia=(7.4, ROSE, WHITE, BROWN, lambda h: dict(arches=2, support='column', floors=[WIN(h or 3.3, n=2, hood='hood'), LOG(n=4)], chim=(.7,))),
    RivaCeleste=(8.2, SKY, WHITE, GREY, lambda h: dict(arches=2, floors=[FR(h or 3.4, n=3, balcony='each'), WIN(3.1, n=3)], chim=(.5,))),
    RivaCrema=(6.6, CREAM, WHITE, GREEN, lambda h: dict(arches=2, low=.95, floors=[WIN(h or 3.2, n=2, hood='hood'), WIN(3.0, n=2), LOG(2.8, n=3)], chim=(.2,))),
    RivaSiena=(10.4, SIENNA, CREAM, BROWN, lambda h: dict(arches=3, floors=[FR(h or 3.5, n=4, balcony='long'), WIN(3.2, n=4)], decor=0, chim=(.3, .8))))
# hill: width, position of the door, shutters, and the storeys above the ground floor for a storey height h
W_, F_, S_, G_ = (lambda h, n, **k: WIN(h, n=n, **k)), (lambda h, n, **k: FR(h, n=n, **k)), (lambda n: SM(1.8, n=n)), (lambda h, n: LOG(h, n=n, low=.85))
COLLE = dict(
    ColleOcra=(7., 1, GREEN, lambda h: dict(floors=[W_(h, 2), F_(h, 2, balcony='long'), W_(2.9, 2)], stone=True, hip=True)),
    ColleRosa=(8., 0, BROWN, lambda h: dict(floors=[W_(h, 3), W_(2.9, 3), G_(2.9, 4)])),
    ColleBianca=(6., 0, GREEN, lambda h: dict(floors=[W_(h, 2), F_(2.95, 2, balcony='each')], stone=True)),
    ColleSiena=(9., 1, BROWN, lambda h: dict(floors=[F_(h, 3, balcony='mid'), W_(3., 3), S_(3)], decor=1)),
    CollePietra=(6.6, 0, BROWN, lambda h: dict(floors=[W_(h, 2), W_(2.9, 2), S_(2)], stone=True, chim=(.3,))),
    ColleLimone=(7.4, 1, BROWN, lambda h: dict(floors=[W_(h, 2), G_(3., 3)], hip=True, chim=(.4,))),
    ColleSalvia=(6.4, 1, BROWN, lambda h: dict(floors=[W_(h, 2), W_(2.9, 2), F_(2.9, 2, balcony='long')])),
    CollePesca=(8.4, 1, GREEN, lambda h: dict(floors=[W_(h, 3), F_(3., 3, balcony='each')], stone=True)),
    ColleTorre=(5.6, 0, GREEN, lambda h: dict(floors=[W_(h, 2), W_(2.9, 2), W_(2.9, 2), G_(2.7, 3)], hip=True, stone=True, chim=(.2,))),
    ColleGrigia=(7.2, 1, GREY, lambda h: dict(floors=[F_(h, 2, balcony='each'), W_(3.05, 2), S_(2)], pitch=25)))
WALLS = [OCHRE, ROSE, CREAM, SIENNA, STONEGREY, LEMON, SAGE, PEACH, BRICK, STRAW]
FIXED = dict(Romanica=(15, lakes.romanesque, None, None, None), GrandHotel=(31, belle.grand_hotel, (.76, .56, .3), (.8, .76, .66), GREEN), CasaBovindo=(32, belle.bow_house, (.55, .56, .4), (.8, .76, .66), GREEN), VillaLiberty=(33, belle.liberty_villa, (.72, .47, .3), (.8, .76, .66), GREEN))

# rows from left to right: houses touching inside a list, between them stairs and plots with their least width in metres; the ends become terraced plots
STAIR, PASS, BED = 'stair', 'passage', 'bed'
PLAN = [
    [['RivaStretta', 'RivaOcra'], (STAIR, 2.6), ['RivaPalazzo', 'RivaLoggia'], (PASS, 2.7), ['RivaCeleste', 'RivaCrema'], (STAIR, 2.2), ['RivaSiena']],
    [['ColleBianca', 'ColleOcra'], (BED, 4.5), ['ColleSiena', 'CollePietra'], (PASS, 2.5), ['ColleRosa'], (STAIR, 2.4), ['ColleGrigia', 'CollePesca'], (BED, 3.5), ['ColleLimone', 'ColleTorre']],
    [['ColleSalvia', 'CollePesca'], (STAIR, 2.4), ['ColleLimone', 'ColleTorre'], (BED, 5.), ['ColleOcra', 'ColleSiena'], (PASS, 2.5), ['CollePietra', 'ColleRosa'], (STAIR, 2.4), ['ColleBianca', 'ColleGrigia']],
    [['ColleGrigia', 'ColleRosa', 'CollePietra'], (STAIR, 2.4), ['ColleOcra'], ('imperial', 0.), ['ColleSiena', 'ColleBianca'], (BED, 4.), ['CollePesca', 'ColleLimone']]]


def doors(w, d):
    n = max(2, int(w / 2.7)); m = max(2, int(w / 3)); return w * (d % n + .5) / n, w - w * (m // 2 + .5) / m


SITE = Site(RC, SPAN, PLAN, {**{n: v[0] for n, v in RIVA.items()}, **{n: v[0] for n, v in COLLE.items()}}, {**{n: doors(v[0], 0) for n, v in RIVA.items()}, **{n: doors(v[0], v[1]) for n, v in COLLE.items()}}, bend=2.)
TOP = SITE.top


def polar(r0, th0, z):
    """Frame wrapped round the bay: a along the arc from angle th0, b outwards from radius r0, d up."""
    return lambda a, b, d=0: np.array([(r0 + b) * math.sin(th0 + a / r0), (r0 + b) * math.cos(th0 + a / r0) - RC, z + d])


def sector(K, mat, r0, r1, t0, t1, z0, z1, n=40):
    t = np.linspace(t0, t1, n); P = [(r1 * math.sin(a), r1 * math.cos(a) - RC) for a in t[::-1]] + [(r0 * math.sin(a), r0 * math.cos(a) - RC) for a in t]; K.prism(mat, P, z0, z1, lambda a, b, d: np.array([a, b, d]))


def ground():
    """Made ground of the climbing lanes with their paving, quay and shore stairs."""
    K = Kit(); S = SITE; a, b = S.a, S.b_; cap = np.array([[0, 1, 2], [0, 2, 3]]); E = 1.5; up = lambda r, t, z: np.stack([r * np.sin(t), r * np.cos(t) - RC, z], -1)
    for i in range(1, S.n + 1):
        cuts = [v for h in S.houses if h.row == i - 1 for v in h.rear[1]] + [q.th + s * max(abs(v) for v in q.sides) / S.front[i - 1] for q in S.ways if q.row == i - 1 for s in (-1, 1)]; T = np.unique(np.concatenate([np.linspace(a, b, 260), S.knots[i][0], *[[v - 1e-5, v + 1e-5] for v in cuts]]).clip(a, b)); T = T[np.r_[True, np.diff(T) > 1e-7]]
        z, f, e = S.z(i, T), S.f(i, T) + 1. if i < S.n else 0 * T + TOP, S.edge(i - 1, T); lo = S.z(i - 1, T) - 2.5; K.loft('mortar', list(np.stack([up(e, T, lo), up(f, T, lo), up(f, T, z - .03), up(e, T, z - .03)], 1)), cap)
        if i < S.n: t = np.linspace(a, b, 160); z = S.z(i, t); r0, r1 = S.f(i, t) + .9, S.b(i, t) + .4; K.loft('mortar', list(np.stack([up(r0, t, z - 5), up(r1, t, z - 5), up(r1, t, z - .95), up(r0, t, z - .95)], 1)), cap)
        rr = S.front[i]; L = (b - a) * rr; out = .95 if i < S.n else 11.; wn = 2.75 + E + out
        def F(p, q, d=0, i=i, rr=rr, out=out, wn=wn): t = a + p / rr; r0 = S.b(i - 1, t) - E; r1 = S.f(i, t) + out; r = r0 + (r1 - r0) * q / wn; return np.array([r * math.sin(t), r * math.cos(t) - RC, S.z(i, t) + d])
        holes = []
        for q in S.ways:
            if q.row == i - 1: s = q.sides; r = q.run + S.front[i - 1]; holes.append(((q.th - a) * rr + (min(s[1], s[0]) - .3) * rr / r, -1, (q.th - a) * rr + (max(s[3], s[2]) + .3) * rr / r, E))
        stones(K, F, L, wn, holes, row=.42, k='paving', ln=(.35, .9), d=-.004)
        for p in np.arange(1.3, L - 1, 1.3):  # raised granite cords for a foothold where the lane is steep
            g = abs(float(S.z(i, a + (p + .3) / rr) - S.z(i, a + (p - .3) / rr))) / .6; inside = any(x0 < p < x1 for x0, _, x1, _ in holes)
            if g > .04 and not inside: [K.prism('granite', [(p, u), (p + .16, u), (p + .16, v - .015), (p, v - .015)], -.08, .028, F) for u, v in zip(np.linspace(E * .55, wn - (0. if i < S.n else 7.), 6)[:-1], np.linspace(E * .55, wn - (0. if i < S.n else 7.), 6)[1:])]
        for s, t in ((-1, a), (1, b)):  # ends of the terraces
            u = np.array([math.sin(t), math.cos(t), 0]); m = s * np.array([math.cos(t), -math.sin(t), 0]); r0 = float(S.b(i - 1, t)); r1 = float(S.b(i, t)) if i < S.n else TOP; lo, hi = float(S.z(i - 1, t)) - 1, float(S.z(i, t)); stones(K, lambda p, q, d=0: np.array([0, -RC, lo]) + u * (r0 + p) + m * d + np.array([0, 0, q]), r1 - r0, hi - lo - .03, row=.4, k='gneiss', ln=(.5, 1.2), d=.06)
    q0, q1 = np.radians((-30., 52.)); rq = RC - 9.5; sector(K, 'mortar', rq, RC + 40, q0, q1, -4.5, -.03, 70); stones(K, polar(rq + .6, q0, 0), (q1 - q0) * rq, 10.2, row=.6, k='paving', ln=(.6, 1.5), d=-.012); t = np.radians(17.); stones(K, polar(RC + .8, t, 0), (q1 - t) * RC, 32, row=.9, k='paving', ln=(.9, 2.), d=-.012)
    gaps = [np.radians(v) for v in (-12.5, 10.5)]; g = 2.6 / rq; cuts = [q0] + [v for c in gaps for v in (c - g, c + g)] + [q1]
    for c0, c1 in zip(cuts[::2], cuts[1::2]):
        w = (c1 - c0) * rq; stones(K, polar(rq - .1, c0, .05), w, .72, row=.72, k='granite', ln=(1.2, 2.2), d=0); F = polar(rq, c0, -2.6); stones(K, lambda p, q, d=0: F(p, -d, q), w, 2.56, row=.38, k='gneiss', ln=(.4, 1.), d=.05)
    for c in gaps:
        for i in range(9): F = polar(rq, c - g, 0); K.prism('granite', [(0, -.34 * (i + 1)), (2 * g * rq, -.34 * (i + 1)), (2 * g * rq, .6 if i == 0 else -.34 * i), (0, .6 if i == 0 else -.34 * i)], -4, -.17 * (i + 1) + .02, F)
    return K


def shore(sd):
    """Other fronts for the first row: for each house what townhouse() needs, and its colours."""
    from . import quay; H = [h for h in SITE.houses if h.row == 0]
    return quay.design([h.W for h in H], [not h.side[1] for h in H[:-1]], np.random.default_rng(sd), [first(h) for h in H])


def first(h): return h.rise - 3.9 if 2.9 <= h.rise - 3.9 <= 4.3 else None  # the height of the first floor if the lane behind is over it


def build(region='collina', log=lambda *a: None, setting=True, joined=None):
    """joined: a seed for other fronts along the shore, chosen by wave function collapse (quay.py)."""
    S = SITE; kits, P = {}, SimpleNamespace(placed=[], gardens=[], links=[], houses=[]); g = GLB(); town, ways = g.node('Buildings'), g.node('Stairs')
    at = lambda r, t: C + r * np.array([math.sin(t), math.cos(t)])
    def put(n, K, c, th, z, colours, parent=town, row=None, model=None):
        """c: middle of the front; th: angle of the outward direction, clockwise from north."""
        kits[n] = K; u, v = np.array([math.cos(th), -math.sin(th)]), np.array([math.sin(th), math.cos(th)]); W, d = K.size; wall, trim, shut = colours; w = wall or WHITE; tint = {k: v for k, v in dict(plaster=w, stucco=trim or WHITE, bugnato=tuple(.93 * c for c in w), persiana=shut or BROWN).items() if k in K.b}
        q = dict(name=n, model=n, loc=(float(c[0]), float(c[1])), z=z, rot=-th, tints=tint, box=Box(np.array(c) + v * d / 2, u, W / 2, d / 2), stair=getattr(K, 'flight', None), row=row); P.placed.append(q); g.kit(n, K, parent, (*c, z), -th, tint); return q
    count, last = {}, None; fronts = shore(joined) if joined is not None else None
    for k, h in enumerate(S.houses):
        n = h.name; count[n] = count.get(n, 0) + 1; nm = n if count[n] == 1 else f'{n}{count[n]}'; seed(100 + k)
        if h.row == 0:
            w, wall, trim, shut, spec = RIVA[n]; f = h.rise - 3.9; spec = spec(first(h))
            if fronts: spec, (wall, trim, shut) = fronts[k]
            K = lakes.townhouse(W=w, D=h.D, rise=h.rise, side=h.side, **({'hp': h.rise} if abs(f) < .3 else {}), **spec)
        else:
            w, door, shut, spec = COLLE[n]; H = h.rise / 2; trim = CREAM if k % 5 == 0 else WHITE; c = [v for v in WALLS if v != last]; wall = c[(7 * k + 3 * h.row) % len(c)]; K = lakes.townhouse(**{**dict(W=w, D=h.D, arches=0, hp=H, rise=h.rise, side=h.side, hood='plain', door=door, chim=(.7,), pitch=20 + k % 4), **spec(H)})
        planting.grow(K); age(K, 100 + k, 'masonry', 1. if h.row else .7, h.side, True); last = wall; q = put(nm, K, h.p + h.u * h.W / 2, h.th, h.z, (wall, trim, shut), row=h.row); q['site'] = h; P.houses.append(q); log(nm)
    for k, w in enumerate(S.ways):
        seed(300 + k); n = f'{w.kind.capitalize()}{w.row}{"abcdefg"[sum(v.row == w.row and v.kind == w.kind for v in S.ways[:k])]}'
        if w.kind == BED: K = planting.grow(stairs.beds(w.clear, w.rise - .22, w.run, sides=w.sides))
        elif w.kind == 'imperial': n = 'Scalinata'; K = stairs.imperial(w.rise, w.run, width=2 * max(abs(v) for v in w.sides) + .5); axis = w.th
        else: K = stairs.alley(w.clear, w.rise, w.run, passage=w.kind == PASS, sides=w.sides)
        if w.kind == PASS: age(K, 300 + k, 'masonry', .6, (False, False), True)
        q = put(n, K, w.o, w.th, w.z, (WALLS[(4 * w.row + 1) % 10], WHITE, GREEN), ways, w.row); q['link'] = w.kind; q['site'] = w; P.links += [(w.row, w.row + 1, q)] if w.kind != BED else []
    for n, r, t, z in (('Romanica', S.front[S.n] + 11.5, axis - .012, float(S.z(S.n, axis))), ('GrandHotel', RC + 9, .5, 0.), ('CasaBovindo', RC + 3, .725, 0.), ('VillaLiberty', RC + 4, .85, 0.)): sd, make, *col = FIXED[n]; seed(sd); put(n, age(planting.grow(make()), sd, 'monument', dict(Romanica=1., VillaLiberty=.4).get(n, .15), along_x=n != 'Romanica'), at(r, t), t, z, col); log(n)
    if setting:
        env = g.node('Setting'); seed(3); log('setting'); g.kit('Ground', ground(), env); seed(5); m = g.model('Lamp', belle.lamp())
        for i, t in enumerate(np.radians(np.arange(-27, 51, 4.6))): g.place(m, f'Lamp{i}', env, (*at(RC - 7.6, t), 0), -t)
        a, b = S.a, S.b_; s0 = lambda t: np.clip(np.minimum(t - a, b - t) / .004, 0, 1)  # 1 inside the lanes
        def base(T, Q):
            out = np.empty_like(Q)
            for k, t in enumerate(np.clip(T[0], a, b)): out[:, k] = np.interp(Q[:, k], [RC, *[float(S.f(i, t)) - 1.3 for i in range(1, S.n + 1)], TOP], [float(S.z(i, t)) for i in range(S.n + 1)] + [float(S.z(S.n, t)) + .1]) + np.clip(Q[:, k] - TOP, 0, None) * .45
            return out
        def land(T, Q):
            slope = base(T, Q); k = np.clip((T - b) / .1, 0, 1) * np.clip((.98 - T) / .1, 0, 1); shelf = np.where(Q < RC + 34, -.06, (Q - RC - 34) * .5); out = slope * (1 - k) + shelf * k; inn = np.where(Q < TOP - 1, -3., slope); w = s0(T); z = out * (1 - w) + inn * w; f = np.clip(Q - TOP, 0, None)
            return np.where(Q < RC - 1, -3., z) + f * .13 * (np.sin(T * 5 + 2.2) + .5 * np.sin(T * 11 + .6) + .22 * np.sin(T * 23 + 3)) + np.clip(f, 0, 120) / 120 * 1.2 * np.sin(T * 60 + Q / 23) - np.clip((Q - 1150) / 450, 0, None) ** 2 * 260 - .05
        T, Q = np.unique(np.concatenate([np.linspace(-1.35, 1.35, 150), [a, a + .004, b - .004, b]])), np.concatenate([[RC - 8, RC - 1.01, RC - .99, RC + 2, RC + 12, RC + 22, RC + 33.9, RC + 40, RC + 47, RC + 54, TOP - 20, TOP - 1.01, TOP - .99], np.linspace(TOP + 8, 1700, 80)]); tt, qq = np.meshgrid(T, Q); zz = land(tt, qq)
        B = Builder('ground'); V = np.stack([qq * np.sin(tt), qq * np.cos(tt) - RC, zz], -1).reshape(-1, 3); w = len(T); i = (np.arange(len(Q) - 1)[:, None] * w + np.arange(w - 1)).reshape(-1, 1); B.add(V, np.concatenate([i + [0, 1, w + 1], i + [0, w + 1, w]])); q = qq.reshape(-1, 1); col = np.array([.19, .175, .145]) + np.clip((q - TOP) / 120, 0, 1) * np.array([-.09, -.065, -.085]); g.node('Land', None, mesh=g.mesh('Land', B, colour=col)); P.colour = lambda x, y: np.array([.19, .175, .145]) + np.clip((np.hypot(x, y + RC) - TOP) / 120, 0, 1)[..., None] * np.array([-.09, -.065, -.085])
        q = N.uniform(0, 2 * np.pi, (14, 1, 1)); th = N.normal(1.2, .55, (14, 1, 1)); k = 2 * np.pi / N.uniform(1.1, 4.5, (14, 1, 1)); wave = lambda X, Y: -1.35 + (.012 / k * np.sin(k * (X * np.cos(th) + Y * np.sin(th)) + q)).sum(0) * np.clip((Y + 135) / 40, 0, 1); lk = (.012, .04, .045)
        sheet(g, 'Lake', 'lake', np.arange(-115, 115.2, .36), np.arange(-135, -7, .36), wave, lk); far = lambda X, Y: X * 0 - 1.42; sheet(g, 'FarLake', 'lake', [-3000, 3000], [-3000, -134], far, lk)
        for e, f in ((-3000, -114), (114, 3000)): sheet(g, f'Lake{e}', 'lake', [e, f], [-135, 0], far, lk)
    P.plants = planting.hillside(P); return g, kits, P
