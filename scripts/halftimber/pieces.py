"""Parts of a house that the joined houses (quarter.py) put together for themselves; those of buildings.house, a piece at a time."""
import math
import numpy as np
from .buildings import stone_frame
from .mesh import frame
from .rng import R
from .roofs import gable_roof
from .walls import D0, D1, arch_door, curve, stones, window


def plank_door(K, F, dx, bw):
    """A boarded door with its steps, in the bay of width bw about dx."""
    K.prism('timber', [(dx - bw / 2 + .05, 0), (dx + bw / 2 - .05, 0), (dx + bw / 2 - .05, 2.35), (dx - bw / 2 + .05, 2.35)], .0, .066, F); e = (bw - .36) / 5
    for q in range(5): x = dx - (bw - .36) / 2 + e * (q + .5); K.path('door', F, [(x, .03), (x, 2.0)], e - .008, .05, .09, wob=0)
    K.path('iron', F, [(dx + .3, .95), (dx + .3, 1.12)], .035, .09, .14, wob=0)
    for w, lo, hi, d in ((.8, -.35, 0, .55), (.95, -.6, -.17, .9)): K.prism('sand', [(dx - w, lo), (dx + w, lo), (dx + w, hi), (dx - w, hi)], 0, d, F)


def masonry_wall(K, F, w, hg, ground, wins, dx, opt, box=True, shut=None, dw=1.25, dh=2.3):
    """A ground floor of stone, or plastered with stone quoins, with dressed windows and an arched door at dx."""
    if ground == 'stone': stones(K, F, w, hg, [(a - .17, b - .17, c + .17, d + .2) for a, b, c, d in wins] + ([(dx - dw / 2 - .24, 0, dx + dw / 2 + .24, dh + .26)] if dx is not None else []))
    else:
        for x in (0, w):
            y = 0; q = 0
            while y < hg - .05: t = min(.36, hg - y); e = .55 if q % 2 else .34; a, b = (0, e) if x == 0 else (w - e, w); K.prism('sand', [(a, y + .006), (b, y + .006), (b, y + t - .006), (a, y + t - .006)], -.05, .035, F); y += t; q += 1
    for r in wins: stone_frame(K, F, *r); window(K, F, *r, lit=R.random() < opt.get('lit', .12) * 1.5, box=opt.get('box') and box and R.random() < opt['box'], shut=shut, d=.02, deep=True)
    if dx is not None: arch_door(K, F, dx, dw, dh)


def dormer(K, x, y, zb, th):
    """A gabled dormer standing at (x, y, zb), its window facing -Y turned by th."""
    dW = 1.5; M0 = K.M.copy(); c, s = math.cos(th), math.sin(th); M = np.eye(4); M[:2, :2] = [[c, -s], [s, c]]; M[:3, 3] = (x, y, zb); K.M = M0 @ M
    h1 = 1.15; q = math.radians(48); H = math.tan(q) * dW / 2; F = frame((-dW / 2, 0, 0), (1, 0, 0), (0, -1, 0)); K.wall('plaster', F, [(0, -.2), (dW, -.2), (dW, h1), (dW / 2, h1 + H), (0, h1)], 1.9)
    for a, b, wd in (((.08, 0), (.08, h1), .17), ((dW - .08, 0), (dW - .08, h1), .17), ((0, .05), (dW, .05), .14), ((0, h1), (dW, h1), .15), ((dW / 2, h1), (dW / 2, h1 + H - .1), .12)): K.path('timber', F, [a, b], wd, D0, D1)
    window(K, F, .24, .2, dW - .24, h1 - .14, d=.01, rows=2, lit=R.random() < .2); gable_roof(K, dW, -.22, 1.95, h1, q, over=.2, sag=0, kick=False); K.M = M0


def hanging_sign(K, F):
    """A wrought-iron bracket with a gilded star on a round board; F runs out from the wall."""
    K.path('iron', F, [(0, .3), (1.25, .3)], .035, -.018, .018, wob=0); K.path('iron', F, curve((0, -.25), (1.0, .3), .18, 10), .026, -.013, .013, wob=0); t = np.linspace(0, 2 * math.pi, 25); at = lambda r, a: (.88 + r * math.cos(a), -.14 + r * math.sin(a))
    K.path('gold', F, [at(.3, a) for a in t], .045, -.025, .025, wob=0); K.prism('door', [at(.28, a) for a in t[:-1]], -.015, .015, F); K.prism('gold', [at(.09 if i % 2 else .2, math.pi / 2 - i * math.pi / 6) for i in range(12)], -.03, .03, F)
    for x in (.7, 1.06): K.path('iron', F, [(x, .1), (x, .3)], .014, -.007, .007, wob=0)
