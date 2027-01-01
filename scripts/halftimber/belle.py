"""Belle epoque: grand hotel, apartment house with a bow window, Liberty villa with a turret.

A building is a ground plan (any counter-clockwise polygon) with a stack of floors; ornament hangs on the bays.
"""
import math
import numpy as np
from .buildings import arch_holes, ball
from .lakes import CORNICE, STRING, arc, balcony, balustrade, coppi, deck, hipped, lathe, moulding, opening, portone, railing, rustic
from .mesh import Kit, earclip, frame, inset
from .roofs import caps, tiles
from .walls import rect, stones, window

pi = math.pi
flat = lambda z: (lambda a, b, d=0: np.array([a, b, z + d]))


# ---------- ornament ----------
def garland(K, F, x0, x1, z, sag=.28, r=.05, drop=.3, d=.05):
    """Festoon of fruit between two rosettes, with hanging ends."""
    n = max(6, int((x1 - x0) / (r * 1.7)))
    for i in range(n + 1): t = i / n; q = r * (.6 + .75 * math.sin(pi * t)); ball(K, 'stucco', F(x0 + (x1 - x0) * t, z - sag * math.sin(pi * t), d), q, n=8, m=5)
    for x in (x0, x1):
        K.prism('stucco', arc(x, z, r * 1.5, 0, 2 * pi, 13)[:-1], -.02, d + .03, F)
        for i in range(1, int(drop / (r * 1.6)) + 1): ball(K, 'stucco', F(x, z - i * r * 1.6, d - .01), r * (1 - .1 * i), n=8, m=5)


def scroll(K, F, x, z, r, s=1, turns=1.4, start=0., w=.05, d=.07):
    P = [(x + s * q * math.cos(t), z + q * math.sin(t)) for t in np.linspace(start, start + turns * 2 * pi, 26) for q in [r * (1 - .8 * (t - start) / (turns * 2 * pi))]]; K.path('stucco', F, P, w, -.02, d, wob=0); ball(K, 'stucco', F(x, z, d * .8), r * .24, n=8, m=5)


def cartouche(K, F, x, z, s=.5):
    """Oval shield in a scrolled frame with garlands."""
    E = lambda k, n=25: [(x + s * .62 * k * math.cos(t), z + s * k * math.sin(t)) for t in np.linspace(0, 2 * pi, n)]
    K.prism('stucco', E(1.12)[:-1], -.03, .06, F); K.path('stucco', F, E(1.05), s * .16, -.02, .12, wob=0); K.prism('stucco', E(.72)[:-1], .05, .1, F)
    for q in (-1, 1): scroll(K, F, x + q * s * .72, z + s * .82, s * .3, q, start=-pi / 2, w=s * .13, d=.12); scroll(K, F, x + q * s * .62, z - s * .85, s * .26, q, start=pi / 2, turns=-1.3, w=s * .12, d=.11); garland(K, F, *sorted((x + q * s * .85, x + q * s * 2.1)), z + s * .55, s * .45, s * .1, s * .6, .06)


def urn(K, c, s=1.):
    lathe(K, 'turned', c, [(r * s, z * s) for r, z in ((.2, 0), (.2, .08), (.1, .12), (.07, .2), (.12, .26), (.25, .42), (.29, .6), (.27, .72), (.31, .78), (.31, .82), (.2, .86), (.08, .98), (.09, 1.06), (.02, 1.16))], 16)


def pilaster(K, F, x, z0, z1, w=.62):
    """Giant pilaster with a scrolled capital."""
    P = lambda a, b, c, e, d: K.prism('stucco', rect(x + a, b, x + c, e), -.03, d, F); h = w / 2; P(-h - .06, z0, h + .06, z0 + .34, .13); P(-h - .03, z0 + .34, h + .03, z0 + .44, .11); P(-h, z0 + .44, h, z1 - .62, .08); P(-h + .1, z0 + .75, h - .1, z1 - .95, .1); P(-h - .02, z1 - .66, h + .02, z1 - .6, .1)
    for i in range(5): ball(K, 'stucco', F(x - h + w * (i + .5) / 5, z1 - .47, .07), w * .11, n=8, m=5)
    for q in (-1, 1): scroll(K, F, x + q * (h - .06), z1 - .25, .15, q, start=pi / 2, turns=-1.5, w=.05, d=.16)
    P(-h - .1, z1 - .1, h + .1, z1, .2)


