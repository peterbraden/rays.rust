"""A quarter of joined houses: rows of irregular cells along the lanes, chosen by wave function collapse.

After Townscaper: each cell is a four-sided plot fitted to its street, and what stands on it is
chosen so that it agrees with its neighbours. A tile says how many upper storeys, which way the
roof runs, what the ground floor is of, the plaster's colour, the jetty, and which cell of its
house this is; neighbours of one house agree in all of it and share walls, floors and a roof, and
neighbours of different houses differ in colour and by a storey at most. The fronts' windows and
braces are chosen the same way, after the region's own (grammar.py). Townscaper bends finished pieces to its cells; here each is built
to its cell, so timbers and tiles keep their true sizes.
"""
import math
from itertools import product
from multiprocessing import cpu_count, get_context
import numpy as np
from .buildings import arch_holes, stone_frame, voussoirs
from .collapse import collapse
from .fronts import arcade, shop, turret
from .layout import Box
from .grammar import blank, fitted, grammar
from .mesh import FINE, Kit, earclip, frame
from .pieces import dormer, hanging_sign, masonry_wall, plank_door
from .planting import grow
from .regions import ST
from .rhine import finial
from .rng import R, seed
from .roofs import caps, cover
from .terrain import AT, in_poly
from .walls import arch_door, chimney, curve, edges, gable, rect, stones, storey

MORTAR = (.42, .37, .3)  # between bricks
WALK = 2.3  # depth of an arcade (m)
BASE, GROUND, STOREY, PITCH, ARCH = .35, 2.85, 2.5, math.radians(54), 4.75  # heights (m); the roofs' pitch; the arch house's ground floor
unit = lambda v: np.asarray(v, float) / np.linalg.norm(v)
right = lambda v: np.array([v[1], -v[0]])
CAP = lambda: 'slatecap' if ST.roof == 'slate' else 'cap'
turns = lambda a, b: float(a[0] * b[1] - a[1] * b[0])


# ---------- cells ----------
class Row:
    """Cells between consecutive stations of a building line, the street on its right.

    corners: stations where the line bends, so that one house must turn the corner.
    hosts: the (row, cell) whose back an end (0 or -1) stands against. ends: where a station's back is, if not square to the front.
    arches: cells that stand over a lane. tall: may have three upper storeys. far: how far out it is, 0 to 1, for lower houses there.
    shops, arcade: how likely a cell is to be one, beside 1 or so for plainer ground floors. turrets: whether its open corners may have one."""
    def __init__(s, name, stations, depth, corners=(), hosts={}, ends={}, arches={}, tall=False, far=0., shops=0., arcade=0., turrets=False):
        s.name, s.F, s.depth, s.corners, s.hosts, s.arches, s.tall, s.far, s.shops, s.arcade, s.turrets = name, np.array(stations, float), depth, set(corners), hosts, arches, tall, far, shops, arcade, turrets
        t = [unit(b - a) for a, b in zip(s.F, s.F[1:])]; n = [right(q) for q in t]; s.t = t
        s.m = [n[0]] + [(a + b) / (1 + a @ b) for a, b in zip(n, n[1:])] + [n[-1]]  # outwards, mitred
        s.B = s.F - np.array(s.m) * depth
        for i in range(1, len(t)):  # party walls a little askew
            if i not in s.corners: s.B[i] += t[i] * R.uniform(-.35, .35)
        for i, p in ends.items(): s.B[i] = p
    def quads(s): return [np.array([s.F[i], s.F[i + 1], s.B[i + 1], s.B[i]]) for i in range(len(s.t))]


class Cell:
    def __init__(s, row, i): s.row, s.i = row, i
    def front(s, j=0.): return s.row.F[s.i] + s.row.m[s.i] * j, s.row.F[s.i + 1] + s.row.m[s.i + 1] * j
    def back(s): return s.row.B[s.i], s.row.B[s.i + 1]
    @property
    def t(s): return s.row.t[s.i]
    @property
    def width(s): return float(np.linalg.norm(np.subtract(*s.front())))


