"""Middle Rhine details: corner turret with a slated spire, gables on the long side, finials, and a tower of the town wall."""
import math
import numpy as np
from .belle import mansard
from .lakes import lathe
from .mesh import Kit, earclip, frame, inset
from .regions import ST
from .roofs import gable_roof, slates
from .walls import D0, D1, gable, rect, stones, storey, window


def finial(K, x, y, z, s=1.):
    """Lead-covered spike with a ball."""
    lathe(K, 'zinc', (x, y, z - .1), [(r * s, h * s) for r, h in ((.13, 0), (.1, .12), (.05, .3), (.04, .62), (.07, .66), (.115, .72), (.14, .8), (.14, .86), (.115, .94), (.06, 1.0), (.03, 1.06), (.022, 1.35), (.004, 1.5))], 12)


def ring(c, r, n=8): return [(c[0] + r * math.cos(t), c[1] + r * math.sin(t)) for t in np.arange(n) * 2 * math.pi / n + math.pi / n - math.pi / 2 - 2 * math.pi / n]


def turret(K, cx, cy, z, heights, opt, r=1.42, spire=5.2):
    """Eight-sided oriel on a corner, standing on a tapering foot; storeys as in the house, then a flared spire."""
    c = np.array([cx, cy]); P = np.array(ring(c, r)); out = np.array([1., -1.]) / math.sqrt(2)
    # foot: mouldings drawn in towards the corner of the house below
    corner = np.array([cx + .28, cy - .28]); R_ = []
    for q, h in ((.1, -1.25), (.2, -1.2), (.22, -1.12), (.34, -1.0), (.56, -.72), (.6, -.66), (.66, -.6), (.84, -.34), (.96, -.24), (1.03, -.2), (1.03, -.06), (1.0, 0.)): o = corner + (c - corner) * min(1, q * 1.05); R_.append(np.column_stack([np.array(ring(o, r * q)), np.full(8, z + h)]))
    K.loft('timber', R_, earclip(R_[0][:, :2]))
    o = dict(opt, corner=.17, under='O', shut=None, box=0)
    for k, h in enumerate(heights):
        top = k == len(heights) - 1; hh = h + (.3 if top else 0)
        K.prism('wood', inset(P, .1), z + .02, z + .1, lambda a, b, d: np.array([a, b, d]))
        for i in range(8):
            p, q = P[i], P[(i + 1) % 8]; L = np.linalg.norm(q - p); u = (q - p) / L; n = np.array([u[1], -u[0]]); F = frame((*p, z), (*u, 0), (*n, 0))
            if n @ out < -.3: continue  # inside the house
            K.wall('plaster', F, rect(0, 0, L, hh), .13); side = n @ out < .3
            storey(K, F, L, hh, '.' if side else 'w', dict(o, under='O' if k == 0 else 'k'))
        z += hh
    K.prism('wood', inset(P, .05), z - .1, z, lambda a, b, d: np.array([a, b, d]))
    Q = inset(P, -.34); ap = (r * math.cos(math.pi / 8) + .34); H = spire
    for i in range(8):  # boarded soffit and a moulded plate under the flare
        p, q = P[i], P[(i + 1) % 8]; L = np.linalg.norm(q - p); u = (q - p) / L; n = np.array([u[1], -u[0]])
        if n @ out > -.5: K.path('timber', frame((*p, z), (*u, 0), (*n, 0)), [(-.03, .04), (L + .03, .04)], .2, -.05, .13, wob=0)
    zt = mansard(K, Q, z + .1, [(0, 0), (ap * .2, .2), (ap * .36, .55), (ap * .48, 1.05), (ap * .58, 1.75), (ap * .95, H)], lay=lambda k, m, fn, ur, S: slates(k, m, fn, ur, S, (.16, .1), (.2, .1)) if ST.scales else None, base='timber'); finial(K, cx, cy, zt - .05, 1.1)


def cross_gable(K, x, y, z, w, p, opt, out=.42):
    """Gable on the long side of a house, standing out over the eaves on brackets."""
    M0 = K.M.copy(); M = np.eye(4); M[:2, :2] = [[0, -1], [1, 0]]; M[:3, 3] = (x + out, y, z); K.M = M0 @ M; H = math.tan(p) * w / 2; F = frame((-w / 2, 0, 0), (1, 0, 0), (0, -1, 0))
    K.wall('plaster', F, [(0, 0), (w, 0), (w / 2, H)], .18); gable(K, F, w, H, dict(opt, shut=None)); K.box('wood', (-w / 2 + .05, .02, -.06), (w / 2 - .05, out + 1.2, .05), .004)
    for a in np.linspace(-w / 2 + .12, w / 2 - .12, max(3, round(w / .75))): K.box('timber', (a - .08, -.03, -.2), (a + .08, out + .2, -.01), .006)
    for s in (-1, 1): K.prism('plaster', [(.18, 0), (out + .5, 0), (out + .5, .5), (.18, .28)], -.06, .06, frame((s * (w / 2 - .12), 0, 0), (0, 1, 0), (1, 0, 0)))
    gable_roof(K, w, -ST.verge, w / 2 + out + .35, 0., p, over=.26, sag=.03); K.M = M0