def awning(K, F, a, c, z, drop=.75, out=.85):
    """Striped canvas on iron arms."""
    n = max(3, int(round((c - a) / .17))) | 1; w = (c - a) / n
    for i in range(n):
        m = 'awning' if i % 2 == 0 else 'linen'; l, r = a + w * i, a + w * (i + 1); A, B, C, D = F(l, z - drop, out), F(r, z - drop, out), F(r, z, .07), F(l, z, .07); deck(K, A, B, C, D, np.array([0, 0, 1.]), .012, m)
        K.prism(m, [(l, z - drop), (r, z - drop), (r, z - drop - .17), ((l + r) / 2, z - drop - .23), (l, z - drop - .17)], out - .006, out + .006, F)
    n_ = F(0, 0, 1) - F(0, 0, 0); u = F(1, 0, 0) - F(0, 0, 0)
    for x in (a + .02, c - .02): K.path('iron', frame(F(x, 0, 0), n_, u), [(.04, z - drop - .02), (out, z - drop - .02)], .022, -.011, .011, wob=0)


def marquise(K, F, x, z, w=6., dep=3.):
    """Entrance canopy of iron and glass."""
    n_ = F(0, 0, 1) - F(0, 0, 0); u = F(1, 0, 0) - F(0, 0, 0); n = 8; up = .35; S = lambda a, e: F(x + a, z + up * e / dep, e)
    for i in range(n + 1): a = -w / 2 + w * i / n; K.path('iron', frame(F(x + a, z, 0), n_, u), [(0, 0), (dep, up)], .07, -.02, .02, wob=0)
    for j in range(4):
        e = dep * (j + 1) / 4; K.path('iron', frame(F(x, z + up * e / dep, e), u, n_), [(-w / 2 - .03, 0), (w / 2 + .03, 0)], .06 if j < 3 else .16, -.02, .02, wob=0)
        for i in range(n): a, b = -w / 2 + w * i / n, -w / 2 + w * (i + 1) / n; K.add('glass', [S(a + .02, e - dep / 4), S(b - .02, e - dep / 4), S(b - .02, e), S(a + .02, e)], [0, 1, 2, 3], [4])
    G = frame(F(x, z + up, dep + .02), u, n_)
    for i in range(int(w / .4)): a = -w / 2 + .4 * (i + .5); K.path('iron', G, arc(a, -.08, .15, pi, 2 * pi, 9), .025, -.01, .01, wob=0); K.path('gold', G, arc(a, .13, .07, 0, 2 * pi, 9), .02, -.01, .012, wob=0)
    for a in (-w / 2, w / 2):
        K.path('iron', frame(F(x + a, z, 0), n_, u), [(.02, 1.9), (dep * .8, up * .8)], .035, -.015, .015, wob=0); H = frame(F(x + a, z, 0), n_, u); K.path('iron', H, [(.03, -1.2), (.12, -.7), (.42, -.28), (1.1, .06)], .045, -.02, .02, wob=0); K.path('iron', H, [(.3 + q * math.cos(t), -.12 + q * math.sin(t)) for t in np.linspace(0, 9, 22) for q in [.17 * (1 - t / 11)]], .025, -.012, .012, wob=0)


GLYPH = dict(G=[[(.9, .8), (.65, 1), (.3, 1), (.05, .7), (.05, .3), (.3, 0), (.7, 0), (.92, .2), (.92, .48), (.55, .48)]], R=[[(.1, 0), (.1, 1), (.6, 1), (.85, .85), (.85, .65), (.6, .5), (.1, .5)], [(.45, .5), (.9, 0)]], A=[[(0, 0), (.5, 1), (1, 0)], [(.2, .35), (.8, .35)]], N=[[(.1, 0), (.1, 1), (.9, 0), (.9, 1)]], D=[[(.1, 0), (.1, 1), (.55, 1), (.9, .7), (.9, .3), (.55, 0), (.1, 0)]], H=[[(.1, 0), (.1, 1)], [(.9, 0), (.9, 1)], [(.1, .5), (.9, .5)]], O=[[(.5, 1), (.12, .78), (.02, .5), (.12, .22), (.5, 0), (.88, .22), (.98, .5), (.88, .78), (.5, 1)]], T=[[(0, 1), (1, 1)], [(.5, 1), (.5, 0)]], E=[[(.85, 1), (.1, 1), (.1, 0), (.85, 0)], [(.1, .52), (.7, .52)]], L=[[(.1, 1), (.1, 0), (.8, 0)]])


def sign(K, F, x, z, text, h=.6, mat='gold'):
    w = h * .72; s = h * 1.02; x0 = x - (len(text) - 1) * s / 2 - w / 2
    for i, c in enumerate(text):
        for P in GLYPH.get(c, ()):
            for a, b in zip(P, P[1:]): K.path(mat, F, [(x0 + i * s + a[0] * w, z + a[1] * h), (x0 + i * s + b[0] * w, z + b[1] * h)], h * .13, .02, .1, wob=0)