def rows():
    """The quarter at the square's south-east: down the Bruecke, along the square, over the
    Ostgasse to the town hall, and round into the Muehlgasse."""
    def edge(lane, y=None, x=None, side=1, off=.5):
        P = lane.P; i = int(np.argmin(abs(P[:, 1] - y) if x is None else abs(P[:, 0] - x))); return P[i] + lane.N[i] * side * (lane.w / 2 + off)
    e = unit((5, 12)); corner = np.array((15.2, 17.7)); at = lambda d: corner + e * d
    square = Row('Square', [at(14.0), at(7.5), at(3.3), corner, (10.1, 17.75), edge(AT.lanes[0], 17.8, side=-1)], 6.8, corners=[3], arches={0: AT.lanes[3]}, tall=True)
    w = square.B[-1] - (0, .02); x = edge(AT.lanes[0], w[1], side=-1)[0]
    bruecke = Row('Bruecke', [(x, w[1]), *(edge(AT.lanes[0], y, side=-1) for y in (5.0, -.4, -5.6))], 6.6, hosts={0: (0, -1)}, ends={0: (x + 6.6, w[1])})
    b = square.B[1] + right(e) * .02
    ost = Row('Ostgasse', [edge(AT.lanes[5], 9.4), edge(AT.lanes[5], 15.2), (30.2, 22.1), b + e * .9], 5.6, corners=[2], hosts={-1: (0, 1)}, ends={-1: b - e * 5.1})
    return [square, bruecke, ost]


# ---------- what stands on them ----------
FLOORS, ROOFWAYS, GROUNDS, COLOURS, JETTIES = (1, 2, 3), ('along', 'gable'), ('stone', 'plaster', 'timber', 'shop', 'arcade'), range(8), (0., .3)
PLACES = ((0, 1), (0, 2), (1, 2), (0, 3), (1, 3), (2, 3))  # which cell of a house of how many
TILES = [dict(floors=f, roof=r, ground=g, colour=c, jetty=j, place=p) for f, r, g, c, j, p in product(FLOORS, ROOFWAYS, GROUNDS, COLOURS, JETTIES, PLACES)]


def choose(rs, rng, T):
    """A tile for every cell. One house doesn't stand on two whose ground differs much: they step down a slope."""
    col = lambda k, vals: np.array([list(vals).index(t[k]) for t in TILES])
    fl, rf, gr, cl, jt = (col(k, v) for k, v in (('floors', FLOORS), ('roof', ROOFWAYS), ('ground', GROUNDS), ('colour', COLOURS), ('jetty', JETTIES))); at, of = np.array([t['place'] for t in TILES]).T
    same = lambda *a: np.logical_and.reduce([q[:, None] == q[None] for q in a]); first, last = at == 0, at == of - 1
    covered = same(gr == 4)  # an arcade runs the length of its row, but for a house over a lane
    joined = same(fl, rf, gr, cl, jt, of) & (at[:, None] + 1 == at[None])
    parted = last[:, None] & first[None] & (cl[:, None] != cl[None]) & (abs(fl[:, None] - fl[None]) <= 1) & ~(same(fl) & (rf[:, None] == 0) & (rf[None] == 0))
    cells = [Cell(r, i) for r in rs for i in range(len(r.t))]; index = {(rs.index(c.row), c.i): k for k, c in enumerate(cells)}
    ground = lambda c, i: float(T.base(*np.mean(Cell(c.row, i).front(), 0))); steps = lambda c, i: abs(ground(c, i) - ground(c, c.i)) > .65
    g = grammar(); hues = np.array([.8, .5, 2, 2, 1.6, .5, 1, .5]) if len(g.colours) == 8 else (np.arange(8) < len(g.colours)) * 1.; weights, links = [], []
    for c in cells:
        n, w = len(c.row.t), np.ones(len(TILES))
        w *= np.array([1., 1.6, .3])[fl] * np.array([g.grounds['stone'], g.grounds['plaster'], g.grounds['timber'], c.row.shops, c.row.arcade])[gr] * np.array([.8, 1.4])[jt] * np.array([0, 1, .8, .25])[of] * np.array([1, 1.3])[rf] * hues[cl]
        w[(rf == 1) & (of > 1)] = 0  # a gable to the street is one cell wide
        if c.width > 7.4: w[rf == 1] = 0
        if c.i == 0: w[~first] = 0
        if c.i == n - 1: w[~last] = 0
        if c.i in c.row.arches: w[(fl != 0) | (rf != 0) | (of != 1) | (gr != 0)] = 0  # the house over the lane
        if {c.i - 1, c.i + 1} & set(c.row.arches): w[fl != 1] = 0
        if not c.row.tall: w[fl == 2] = 0
        elif c.i == n - 1: w[rf == 0] *= .15
        if c.row.far: w *= np.array([1 + 2 * c.row.far, 1, 1])[fl]
        weights.append(w)
        if c.i < n - 1: links.append((index[rs.index(c.row), c.i], index[rs.index(c.row), c.i + 1], joined if c.i + 1 in c.row.corners else parted if steps(c, c.i + 1) else joined | parted))
    links = [(a, b, ok if cells[a].i in cells[a].row.arches or cells[b].i in cells[b].row.arches else ok & covered) for a, b, ok in links]
    for r in rs:  # a row standing against another's back is no taller than it, and another colour
        for e, (k, i) in r.hosts.items(): links.append((index[rs.index(r), e % len(r.t)], index[k, i % len(rs[k].t)], (fl[:, None] <= fl[None]) & (cl[:, None] != cl[None])))
    got = collapse(weights, links, rng); assert got, 'no quarter fits'
    houses = []
    for c, k in zip(cells, got):
        c.tile = TILES[k]
        if c.tile['place'][0] == 0: houses.append([])
        houses[-1].append(c)
    return cells, houses