def town_wall(L, h=5.2, t=1.1, low=(0., 0.)):
    """Length of wall with a parapet and merlons, along x; the town is on the -Y side. low: ground at both ends."""
    K = Kit(ST.alias()); lo = min(low) - 1.2
    for F, w in ((frame((0, 0, lo), (1, 0, 0), (0, -1, 0)), L), (frame((L, t, lo), (-1, 0, 0), (0, 1, 0)), L)): stones(K, F, w, h - lo, k='stone', row=.3, ln=(.3, .8), d=.07)
    K.box('mortar', (0, 0, lo), (L, t, h)); K.box('sand', (0, -.1, h), (L, t - .35, h + .08)); n = max(2, round(L / 2.1)); e = L / n
    for i in range(n):
        a = e * i; K.box('mortar', (a, t - .45, h), (a + e, t, h + .7)); K.box('mortar', (a + e * .2, t - .45, h + .7), (a + e * .8, t, h + 1.45)); K.box('sand', (a + e * .2 - .06, t - .52, h + 1.45), (a + e * .8 + .06, t + .07, h + 1.55))
        for F in (frame((a + e, t, h), (-1, 0, 0), (0, 1, 0)), frame((a, t - .45, h), (1, 0, 0), (0, -1, 0))): stones(K, F, e, .68, k='stone', d=.04); stones(K, lambda x, y, d=0, F=F: F(e * .2 + x, .7 + y, d), e * .6, .74, k='stone', d=.04)
    K.size = (L, t); K.eaves = False; K.jut = 0; K.zr = h; K.finish(); return K


def wall_tower(W=5.6, D=4.6, h=10.5, pitch=58):
    """Half-shell tower of a town wall: three sides of rubble, the side to the town closed with timber framing. Town side faces -Y."""
    K = Kit(ST.alias()); a = W / 2; t = .8
    K.box('mortar', (-a, .2, -2.), (a, D, .05)); S = [(frame((a, 0, 0), (0, 1, 0), (1, 0, 0)), D, 0, t), (frame((a, D, 0), (-1, 0, 0), (0, 1, 0)), W, 0, 0), (frame((-a, D, 0), (0, -1, 0), (-1, 0, 0)), D, t, 0)]
    for i, (F, w, e, g) in enumerate(S):
        K.wall('mortar', F, rect(e, 0, w - g, h), t); H = []
        for z in (3.2, 6.1, 8.9):
            if i == 1 or z > 6: c = w / 2; K.open(F, rect(c - .09, z, c + .09, z + .95)); H.append((c - .1, z - .02, c + .1, z + .97))
        stones(K, F, w, h, H, row=.3, k='stone', ln=(.3, .8), d=.06, b0=-1.5)
    F0 = frame((-a, .25, 0), (1, 0, 0), (0, -1, 0)); n = int(h / 2.6); hs = h / n
    for k in range(n):
        F = frame((-a + t - .25, .25, hs * k), (1, 0, 0), (0, -1, 0)); w = W - 2 * t + .5; K.wall('plaster', F, rect(0, 0, w, hs), .18); storey(K, F, w, hs, ('Gd.', 'KwG', 'GwK', 'KwK')[k % 4] if k else '.d.', dict(lit=.1, box=0, under='k')); K.box('wood', (-a + t, .4, hs * k), (a - t, D - t, hs * k + .1))
        if k == 0: q = W / 2 - t + .25; K.prism('door', rect(w / 2 - .5, .03, w / 2 + .5, 2.05), -.02, .04, F); K.path('timber', F, [(w / 2 - .56, .03), (w / 2 - .56, 2.12)], .14, -.05, .07, wob=0); K.path('timber', F, [(w / 2 + .56, .03), (w / 2 + .56, 2.12)], .14, -.05, .07, wob=0); K.path('timber', F, [(w / 2 - .63, 2.12), (w / 2 + .63, 2.12)], .14, -.05, .072, wob=0)
    for s in (-1, 1): stones(K, frame((-a if s < 0 else a - t + .25, 0, 0), (1, 0, 0), (0, -1, 0)), t - .25, h, row=.3, k='stone', ln=(.3, .55), d=.03)
    P = [(-a, 0), (a, 0), (a, D), (-a, D)]; Q = inset(np.array(P, float), -.3); ap = min(W, D) / 2 + .3; zt = mansard(K, Q, h + .02, [(0, 0), (.3, .28), (.62, .75), (ap * .96, .75 + (ap * .96 - .62) * math.tan(math.radians(pitch)))], lay=slates, base='timber'); e = (W - D) / 2
    for s in (-1, 1): finial(K, s * (e + .05), D / 2, zt - .05, 1.)
    K.size = (W, D); K.eaves = False; K.jut = .4; K.zr = zt; K.levels = [0., h / 2, h]; K.finish(); return K