# ---------- body ----------
def edges(plan):
    P = np.array(plan, float); m = len(P); out = []
    for i in range(m): p, q, o = P[i], P[(i + 1) % m], P[i - 1]; L = np.linalg.norm(q - p); u = (q - p) / L; v = (p - o) / np.linalg.norm(p - o); out.append((p, u, L, float(v[0] * u[1] - v[1] * u[0])))
    return out


face = lambda p, u, z: frame((*p, z), (*u, 0), (u[1], -u[0], 0))


def shell(K, plan, z, floors, bays, t=.5, string=True):
    """Walls, floors and bays of a stack of storeys. bays: number or positions per edge. Returns the height reached."""
    for k, f in enumerate(floors):
        h = f['h']; K.prism('wood', inset(np.array(plan, float), t + .01), 0, .13, flat(z))
        for i, (p, u, L, turn) in enumerate(edges(plan)):
            F = face(p, u, z); K.wall('plaster', F, rect(t if turn > .9 else 0, 0, L, h), t); b = bays[i]; X = [L * (j + .5) / b for j in range(b)] if isinstance(b, int) else list(b); holes = []; room = (L / b if isinstance(b, int) and b else 3.); kind = f['kind']; plain = i in f.get('plain', ())
            for j, x in enumerate(X):
                if kind == 'arch':
                    w = 1.75 if (i, j) != f.get('door') else 2.3; hh = min(3.35 if (i, j) != f.get('door') else 3.8, h - .75); w = min(w, room - .9); portone(K, F, x, w, hh, glazed=True); holes += [(p_, 0 if q < 0 else q, r, s) for p_, q, r, s in arch_holes(x, hh - w / 2, w / 2 + .2, .22)]
                    if not plain: K.prism('stucco', [(x - .13, hh - .06), (x + .13, hh - .06), (x + .19, hh + .42), (x - .19, hh + .42)], -.02, .16, F)
                else:
                    w = min(f.get('w', 1.2), room - .74); french = kind == 'noble'; z0, z1 = (.14, min(2.75, h - 1.15)) if french else (.8, .8 + min(f.get('wh', 1.95), h - 1.5)); hood = f.get('hood', 'frame'); hood = hood[j % len(hood)] if isinstance(hood, (list, tuple)) else hood
                    opening(K, F, x, z0, w, z1 - z0, 'plain' if plain or room < 2. else hood, f.get('shut', False))
                    if not plain and room > 2.:
                        if f.get('swag') and h - z1 > .95: garland(K, F, x - .42, x + .42, h - .3, .2, .045, .2)
                        if f.get('shield') and hood == 'frame': cartouche(K, F, x, z1 + .42, .24)
                        if f.get('awning') and (i + j) % 7: awning(K, F, x - w / 2 - .08, x + w / 2 + .08, z1 - .02)
                        if f.get('balcony') == 'each' or f.get('balcony') == 'alt' and j % 2 == len(X) // 2 % 2: balcony(K, F, x - .95, x + .95, .1, .8)
                        elif french and f.get('balcony') != 'long' and (i, j) != f.get('entry'): K.prism('granite', rect(x - w / 2 - .1, 0, x + w / 2 + .1, .12), -.2, .2, F); railing(K, F, x - w / 2, x + w / 2, .12, .15, .95, .02)
            if X and f.get('balcony') == 'long' and not plain and room > 2.: balcony(K, F, max(.15, X[0] - 1.05), min(L - .15, X[-1] + 1.05), .1, 1.15)
            if kind == 'arch' and L > 1: rustic(K, F, L, h - .28, holes)
        z += h
        if string: moulding(K, 'stucco', plan, z - .2, STRING if k else [(-.03, 0), (.08, 0), (.1, .07), (.1, .16), (.2, .22), (.2, .29), (-.03, .32)])
    return z


def crown(K, plan, z, s=1., tiles_=False):
    """Main cornice: frieze, dentils, scrolled brackets. z is the top of the wall."""
    moulding(K, 'stucco', plan, z - .95 * s, [(-.03, 0), (.05, 0), (.07, .05), (.07, .1), (-.03, .11)]); moulding(K, 'stucco', plan, z - .3 * s, [(o * s, h * s) for o, h in ((-.05, 0), (.12, 0), (.14, .06), (.6, .08), (.6, .2), (.68, .27), (.72, .36), (-.05, .4))])
    for p, u, L, turn in edges(plan):
        F = face(p, u, z); n = int(L / .17)
        if L < .8: continue
        for i in range(n): x = L * (i + .5) / n; K.prism('stucco', rect(x - .045, -.42 * s, x + .045, -.3 * s), -.02, .12, F)
        m = max(1, int(L / .95))
        for i in range(m): x = L * (i + .5) / m; K.prism('stucco', [(.02, -.8 * s), (.1, -.8 * s), (.17, -.7 * s), (.16, -.55 * s), (.24, -.43 * s), (.46 * s, -.36 * s), (.5 * s, -.3 * s), (.02, -.3 * s)], x - .08, x + .08, lambda o, h, d: F(d, h, o))
        if tiles_:
            for i in range(int(L / .3)):
                x = (L - int(L / .3) * .3) / 2 + .3 * i
                if any(abs(x + .15 - L * (q + .5) / m) < .2 for q in range(m)): continue
                K.prism('majolica', rect(x + .01, -.79 * s, x + .29, -.47 * s), -.01, .015, F)