# ---------- building them ----------
def wall(p, q, z):
    """The frame of a wall from p to q, seen from outside left to right, and its width."""
    u = unit(q - p); return frame((*p, z), (*u, 0), (*right(u), 0)), float(np.linalg.norm(q - p))


def roof(K, ends, ze, rise, half, over=.5, verge=(0., 0.), caps_at=()):
    """A gabled roof between two cross-sections, each a pair of points (the wall top on one side and
    on the other) with the ridge between; they needn't be square to it, so that roofs meet in
    mitres. verge: how far it runs past each end. over: past the walls, or for each side.
    caps_at: hips to cap, as (end, side)."""
    E = [[np.asarray(p, float) for p in e] for e in ends]; over = over if np.ndim(over) else (over, over); slope = rise / half; zr = ze + rise + .16 * math.hypot(1, slope); ph = R.random() * 6
    mids = [(a + b) / 2 for a, b in E]; along = unit(mids[1] - mids[0]); O = mids[0]
    for side in (0, 1):
        xe = half + over[side] * math.cos(math.atan(slope)); xk = .72 * half; x = np.linspace(xe, 0, 60); z = zr - slope * x; z = np.where(x > xk, z + (x - xk) ** 2 * .32, z) if over[side] > .3 else z
        c = np.concatenate([[0], np.cumsum(np.hypot(np.diff(x), np.diff(z)))]); S = c[-1]
        sec = [lambda q, m=m, a=E[i][side]: m + (a - m) * (np.asarray(q)[..., None] / half) for i, m in enumerate(mids)]
        def lines(q): L, Q = sec[0](q), sec[1](q); return L, Q, (L - O) @ along, (Q - O) @ along
        def at(u, q, off=0.):
            L, Q, a, b = lines(q); f = (u - a) / np.maximum(b - a, .05); xy = L + (Q - L) * f[..., None]
            return np.concatenate([xy, (np.interp(q, x[::-1], z[::-1]) + off + .015 * np.sin(u * 1.7 + ph) - .05 * np.sin(np.pi * np.clip(f, 0, 1)))[..., None]], -1)
        fn = lambda u, s: at(np.asarray(u, float) + 0. * s, np.interp(s + 0. * np.asarray(u, float), c, x))
        def ur(s): _, _, a, b = lines(np.interp(s, c, x)); return float(a) - verge[0], float(b) + verge[1]
        cover(K, ST.roof, fn, ur, S - .05); idx = [0, 14, 28, 40, 50, 59]; g = []
        for off in (-.005, -.09):
            for f in np.linspace(0, 1, 14):
                for i in idx: a, b = ur(c[i]); a, b = (a + .02 * (verge[0] > 0), b - .02 * (verge[1] > 0)); g.append(at(np.float64(a + f * (b - a)), x[i], off * math.hypot(1, slope)))
        K.slab('wood', g, 14, len(idx))
        g = []; lo = ze - .03
        for q in (half - .02, half - .14):  # a plate on the wall's head, closing it to the roof's underside
            _, _, a, b = lines(np.float64(q))
            for f in np.linspace(0, 1, 14): p = at(np.float64(a + .01 + f * (b - a - .02)), q, -.05 * math.hypot(1, slope)); g += [(p[0], p[1], lo), p]
        K.slab('timber', g if side else [g[i ^ 1] for i in range(len(g))], 14, 2)
        for e, v in enumerate(verge):  # barge boards, and tails of rafters under the eaves
            if v > .05:
                P = np.array([at(np.float64(ur(c[i])[e]), x[i]) for i in idx]); u = unit(P[0, :2] - P[-1, :2]); n = right(u); n = n if (n @ along > 0) == (e == 1) else -n
                K.path('timber', frame((*P[-1, :2], 0), (*u, 0), (*n, 0)), [((p[:2] - P[-1, :2]) @ u, p[2] - .16) for p in P], .2, -.04, .02, wob=0)
        if over[side] > .3:
            a, b = ur(0.)
            for q in np.arange(a + .4, b - .2, .8):
                p, r = at(np.float64(q), half - .1), at(np.float64(q), xe - .06); u = r[:2] - p[:2]
                if np.linalg.norm(u) > .1: K.path('timber', frame((*p[:2], 0), (*unit(u), 0), (*right(unit(u)), 0)), [(0, p[2] - .22), (float(np.linalg.norm(u)), r[2] - .17)], .12, -.05, .05, wob=0)
        for e, sd in caps_at:
            if sd == side:
                P = [at(np.float64(ur(c[i])[e]), x[i], .03) for i in idx]
                for a, b in zip(P, P[1:]): caps(K, CAP(), a, b, r=.12)
    m0, m1 = (np.array([*(m + along * v), zr - .01]) for m, v in ((mids[0], -verge[0]), (mids[1], verge[1]))); caps(K, CAP(), m0, m1)
    for m, v, s in ((m0, verge[0], 1), (m1, verge[1], -1)):
        if ST.finials and v > .3: finial(K, *(m[:2] + along * .12 * s), zr + .04, .85)
    return zr