def mansard(K, plan, z, prof, mat='slate', w=.24, ex=.15, cresting=False, lay=None, base='zinc'):
    """Roof over any plan: prof lists (inset, height). Straight for a mansard, curved for a dome. Returns the top."""
    P = np.array(plan, float); D = inset(P, 1.) - P; O, H = np.array(prof, float).T; c = np.concatenate([[0], np.cumsum(np.hypot(np.diff(O), np.diff(H)))]); S = c[-1]; m = len(P); o = lambda s: np.interp(s, c, O); h = lambda s: np.interp(s, c, H)
    for i, (p, u, L, _) in enumerate(edges(plan)):
        a, b = D[i] @ u, D[(i + 1) % m] @ u; nn = np.array([-u[1], u[0]])
        if L < .5: continue
        (lay or (lambda *q: tiles(*q, w=w, ex=ex, ln=ex * 2.1, flat=True)))(K, mat, lambda x, s: np.column_stack([p + np.multiply.outer(x, u) + np.multiply.outer(o(s), nn), z + h(s)]), lambda s: (a * o(s), L + b * o(s)), S - .05)
    ring = lambda k, e: np.column_stack([P + D * (O[k] + e), np.full(m, z + H[k] - e)]); R_ = [np.column_stack([P + D * .03, np.full(m, z - .3)])] + [ring(k, .03) for k in range(len(O))]; K.loft(base, R_, earclip(R_[0][:, :2]))
    for i in range(m):
        if edges(plan)[i][3] > .3:
            for k in range(len(O) - 1): caps(K, 'zinc', (*(P[i] + D[i] * O[k]), z + H[k] + .02), (*(P[i] + D[i] * O[k + 1]), z + H[k + 1] + .02), r=.075)
    top = P + D * O[-1]; zt = z + H[-1]
    if cresting:
        moulding(K, 'zinc', top, zt - .06, [(-.05, 0), (.1, 0), (.14, .08), (.1, .18), (-.05, .2)])
        for p, u, L, _ in edges(top):
            F = face(p, u, zt + .12); n = int(L / .32)
            if n: K.path('iron', F, [(0, .05), (L, .05)], .03, -.04, -.01, wob=0)
            for i in range(n): x = L * (i + .5) / n; K.path('iron', F, arc(x, .08, .13, 0, pi, 9), .02, -.035, -.015, wob=0); K.path('iron', F, [(x, .06), (x, .42)], .022, -.036, -.014, wob=0)
    return zt


def lucarne(K, F, x, z, w=1.05, h=1.75, d=-.1, dep=2.):
    """Dormer with a round-headed window, scrolls and a curved zinc roof."""
    q = .24; W = w + 2 * q; r = W / 2; O = F(0, 0, 0); u, n = F(1, 0, 0) - O, F(0, 0, 1) - O; G = frame(F(x - W / 2, z, d), u, n); K.wall('stucco', G, rect(0, 0, W, h + .3), .16); window(K, G, q, .28, q + w, .28 + h - .25, deep=False, rows=3)
    hs = h + .3; A = arc(r, hs, r + .08, 0, pi, 15, .55); K.prism('stucco', [(0, hs), (W, hs)] + arc(r, hs, r, 0, pi, 15, .47)[1:-1], -.16, .02, G); K.prism('zinc', A + arc(r, hs, r - .03, pi, 0, 15, .45), -dep, .14, G); K.path('stucco', G, arc(r, hs, r + .02, 0, pi, 15, .49), .12, -.02, .11, wob=0)
    for a, b in ((0, .1), (W - .1, W)): K.prism('zinc', rect(a, 0, b, hs + .02), -dep, -.15, G)
    K.prism('dark', rect(.1, 0, W - .1, hs), -.75, -.7, G); K.prism('stucco', rect(-.1, .06, W + .1, .22), -.1, .12, G)
    for s, a in ((-1, -.1), (1, W + .1)): scroll(K, G, a, .42, .17, s, start=-pi / 2, w=.06, d=.06)
    cartouche(K, G, r, hs + .2, .13)


def lantern(K, c, s=1., flag=True):
    x, y, z = c; lathe(K, 'zinc', c, [(r * s, h * s) for r, h in ((.55, 0), (.55, .12), (.42, .18), (.4, .75), (.52, .82), (.52, .9), (.3, 1.15), (.12, 1.45), (.08, 1.6))], 16); ball(K, 'gold', (x, y, z + 1.72 * s), .15 * s); K.path('iron', frame((x, y, z), (1, 0, 0), (0, -1, 0)), [(0, 1.7 * s), (0, (4.2 if flag else 2.8) * s)], .05, -.025, .025, wob=0)
    if flag:
        t = np.linspace(0, 1, 9); cloth = lambda m, a0, a1, b0, b1, e: K.slab(m, [(x + (.03 + a) * s, y + (.12 * math.sin(a * 7) * a - q) * s, z + (4.1 - b - .1 * a) * s) for q in (e, -e) for a in a0 + (a1 - a0) * t for b in (b0, b1)], 9, 2); cloth('clothred', 0, 1, 0, 1, .004); cloth('linen', .2, .8, .4, .6, .009); cloth('linen', .4, .6, .2, .8, .01)


def dome(a, h, n=9, neck=.42, bell=0.):
    """Profile over a half width a: round shoulders, or a bell with bell > 0."""
    t = np.linspace(0, 1, n); o = (a - neck) * (1 - np.cos(t * pi / 2)) ** (1 - .0 * bell); q = np.sin(t * pi / 2) * h; P = [(0, 0)] + [(float(x), float(y)) for x, y in zip(o, q)][1:]
    return P if not bell else [((a - neck) * float(s + bell * math.sin(2 * pi * s) * .5), h * float(s)) for s in t]