def shell(K, k, P, t, z0, z1):
    """Walls k about the corners P (counter-clockwise), from z0 to z1, each as thick as t says (0: none), mitred
    where they meet, with a floor: a storey whose windows are real openings onto a room. Returns each wall's frame and width."""
    P = [np.asarray(p, float) for p in P]; n = len(P); d = [unit(P[(i + 1) % n] - P[i]) for i in range(n)]; out = []; I = []
    for i in range(n):  # the corners inside
        u, v, a, b = d[i - 1], d[i], t[i - 1], t[i]; c = turns(u, v); I.append(P[i] - right(v) * b if abs(c) < .05 else P[i] + (v * a - u * b) / c)
    for i in range(n):
        F, w = wall(P[i], P[(i + 1) % n], z0); out.append((F, w))
        if not t[i] or not FINE[0]: continue
        K.wall(k, F, rect(0, 0, w, z1 - z0), t[i]); m = (I[i] - P[i]) @ d[i], (I[(i + 1) % n] - P[(i + 1) % n]) @ d[i]
        K.walls[id(F)].update(own=F, F=lambda x, y, e, F=F, w=w, m=m, t=t[i]: F(x - e / t * (m[0] if x < 1e-6 else m[1] if x > w - 1e-6 else 0.), y, e))
    if FINE[0]: solid(K, 'wood', I, z0 + .005, z0 + .1)
    else: solid(K, k, P, z0, z1)  # seen from afar, a block
    return out


def parting(K, c, z0, z1, f=.5):
    """A wall along the middle of a cell, which one sees through the windows."""
    (a, b), (p, q) = c.front(-.4), c.back(); u = (b - a) * .07
    if FINE[0]: l, r = a + (p - a) * f + u, b + (q - b) * f - u; n = right(unit(r - l)) * .06; solid(K, 'lime', [l + n, r + n, r - n, l - n], z0 + .1, z1 - .01)


def solid(K, k, P, z0, z1):
    K.prism(k, P, z0, z1, lambda a, b, d: np.array([a, b, d]))


def jetty(K, F, w, j, posts, door=None, brackets=True):
    """Joists, a beam and brackets under a storey standing out by j; F is the frame of its front, posts where its posts stand."""
    for x in np.linspace(.14, w - .14, max(2, int(w / ST.joists))): K.prism('timber', [(x - .09, -.2), (x + .09, -.2), (x + .09, 0), (x - .09, 0)], -j - .3, .02, F)
    K.prism('timber', [(0, -.34), (w, -.34), (w, -.19), (0, -.19)], -j - .1, -j + .06, F)
    u = F(1, 0) - F(0, 0); n = F(0, 0, 1) - F(0, 0)
    for x in sorted({*posts[::1 if ST.every_post or len(posts) < 4 or posts[1] - posts[0] > 1.5 else 2], posts[-1]}) if brackets else ():
        x = min(max(float(x), .14), w - .14)
        if door is None or abs(x - door) > 1.05: K.path('timber', frame(F(x, 0, -j), n, u), curve((-.02, -.85), (j - .04, -.2), -.14), .14, -.085, .085, wob=0)


def above_ground(h, F, w, bays):
    """A storey's bays, without windows where the slope behind would cover them."""
    if h.ground is None: return bays
    E = edges(bays, w); return ''.join('.' if t in 'wb' and float(h.ground(*F((a + b) / 2, 0, .4)[:2])) > F(0, 0)[2] + .6 else t for t, a, b in zip(bays, E, E[1:]))