# ---------- buildings ----------
def grand_hotel():
    """Forty metres of front: centre block with a dome, two corner pavilions, terrace, mansard roof."""
    K = Kit(); base = 1.05; D = 15.5; plan = [(-20, -.9), (-13, -.9), (-13, 0), (-5.5, 0), (-5.5, -1.6), (5.5, -1.6), (5.5, 0), (13, 0), (13, -.9), (20, -.9), (20, D), (-20, D)]; bays = [2, 0, 3, 0, 3, 0, 3, 0, 2, 5, 12, 5]; back = (10,)
    K.prism('granite', inset(np.array(plan, float), -.12), -1., base, flat(0)); f = dict
    fl = [f(kind='arch', h=4.9, door=(4, 1), plain=back), f(kind='noble', h=4.5, hood=('segment', 'triangle', 'segment'), balcony='long', plain=back), f(kind='std', h=3.9, hood='frame', shield=True, balcony='alt', awning=True, plain=back), f(kind='std', h=3.7, hood='hood', awning=True, plain=back), f(kind='std', h=3.3, wh=1.45, hood='frame', w=1.05, plain=back)]
    z = shell(K, plan, base, fl, bays); g = base + fl[0]['h']
    for y in (5.2, 9.6): K.box('lime', (-19.4, y, base), (19.4, y + .15, z))
    for x in np.arange(-17, 18, 3.4): K.box('lime', (x, .6, base), (x + .12, 5.2, z)); K.box('lime', (x, 9.7, base), (x + .12, D - .55, z))
    E = edges(plan)
    for i in (0, 4, 8, 9, 11):
        p, u, L, _ = E[i]; F = face(p, u, 0)
        for x in (.42, L - .42): pilaster(K, F, x, g + .15, z - fl[4]['h'] - .22)
    p, u, L, _ = E[4]; F = face(p, u, 0)
    for x in (L / 3, 2 * L / 3): pilaster(K, F, x, g + .15, z - fl[4]['h'] - .22, .5)
    crown(K, plan, z, 1.1); zz = z + .12
    prof = [(-.3, 0), (.25, .55), (.75, 1.7), (1.15, 3.1)]; zt = mansard(K, plan, zz, prof, cresting=True)
    for i, X in ((2, (1.25, 3.75, 6.25)), (6, (1.25, 3.75, 6.25)), (9, (9.6, 12.6, 15.0)), (11, (1.6, 4.4, 7.2)), (10, tuple(np.arange(3.3, 38, 3.35)))):
        for x in X: lucarne(K, face(E[i][0], E[i][1], zz), x, .35)
    for x0 in (-20, 13):  # corner pavilions
        q = [(x0 + .15, -.75), (x0 + 6.85, -.75), (x0 + 6.85, 5.95), (x0 + .15, 5.95)]; za = shell(K, q, zz - .1, [f(kind='std', h=2.7, wh=1.15, w=1.0, hood='frame')], [2, 0 if x0 < 0 else 0, 0, 0], .3, False); crown(K, q, za, .7); top = mansard(K, q, za + .1, dome(3.35, 4.6), w=.2, ex=.14); lantern(K, (x0 + 3.5, 2.6, top - .1), 1.)
        for x, y in q[:2] : urn(K, (x, y - .1, za + .2), .9)
    # centre: attic with the name, dome
    q = [(-5.35, -1.45), (5.35, -1.45), (5.35, 7.5), (-5.35, 7.5)]; h = 2.9; F = frame((-5.35, -1.45, zz - .1), (1, 0, 0), (0, -1, 0))
    K.box('plaster', (*q[0], zz - .3), (*q[2], zz + h)); crown(K, q, zz + h, .85); sign(K, F, 5.35, 1.15, 'GRAND HOTEL', .72); K.path('stucco', F, [(.9, .85), (9.8, .85)], .08, -.02, .07, wob=0)
    r = 3.6; za = zz + h + .1; G = frame((0, -1.45, za), (1, 0, 0), (0, -1, 0)); R_ = 4.6; t = math.asin(r / R_); A = arc(0, 2.0 - R_, R_, pi / 2 - t, pi / 2 + t, 23); K.prism('stucco', [(-r, 0), (r, 0)] + A, -.7, .1, G); K.path('stucco', G, A, .24, -.75, .38, wob=0); cartouche(K, lambda a, b, d=0: G(a, b, d + .1), 0, .92, .62)
    for s in (-1, 1): urn(K, (s * 4.7, -1.5, za + .05), 1.25)
    top = mansard(K, q, za, dome(4.47, 6.4, 11, .6), w=.22, ex=.15); lantern(K, (0, 3.0, top - .1), 1.5)
    for x, y in ((-9.5, 9.), (9.5, 9.), (-16, 10.5), (16, 10.5)): K.box('stucco', (x - .9, y - .4, zt - .3), (x + .9, y + .4, zt + 1.5)); K.box('granite', (x - 1., y - .5, zt + 1.5), (x + 1., y + .5, zt + 1.62)); [lathe(K, 'coppo', (x + o, y, zt + 1.6), [(.13, 0), (.13, .4), (.16, .45), (.16, .52)], 12) for o in (-.55, 0, .55)]
    # terrace and entrance
    y = -6.6; K.box('granite', (-20, y, -1.), (20, -.8, base - .06)); stones(K, lambda a, b, d=0: np.array([-20 + a, y + b, base - .05 + d]), 40, -y - .85, row=.7, k='paving', ln=(.7, 1.4), d=.0)
    for s in (-1, 1): balustrade(K, (s * 3.4, y + .15), (s * 19.85, y + .15), base - .03); balustrade(K, (s * 19.85, y + .15), (s * 19.85, -1.1), base - .03, posts=False); [urn(K, (s * a, y + .15, base + .9), .8) for a in (3.4, 11.6, 19.85)]
    for i in range(6): K.box('granite', (-3.1 - .14 * i, y - .34 * (i + 1), -1.), (3.1 + .14 * i, y - .34 * i + .01, (base - .05) * (6 - i) / 7))
    marquise(K, face(E[4][0], E[4][1], base), 5.5, 4.25, 7.6, 3.1)
    K.size = (40., D); K.eaves = False; K.jut = 9; K.zr = top + 6; K.finish(); return K