def foundation(K, h, u, v, rng, skip=False):
    """The stone foot of a wall from u to v, down to the lowest ground; where the slope leaves a storey
    of it standing free, a cellar with its door and small windows."""
    F, w = wall(u, v, h.z - h.deep); H = h.deep + BASE
    if h.ground is None or w < 1.6: stones(K, F, w, H, d=.1, row=.33, ln=(.4, .9)); return
    free = lambda x: h.z - float(h.ground(*F(x, 0, .4)[:2])); n = max(1, round(w / 2.6)); at = [w * (i + .5) / n for i in range(n)]; door = max(at, key=free); door = door if free(door) > 2.15 and not skip else None; holes, wins = [], []
    for x in at:
        if x != door and free(x) > 1.35: wins.append((x - .36, h.deep - .98, x + .36, h.deep - .4)); holes.append((x - .5, h.deep - 1.12, x + .5, h.deep - .25))
    if door is not None: b = h.deep - free(door); holes.append((door - .84, b - .3, door + .84, b + 2.2))
    stones(K, F, w, H, holes, d=.1, row=.33, ln=(.4, .9))
    for r in wins: K.prism('leaded', [(r[0], r[1]), (r[2], r[1]), (r[2], r[3]), (r[0], r[3])], -.02, .015, F); stone_frame(K, F, *r)
    if door is not None: G = frame(F(0, b), F(1, 0) - F(0, 0), F(0, 0, 1) - F(0, 0)); arch_door(K, G, door, 1.2, 2.); K.prism('sand', [(door - .85, -.35), (door + .85, -.35), (door + .85, 0), (door - .85, 0)], 0, .5, G)


def doorsteps(K, h, F, x):
    """More steps to a door whose street lies lower than the house's foot."""
    if h.ground is None: return
    for i in range(7):
        top = -.35 - .17 * (i + 1); d = .62 + .28 * (i + 1)
        if float(h.ground(*F(x, 0, d)[:2])) > F(0, 0)[2] + top + .02: break
        K.prism('sand', [(x - .95, top - .6), (x + .95, top - .6), (x + .95, top + .17), (x - .95, top + .17)], -.05, d, F)


def openings(w, skip=None):
    n = int(round(w / 2.3)); return [(c - .5, .95, c + .5, 2.15) for c in (w * (i + .5) / n for i in range(n)) if skip is None or abs(c - skip) > 1.45]


def passage(K, c, z):
    """The ground floor of a house that stands over a lane: an arch from its front to its back."""
    (a, b), (p, q) = c.front(), c.back(); Fr, w = wall(a, b, z); Bk, wb = wall(q, p, z); lane = c.row.arches[c.i].P; r, hs = 2.3, 1.95
    def crossing(o, e):  # where the lane's middle meets a wall, along it
        u = unit(e - o); s = (lane - o) @ right(u); i = int(np.flatnonzero(np.diff(np.sign(s)) != 0)[0]); f = s[i] / (s[i] - s[i + 1]); return float((lane[i] + f * (lane[i + 1] - lane[i]) - o) @ u)
    cf, cb = (float(np.clip(crossing(o, e), r + .55, L - r - .55)) for o, e, L in ((a, b, w), (q, p, wb)))
    ring = lambda F, m, L: [F(0, -1.6), F(m - r, -1.6)] + [F(m - r * math.cos(t), hs + r * math.sin(t)) for t in np.linspace(0, math.pi, 25)] + [F(m + r, -1.6), F(L, -1.6), F(L, ARCH), F(0, ARCH)]
    flat = np.array([(0, -1.6), (cf - r, -1.6)] + [(cf - r * math.cos(t), hs + r * math.sin(t)) for t in np.linspace(0, math.pi, 25)] + [(cf + r, -1.6), (w, -1.6), (w, ARCH), (0, ARCH)])
    G = lambda x, y: Bk(wb - x, y); cg = wb - cb; K.loft('mortar', [np.array(ring(G, cg, wb)), np.array(ring(Fr, cf, w))], earclip(flat))
    for F, m, L in ((Fr, cf, w), (Bk, cb, wb)):
        stones(K, F, L, ARCH, arch_holes(m, hs, r + .4), row=.34, ln=(.4, .85), b0=-1.2, d=.07); voussoirs(K, F, m, hs, r, 17)
    for p_, q_ in ((b, q), (p, a)):
        F, L = wall(p_, q_, z); stones(K, F, L, ARCH, row=.34, ln=(.4, .85), b0=-1.2, d=.07)
    c.arch = (cf, cb)


class House:
    """One or more cells under one roof."""
    def __init__(s, cells, T):
        s.cells, s.tile, s.n = cells, cells[0].tile, len(cells); s.row = cells[0].row; s.arch = cells[0].i in s.row.arches
        f = [np.mean(c.front(.3), 0) for c in cells]; s.z = float(max(T.base(*p) for p in f)); s.jut = s.tile['jetty'] * s.tile['floors'] if not s.arch else .3
        s.ground = getattr(T, 'ground', None); s.deep = 1.4  # the land as it lies about the house, if it stands on a slope, and how far its foundations go down
        if s.ground:
            at = np.concatenate([np.linspace(p, q, 9) for c in cells for p, q in zip([*c.front(.2), *c.back()[::-1]], [*c.front(.2)[1:], *c.back()[::-1], c.front(.2)[0]])]); s.deep = max(1.4, s.z - float(s.ground(*at.T).min()) + .6)
        s.top = (ARCH if s.arch else BASE + GROUND) + s.tile['floors'] * STOREY; s.eave = s.z + s.top; s.rise = math.tan(PITCH) * s.half
        s.name = f'{s.row.name}{cells[0].i}'; s.turret = None  # or (cell of the house, its end)

    @property
    def along(s): return s.tile['roof'] == 'along'
    @property
    def half(s):
        c = s.cells[0]; return (s.row.depth + s.jut) / 2 if s.along else (np.linalg.norm(np.subtract(*c.front())) + np.linalg.norm(np.subtract(*c.back()))) / 4
    def boxes(s):
        for c in s.cells:
            P = np.array([*c.front(), *c.back()]); u = c.t; v = np.array([-u[1], u[0]]); a, b = P @ u, P @ v; o = u * (a.min() + a.max()) / 2 + v * (b.min() + b.max()) / 2; yield Box(o, u, float(np.ptp(a)) / 2, float(np.ptp(b)) / 2)