def bow_house():
    """Apartment house: shops below, a three-sided bow through two floors, tiled frieze, mansard."""
    K = Kit(); W, D = 15., 12.5; a = W / 2; plan = [(-a, 0), (a, 0), (a, D), (-a, D)]; bow = [(-a, 0), (-2.6, 0), (-1.65, -1.15), (1.65, -1.15), (2.6, 0), (a, 0), (a, D), (-a, D)]; f = dict; K.prism('granite', inset(np.array(plan), -.08), -1., .16, flat(0))
    z = shell(K, plan, .16, [f(kind='arch', h=4.5, door=(0, 2), plain=(2,))], [5, 3, 4, 3]); g = z
    z = shell(K, bow, z, [f(kind='noble', h=4.0, hood='segment', balcony='each', swag=True, plain=(6,)), f(kind='std', h=3.7, hood='frame', shield=True, balcony='each', plain=(6,))], [[1.55, 3.75], 1, 2, 1, [1.15, 3.35], 3, 4, 3])
    for k in range(4): e = .24 * k; K.prism('stucco', inset(np.array([(-2.6, .1), (-1.65, -1.15), (1.65, -1.15), (2.6, .1)]), e + .02), -.2 * (k + 1), -.2 * k, flat(g + .0))
    F0 = frame((0, -1.0, g - .9), (1, 0, 0), (0, -1, 0)); K.prism('granite', [(-2.6, 0), (-1.65, -1.27), (1.65, -1.27), (2.6, 0)], 0, .1, flat(z)); zb = z + .1
    for p, q in (((-2.45, -.1), (-1.6, -1.13)), ((-1.6, -1.13), (1.6, -1.13)), ((1.6, -1.13), (2.45, -.1))): balustrade(K, p, q, zb, .9)
    z = shell(K, plan, z, [f(kind='noble', h=3.7, hood='hood', plain=(2,))], [5, 3, 4, 3]); crown(K, plan, z, 1.05, True)
    for y in (4.6, 8.): K.box('lime', (-a + .5, y, .3), (a - .5, y + .13, z))
    for x in (-4.4, 0, 4.4): K.box('lime', (x, .5, 4.7), (x + .12, 4.6, z)) if x else K.box('lime', (x, .5, 8.7), (x + .12, 4.6, z))
    F = face((-a, 0), np.array([1., 0]), 0); [pilaster(K, F, x, g + .15, z - 1.05) for x in (.4, W - .4)]; zz = z + .12; zt = mansard(K, plan, zz, [(-.3, 0), (.2, .5), (.65, 1.6), (1., 2.9)], cresting=True)
    for i, X in ((0, (2., 5.2, W - 5.2, W - 2.)), (1, (3.2, 6.2, 9.2)), (3, (3.2, 6.2, 9.2)), (2, (2.5, 6., 9., 12.5))): p, u, L, _ = edges(plan)[i]; [lucarne(K, face(p, u, zz), x, .3) for x in X]
    q = [(-1.7, -.25), (1.7, -.25), (1.7, 3.1), (-1.7, 3.1)]; G = frame((-1.7, -.25, zz), (1, 0, 0), (0, -1, 0)); zc = shell(K, q, zz, [f(kind='std', h=3.0, w=1.3, wh=1.5, hood='frame')], [1, 0, 0, 0], .3, False); crown(K, q, zc, .6); top = mansard(K, q, zc + .08, dome(1.7, 3.0, 9, .3), w=.17, ex=.12); lantern(K, (0, 1.42, top - .1), .7, False)
    for x in (-a * .55, a * .55): K.box('stucco', (x - .7, 7.6, zt - .3), (x + .7, 8.3, zt + 1.4)); K.box('granite', (x - .78, 7.52, zt + 1.4), (x + .78, 8.38, zt + 1.5))
    K.size = (W, D); K.eaves = False; K.jut = 1.5; K.zr = top; K.finish(); return K