def raise_house(h, beside, rng):
    """The house's meshes, in the scene's own place. beside: for its left and right ends, the
    neighbour there or None for an open side."""
    g = grammar(); K = Kit({**ST.alias(), 'timber': str(rng.choice(g.timbers))}); t = h.tile; arc, selling = t['ground'] == 'arcade', t['ground'] == 'shop'; z0 = h.z + BASE; opt = dict(lit=.16, box=.7, under=str(rng.choice([ST.under] * 3 + ['n']))); shut = g.shutters[int(rng.integers(len(g.shutters)))]; h.doors = []
    fronts = [c.width for c in h.cells]; di = int(np.argmax(fronts)); ground_h = ARCH if h.arch else GROUND; zg = h.z if h.arch else z0
    for i, c in enumerate(h.cells):
        ends = [(0, beside[0] if i == 0 else 'house'), (1, beside[1] if i == h.n - 1 else 'house')]
        (a, b), (p, q) = c.front(), c.back(); foot = [a, b, q, p]
        if h.arch: passage(K, c, h.z)
        else:
            solid(K, 'mortar', foot, h.z - h.deep, z0)
            ia, ib = c.front(-WALK) if arc else (a, b)  # an arcade's rooms are set back behind its walk
            timbered = t['ground'] in ('timber', 'shop'); th = .18 if timbered else .35; party = [0. if o == 'house' else th if o is None else .1 for _, o in ends]
            walls = shell(K, 'mortar' if t['ground'] in ('stone', 'arcade') else 'plaster', [ia, ib, q, p], [th, party[1], th, party[0]], z0, z0 + GROUND); parting(K, c, z0, z0 + GROUND)
            sides = [('front', ia, ib, walls[0][0]), ('back', q, p, walls[2][0])] + [('end', *((p, ia, walls[3][0]) if e == 0 else (ib, q, walls[1][0]))) for e, o in ends if o is None]
            if arc:
                solid(K, 'sand', [a, b, ib, ia], z0 - .02, z0 + .02); F, w = wall(a, b, z0); arcade(K, F, w, GROUND)
                for e, o in ends:
                    if o is None: F, w = wall(*((ia, a) if e == 0 else (b, ib)), z0); arcade(K, F, w, GROUND)
                for f in np.linspace(.04, .96, max(3, int(c.width / .8))):
                    o, g = a + (b - a) * f, ia + (ib - ia) * f; K.path('timber', frame((*g, z0 + GROUND), (*unit(o - g), 0), (*c.t, 0)), [(0, -.09), (float(np.linalg.norm(o - g)) - .3, -.09)], .17, -.07, .07, wob=0)
                for kind, u, v in (('foot', a, b),) + tuple(('foot', *((ia, a) if e == 0 else (b, ib))) for e, o in ends if o is None): foundation(K, h, u, v, rng, True)
            for kind, u, v, Fw in sides:
                w = float(np.linalg.norm(v - u))
                if w < .8: continue
                foundation(K, h, u, v, rng, kind == 'front') if not (arc and kind == 'front') else None; F = Fw; door = kind == 'front' and i == di; dx = None
                if selling and kind == 'front':
                    dx = shop(K, F, w, GROUND, rng, door, plank_door)
                    if door: x = .2 if rng.random() < .5 else w - .2; n = right(unit(v - u)); hanging_sign(K, frame(F(x, GROUND + 1.0, h.jut / t['floors']), (*n, 0), (*unit(v - u), 0)))
                elif t['ground'] == 'timber':
                    bays = list(fitted(w, 1, rng)[0]); n = len(bays)
                    if door: k = int(rng.integers(n // 3, n - n // 3)); bays[k] = 'd'; E = edges(bays, w); dx = float(E[k] + E[k + 1]) / 2
                    storey(K, F, w, GROUND, above_ground(h, F, w, ''.join(bays)), dict(opt, box=.4))
                    if door: plank_door(K, F, dx, float(E[k + 1] - E[k]))
                elif w > 1.6:
                    n = max(1, round(w / 2.3))
                    if door: dx = w * (int(rng.integers(0, n)) + .5) / n
                    masonry_wall(K, F, w, GROUND, 'stone' if arc or selling and ST.brick else 'plaster' if selling else t['ground'], [r for r in openings(w, dx) if h.ground is None or float(h.ground(*F((r[0] + r[2]) / 2, 0, .4)[:2])) < z0 + .7], dx, opt, box=kind != 'back' and not arc, shut=shut)
                if dx is not None: doorsteps(K, h, F, dx)
                if door and not arc: h.doors.append((F(dx, 0)[:2], right(unit(v - u)), dx, w))
        front_bays = fitted(c.width, t['floors'], rng); rear_bays = fitted(float(np.linalg.norm(q - p)), t['floors'], rng, .6)
        tower = [e for e, o in ends if (i, e) == h.turret]
        if tower: front_bays = ['.' + s[1:] if tower[0] == 0 else s[:-1] + '.' for s in front_bays]  # no window behind it
        for f in range(t['floors']):
            step = h.jut / t['floors']; j = step * (f + 1); z = zg + ground_h + f * STOREY; (a, b) = c.front(j); party = [0. if o == 'house' else .18 if o is None or z + STOREY > o.eave + .3 else .1 for _, o in ends]
            walls = shell(K, 'plaster', [a, b, q, p], [.18, party[1], .18, party[0]], z, z + STOREY); parting(K, c, z, z + STOREY); F, w = walls[0]
            if j: jetty(K, F, w, step, edges(front_bays[f], w), h.doors[0][2] if f == 0 and i == di and h.doors else None, f > 0 or not (arc or selling)) if not h.arch else [K.prism('timber', [(x - .09, -.2), (x + .09, -.2), (x + .09, 0), (x - .09, 0)], -.7, .02, F) for x in np.linspace(.14, w - .14, int(w / .72))]
            storey(K, F, w, STOREY, front_bays[f], opt); F, w = walls[2]
            if w > .9: storey(K, F, w, STOREY, above_ground(h, F, w, rear_bays[f]), dict(opt, box=.2))
            for e, o in ends:
                if o == 'house': continue
                F, w = walls[3 if e == 0 else 1]
                if o is None: s = above_ground(h, F, w, fitted(w, 1, rng)[0]); storey(K, F, w, STOREY, (s[:-1] + '.' if e == 0 else '.' + s[1:]) if e in tower else s, opt)
                elif z + STOREY > o.eave + .3: storey(K, F, w, STOREY, blank(w), opt)
        zt = zg + ground_h + t['floors'] * STOREY; a, b = c.front(h.jut); solid(K, 'wood', [a + (p - a) * .03, b + (q - b) * .03, q + (b - q) * .03, p + (a - p) * .03], zt + .005, zt + .12)
        for e in tower:
            n = right(c.t); at = (a if e == 0 else b) - n * .3 + c.t * (.3 if e == 0 else -.3); own = np.array([a, b, q, p]); turret(K, at, lambda w: not in_poly(w[:1], w[1:], own)[0], zg + ground_h, t['floors'], STOREY, opt, shell)
        blind = dict(blind=True)
        if h.along:
            reach = [0., 0.]; bends = []
            for e, o in ends:
                if o == 'house':
                    if c.i + e in c.row.corners: bends.append((e, 0 if turns(c.row.t[c.i + e - 1], c.row.t[c.i + e]) > 0 else 1))
                    continue
                F, w = wall(*((p, a) if e == 0 else (b, q)), zt); tri = [(0, 0), (w, 0), (w / 2, h.rise * w / 2 / h.half)]; K.wall('plaster', F, tri, .18) if o is None and FINE[0] else K.prism('plaster', tri, -.3, 0, F); gable(K, F, w, h.rise * w / 2 / h.half, opt if o is None else blind)
                if o is None: reach[e] = .4
                elif o.row is not c.row: reach[e] = max(0., (zt + h.rise - o.eave) / math.tan(PITCH)) if o.along else 0.
                else: reach[e] = .22 if o.eave < zt - .5 else 0.
            solid_roof = [(a, p), (b, q)]
            zr = roof(K, solid_roof, zt, h.rise, h.half, (.5, .45), reach, bends)
            if c.width > 3.4 or h.arch:
                n = 2 if c.width > 6 else 1
                for k in range(n):
                    f = (k + .5) / n; o = a + (b - a) * f; g = p + (q - p) * f; m = (o + g) / 2; w = .74; at = m + (o - m) * w; d = right(c.t); dormer(K, *at, zt + h.rise * (1 - w) + .12, math.atan2(d[0], -d[1]))
        else:
            ov = [.45 if o is None else .3 if o != 'house' and o.eave < zt - 1.2 else .1 for _, o in ends]
            roof(K, [(a, b), (p, q)], zt, h.rise, h.half, ov, (.42, .35)); w = float(np.linalg.norm(b - a)); F, w = wall(a, b, zt); wb = float(np.linalg.norm(q - p))
            Fb = wall(q, p, zt)[0]
            if FINE[0]:
                for G, L in ((F, w), (Fb, wb)): K.wall('plaster', G, [(0, 0), (L, 0), (L / 2, h.rise)], .18)
            else: top = np.array([[*a, zt], [*b, zt], [*((a + b) / 2), zt + h.rise]]); rear = np.array([[*p, zt], [*q, zt], [*((p + q) / 2), zt + h.rise]]); K.loft('plaster', [rear, top], np.array([[0, 1, 2]]))
            gable(K, F, w, h.rise, opt); gable(K, Fb, wb, h.rise, dict(opt, box=0)); zr = zt + h.rise + .27
        if i == di and not h.arch:
            f = float(rng.uniform(.3, .7)); m = ((a + p) / 2) * (1 - f) + ((b + q) / 2) * f if h.along else ((a + b) / 2) * .4 + ((p + q) / 2) * .6
            off = (right(c.t) if h.along else c.t) * -.9; at = m + off; th = math.atan2(c.t[1], c.t[0]); M = np.eye(4); M[:2, :2] = [[math.cos(th), -math.sin(th)], [math.sin(th), math.cos(th)]]; M[:2, 3] = at; K.M = M
            chimney(K, 0, 0, zr - .9 * math.tan(PITCH) - 1., zr + .75); K.M = np.eye(4)
    K.finish(); return grow(K)


def raised(job):
    """A house built fine and then plain for afar, from the same random numbers, and its doors."""
    i, h, sd, levels = job; out = []
    for fine in levels:
        FINE[0] = fine; seed(301 + i); out.append(raise_house(h, h.beside, np.random.default_rng((sd, i))).b)
    FINE[0] = True; return out, h.doors


def raise_all(houses, sd, afar=False):
    """Each house's Kits, fine and, with afar, plain, several built at once."""
    jobs = [(i, h, sd, (True, False) if afar else (True,)) for i, h in enumerate(houses)]
    with get_context('fork').Pool(min(4, cpu_count())) as pool:
        for h, (b, doors) in zip(houses, pool.imap(raised, jobs)):
            h.doors = doors; kits = []
            for q in b: K = Kit(); K.b = q; kits.append(K)
            yield kits


def plan(T, sd=2, rs=None):
    """Choose the houses, not yet built, of these rows; by default the quarter's."""
    seed(sd); rng = np.random.default_rng(sd); rs = rs or rows(); cells, chosen = choose(rs, rng, T); houses = [House(c, T) for c in chosen]
    of = {id(c): h for h in houses for c in h.cells}; get = lambda r, i: of[next(id(c) for c in cells if c.row is r and c.i == i % len(r.t))]
    for h in houses:
        r = h.row; i, j = h.cells[0].i, h.cells[-1].i; host = lambda e: get(rs[r.hosts[e][0]], r.hosts[e][1]) if e in r.hosts else None
        h.beside = [get(r, i - 1) if i else host(0), get(r, j + 1) if j < len(r.t) - 1 else host(-1)]
    stood = []; pick = np.random.default_rng((sd, 7))
    for h in sorted(houses, key=lambda h: (-h.tile['floors'], h.row.far)):  # the tallest corners first, well apart
        for e in (0, 1):
            c = h.cells[-e]; at = c.front()[e]
            if h.row.turrets and not h.arch and h.beside[e] is None and h.turret is None and all(np.linalg.norm(at - q) > 24 for q in stood) and pick.random() < .8: h.turret = ((h.n - 1) * e, e); stood.append(at)
    return houses


def tints(houses):
    """Each house's walls, by its tile, and roof tiles unlike its neighbour's."""
    last = None; hues = grammar().colours
    for h in houses:
        last = R.choice([c for c in ST.roofs if c != last]); c = hues[h.tile['colour']]
        yield h, dict(plaster=MORTAR if ST.brick else c, brickwork=c, **dict.fromkeys(('tile', 'cap', 'pantile', 'slate', 'slatecap'), last))