def liberty_villa():
    """Liberty villa: octagonal corner turret under a glazed-tile bell roof, omega window, floral frieze, deep eaves."""
    K = Kit({'frame': 'serramento'}); W, D = 12.5, 11.; a = W / 2; base = 1.2; plan = [(-a, 0), (a, 0), (a, D), (-a, D)]; f = dict; K.prism('gneiss', inset(np.array(plan), -.1), -1., base - .1, flat(0)); moulding(K, 'granite', plan, base - .14, [(-.02, 0), (.16, 0), (.16, .07), (.1, .14), (-.02, .15)])
    z = shell(K, plan, base, [f(kind='noble', h=4.2, hood='hood', balcony='none', entry=(0, 0), shut=True, swag=True, plain=(2,))], [[10.6], 3, 3, [3.2, 7.4]]); p, u, L, _ = edges(plan)[0]; F = K.walls and [w['F'] for w in K.walls.values()][0]
    # omega window in the front, cut into the same wall
    cx, cz, r = 6.6, 1.95, 1.35; b = math.radians(-42); P = [(cx + r * math.cos(t), cz + r * math.sin(t)) for t in np.linspace(b, pi - b, 31)]; foot = [(cx - 1.25, .5), (cx + 1.25, .5)]; ok = K.open(F, foot + P); assert ok
    ring = [(cx + 1.42, .42)] + [(cx + (r + .14) * math.cos(t), cz + (r + .14) * math.sin(t)) for t in np.linspace(b, pi - b, 31)] + [(cx - 1.42, .42)]; K.path('stucco', F, ring, .28, -.05, .1, wob=0); K.prism('granite', rect(cx - 1.65, .3, cx + 1.65, .44), -.2, .16, F); In = lambda q, w=.07: K.path('serramento', F, q, w, -.2, -.12, wob=0)
    In([(cx - 1.22, .54), (cx + 1.22, .54)], .09); In([(cx + (r - .04) * math.cos(t), cz + (r - .04) * math.sin(t)) for t in np.linspace(b, pi - b, 31)], .09); In([(cx - .45, .5), (cx - .45, cz + 1.25)]); In([(cx + .45, .5), (cx + .45, cz + 1.25)]); In([(cx - 1.3, cz + .35), (cx + 1.3, cz + .35)])
    for s in (-1, 1): In([(cx + s * .45, cz + .35), (cx + s * .7, cz + .8), (cx + s * 1.1, cz + .7)], .04); In([(cx + s * 1.18, .55), (cx + s * .95, 1.1)], .06)
    K.prism('glass', foot + P, -.175, -.171, F)
    for s in (-1, 1): scroll(K, F, cx + s * 1.6, cz + .75, .3, s, start=-pi / 2, w=.08, d=.1)
    cartouche(K, F, cx, cz + r + .42, .3)
    z = shell(K, plan, z, [f(kind='noble', h=3.9, hood='hood', shut=True, balcony='none', plain=(2,))], [[5.3, 7.9, 10.6], 3, 3, [3.2, 7.4]]); balcony(K, frame((-a, 0, z - 3.9), (1, 0, 0), (0, -1, 0)), 4.2, 9., .1, 1.25)
    for y in (4.4, 7.2): K.box('lime', (-a + .5, y, base), (a - .5, y + .13, z))
    K.box('lime', (2.2, .5, base), (2.33, 4.4, z)); K.box('lime', (-2.6, .5, base + 4.2), (-2.47, 4.4, z)); crown(K, plan, z, .9, True); zr = hipped(K, -a, 0, a, D, z + .06, 24, 1.0)
    # turret
    n = 8; r = 2.65; c = np.array([-a + .55, .55]); O = [c + r * np.array([math.cos(t), math.sin(t)]) for t in np.arange(n) * 2 * pi / n + pi / 8 - pi / 2 - pi / 4]; vis = [1, 1, 0, 0, 0, 1, 1, 1]; e = edges(O); vis = [1 if (p + u * L / 2 - c) @ np.array([-.7, -.7]) > -.2 * r else 0 for p, u, L, _ in e]
    K.prism('gneiss', inset(np.array(O), -.1), -1., base - .1, flat(0)); moulding(K, 'granite', O, base - .14, [(-.02, 0), (.14, 0), (.14, .07), (.09, .14), (-.02, .15)]); zt = shell(K, O, base, [f(kind='std', h=4.2, w=.95, wh=2.2), f(kind='std', h=3.9, w=.95, wh=2.1), f(kind='std', h=3.6, w=1.05, wh=1.9)], [int(v) for v in vis[:]], .35)
    crown(K, O, zt, .8, True); q = inset(np.array(O), -.35); ap = r * math.cos(pi / 8) + .35; zz = mansard(K, q, zt + .1, [(ap * x, y) for x, y in ((0, 0), (.2, .35), (.38, .95), (.47, 1.8), (.56, 2.7), (.7, 3.5), (.87, 4.1))], mat='majolica', w=.17, ex=.12); lantern(K, (*c, zz - .1), .7, False)
    # entrance stair on the right-hand side of the front
    for i in range(6): K.box('granite', (a - 3.0 - .3 * i, -.35 * (i + 1) - .05, -1.), (a - .6 + .3 * i, .0, (base - .02) * (6 - i) / 6 - .0))
    K.size = (W, D); K.eaves = False; K.jut = 2.; K.zr = zz + 2; K.finish(); return K


def lamp(h=4.2):
    """Cast-iron promenade lamp with two globes."""
    K = Kit(); lathe(K, 'iron', (0, 0, 0), [(.24, 0), (.24, .12), (.17, .2), (.15, .55), (.2, .62), (.2, .68), (.09, .85), (.06, 1.2), (.05, h - .5), (.09, h - .45), (.05, h - .3), (.04, h)], 14); F = frame((0, 0, 0), (1, 0, 0), (0, -1, 0))
    for s in (-1, 1): K.path('iron', F, [(0, h - .45), (s * .28, h - .5), (s * .5, h - .32), (s * .55, h - .05)], .04, -.02, .02, wob=0); lathe(K, 'iron', (s * .55, 0, h - .08), [(.03, 0), (.12, .06), (.12, .1)], 12); ball(K, 'opal', (s * .55, 0, h + .2), .2, n=16, m=10); lathe(K, 'iron', (s * .55, 0, h + .37), [(.1, 0), (.05, .06), (.015, .2)], 10)
    K.path('iron', F, [(-.55, h - .3), (.55, h - .3)], .025, -.012, .012, wob=0); K.size = (1.2, .5); K.finish(); return K
