"""The lie of the land: lanes, stream, market square, church knoll, fields and hills, all as functions of (x, y)."""
import numpy as np
from .regions import ST

smooth = lambda t: (lambda q: q * q * (3 - 2 * q))(np.clip(t, 0, 1))


def spline(P, step=.5):
    """Catmull-Rom curve through P, resampled evenly."""
    P = np.array(P, float); Q = np.vstack([2 * P[0] - P[1], P, 2 * P[-1] - P[-2]]); t = np.linspace(0, 1, 40, endpoint=False)[:, None]; out = []
    for a, b, c, d in zip(Q, Q[1:], Q[2:], Q[3:]): out.append(.5 * (2 * b + (c - a) * t + (2 * a - 5 * b + 4 * c - d) * t ** 2 + (3 * b - a - 3 * c + d) * t ** 3))
    C = np.vstack(out + [P[-1:]]); s = np.concatenate([[0], np.cumsum(np.linalg.norm(np.diff(C, axis=0), axis=1))]); n = int(s[-1] / step) + 1; u = np.linspace(0, s[-1], n)
    return np.stack([np.interp(u, s, C[:, i]) for i in (0, 1)], 1)


class Lane:
    def __init__(s, name, pts, width, paved):
        s.name, s.w, s.paved, s.P = name, width, paved, spline(pts); T = np.gradient(s.P, axis=0); s.T = T / np.linalg.norm(T, axis=1)[:, None]; s.N = np.stack([-s.T[:, 1], s.T[:, 0]], 1); s.L = (len(s.P) - 1) * .5

    def at(s, d): i = np.arange(len(s.P)) * .5; return tuple(np.stack([np.interp(d, i, A[:, k]) for k in (0, 1)], -1) for A in (s.P, s.T, s.N))




class Site:
    """Where things are: lanes, square, church, and the shape of the land."""
    def __init__(s, lanes, square, fountain, church, church_dir, bridge, land, forest, fronts, **k):
        s.lanes, s.square, s.fountain, s.church, s.church_dir, s.bridge, s.land, s.forest, s.fronts = lanes, np.array(square, float), fountain, church, np.array(church_dir, float), bridge, land, forest, fronts
        s.knoll = np.array(church) - s.church_dir * 9.5; s.weinland = False; s.crown = 1.15; s.fine = (-72, 84); s.__dict__.update(k)


def town_land(x, y, ds):
    r = np.hypot(x, y - 20); h = np.interp(y, [-46, -32, 14, 46, 80, 125], [0, .5, 4.6, 5.6, 8.2, 11.5]) * (1 - .25 * smooth((np.abs(x) - 40) / 90))
    h = h + .22 * np.sin(x * .07 + 1) * np.sin(y * .06) * smooth((ds - 8) / 12)
    h = h + 4.8 * (1 - smooth((np.hypot(x - AT.knoll[0], y - AT.knoll[1]) - 15) / 17))
    d = np.clip((r - 105) / 240, 0, 1); return h + ST.relief * smooth(d) * (62 + 24 * np.sin(x * .011 + .6) + 13 * np.sin(x * .023 + 2 + y * .008)) * smooth((ds - 18) / 150)


def town_forest(x, y):
    r = np.hypot(x, y - 20); return np.sin(x * .017 + 1) + np.sin(y * .021 + x * .009) + .5 * np.sin(x * .05 + y * .03) + (r - 235) / 95


def hill_land(x, y, ds):
    """Lower slope of a wooded hill: plain and stream in front, vineyards and then forest behind."""
    b = y - 13 * np.sin(x * .011 + .5) * smooth((np.abs(x) - 40) / 80); Y = [-46, -32, 0, 30, 60, 95, 150, 230, 330, 420, 800]; H = [0, .4, 2.2, 5.0, 9.2, 16.5, 30, 52, 70, 76, 70]
    h = sum(np.interp(b + d, Y, H) for d in (-9, -4.5, 0, 4.5, 9)) / 5 * (1 - .4 * smooth((np.abs(x) - 130) / 330)); h = h + .25 * np.sin(x * .07 + 1) * np.sin(y * .06) * smooth((ds - 8) / 12)
    return h + smooth((-y - 170) / 330) * (22 + 12 * np.sin(x * .009 + 2))


def hill_forest(x, y): return np.where(y > 60, (y - 178 - 17 * np.sin(x * .017 + 1) - 7 * np.sin(x * .06)) / 14 + 1, np.sin(x * .016 + 2) + np.sin(y * .019 + x * .006) + (-y - 290) / 110)


def vineyard(x, y):
    """True on the vine slopes above the village."""
    x, y = np.asarray(x, float), np.asarray(y, float); return (y > 84 + 6 * np.sin(x * .05)) & (hill_forest(x, y) < .35) & (np.abs(x) < 190) & (np.abs((x * .97 + y * .1 + 400) % 64) > 3.2) & (np.abs(y - 128 - 4 * np.sin(x * .03)) > 1.8)


SITES = {
    'town': Site([
    Lane('Bruecke', [(14, -150), (8, -110), (3, -80), (2, -62), (2, -52), (1, -42), (0, -34), (-3, -18), (-3, -4), (1, 9), (2, 20)], 6.0, True),
    Lane('Oberdorf', [(6, 42), (13, 58), (14, 76), (7, 96), (6, 125), (14, 160)], 5.2, True),
    Lane('Kirchweg', [(-8, 38), (-17, 45), (-27, 54.5)], 4.0, True),
    Lane('Ostgasse', [(17, 28), (32, 25), (46, 31), (62, 29), (90, 36), (130, 34)], 4.4, False),
    Lane('Westgasse', [(-3, -10), (-18, -15), (-35, -10), (-46, 4), (-44, 20), (-33, 33), (-17, 45)], 3.8, False),
    Lane('Muehlgasse', [(-1, -27), (14, -31), (30, -25), (39, -10), (37, 8), (32, 25)], 3.8, False),
    ], [(-13, 21), (-3, 18.5), (15, 18), (20, 30), (15, 43), (0, 45), (-12, 42), (-16, 32)], (1.5, 31.), (-30., 57.), (.7, -.714), (2., -52.), town_land, town_forest,
        # lane, houses mostly, otherwise, share of the first, gap, distance from the lane, stretch along it
        [('Bruecke', 'town', 'cottages', .85, (.8, 1.6), (.5, .9), (124.5, 172)), ('Oberdorf', 'town', 'cottages', .45, (.9, 2.4), (.5, 1.2), (0, 82)), ('Kirchweg', 'town', 'cottages', .45, (1., 2.), (.5, .9), (0, 12)),
         ('Ostgasse', 'town', 'farms', .45, (1.4, 4), (.6, 1.8), (0, 72)), ('Westgasse', 'town', 'farms', .45, (1.2, 4), (.5, 1.8), (0, 120)), ('Muehlgasse', 'town', 'farms', .45, (1.2, 4.5), (.5, 1.8), (0, 90))]),
    # Composite of Unterstammheim (slope, church terrace, crossing of two roads) and Marthalen (skewed houses, forecourts, streams)
    'weinland': Site([
        Lane('Unterdorf', [(10, -150), (13, -110), (7, -78), (2, -62), (2, -52), (2, -42), (4, -29), (-1, -14), (-3, 0), (1, 12)], 4.6, False),
        Lane('Steg', [(2, -61.5), (2, -52), (2, -42.5)], 4.2, True),
        Lane('Sennegasse', [(-150, -8), (-105, 1), (-72, 9), (-44, 7), (-22, 5), (-5, 10)], 5.4, False),
        Lane('Kellhofstrasse', [(6, 13), (20, 9), (42, 13), (66, 8), (98, 13), (150, 10)], 5.4, False),
        Lane('Oberdorf', [(7, 23), (14, 33), (12, 45), (1, 53)], 4.4, False),
        Lane('Kirchweg', [(1, 53), (-7, 55.5), (-17, 55)], 3.4, True),
        Lane('Rebweg', [(12, 44), (22, 56), (24, 74), (36, 92), (40, 128), (58, 165)], 3.0, False),
        Lane('Hinterdorf', [(13, 34), (30, 34), (48, 38), (62, 30), (68, 10)], 3.8, False),
        Lane('Badgasse', [(-2, -8), (-20, -15), (-40, -13), (-52, -4), (-55, 8)], 3.6, False),
        Lane('Muehlegass', [(4, -28), (22, -28), (38, -17), (44, -2), (43, 12)], 3.6, False),
    ], [(-9, 12), (0, 10.5), (9, 12), (14, 18), (11, 25), (2, 28), (-9, 25)], (8.2, 18.6), (-49.5, 47.5), (-1, 0), (2., -52.), hill_land, hill_forest,
        [('Unterdorf', 'town', 'farms', .5, (.9, 3.2), (1.2, 4.2), (110, 158)), ('Sennegasse', 'town', 'farms', .4, (.9, 3.), (1.4, 5.), (72, 142)), ('Kellhofstrasse', 'town', 'farms', .4, (.9, 3.), (1.4, 5.), (4, 92)),
         ('Oberdorf', 'town', 'cottages', .5, (.9, 2.2), (.8, 2.4), (0, 34)), ('Hinterdorf', 'cottages', 'farms', .5, (1.2, 4), (1.2, 4.), (6, 70)), ('Badgasse', 'cottages', 'farms', .45, (1.2, 4), (1.2, 4.), (6, 62)),
         ('Muehlegass', 'cottages', 'farms', .45, (1.2, 4), (1.2, 4.), (8, 66)), ('Rebweg', 'cottages', 'cottages', 1., (2, 5), (1., 2.5), (4, 26))],
        weinland=True, crown=.55, terrace=((-36., 52.), 18., 13., 11.8), hall=((-9.6, 18.5), (1., 0.)), linden=(-3.2, 21.2), skew=.16, fine=(-96, 98)),
}


class _Here:
    """The site of the current region."""
    def __getattr__(s, k): return getattr(SITES[ST.site], k)


AT = _Here()
WATER = -1.5
stream_y = lambda x: -52 + 5 * np.sin((np.asarray(x, float) - 2) * .032) + 3 * np.sin((np.asarray(x, float) - 2) * .013)


def dist_path(x, y, P):
    p = np.stack([np.ravel(x), np.ravel(y)], 1); out = np.empty(len(p))
    for i in range(0, len(p), 4000): q = p[i:i + 4000]; out[i:i + 4000] = np.sqrt(((q[:, None] - P[None]) ** 2).sum(2).min(1))
    return out.reshape(np.shape(x))


def in_poly(x, y, Q):
    x, y = np.asarray(x, float), np.asarray(y, float); r = np.zeros(np.shape(x), bool)
    for (a, b), (c, d) in zip(Q, np.roll(Q, -1, 0)):
        if b != d: r ^= ((b > y) != (d > y)) & (x < (c - a) * (y - b) / (d - b) + a)
    return r


def outside_poly(x, y, Q):
    """Distance outside the polygon, zero inside."""
    E = np.concatenate([a + (b - a) * np.linspace(0, 1, 40)[:, None] for a, b in zip(Q, np.roll(Q, -1, 0))]); return np.where(in_poly(x, y, Q), 0, dist_path(x, y, E))


def lane_edge(x, y, only=None):
    """Distance to the nearest lane edge or the square; negative on a lane."""
    d = np.full(np.shape(x), 1e9)
    for l in AT.lanes:
        if only is None or l.paved == only: d = np.minimum(d, dist_path(x, y, l.P) - l.w / 2)
    return np.minimum(d, outside_poly(x, y, AT.square)) if only is not False else d


def forest_mask(x, y): return AT.forest(x, y)


class Terrain:
    def __init__(s): s.pads = []

    def base(s, x, y):
        x, y = np.asarray(x, float), np.asarray(y, float); ds = np.abs(y - stream_y(x)); h = AT.land(x, y, ds)
        return h * smooth((ds - 7) / 14) + (-2.3) * (1 - smooth((ds - 2.2) / 4.6)) * (1 - smooth((ds - 7) / 14) * 0)

    def h(s, x, y):
        """Ground height, levelled around each building."""
        x, y = np.asarray(x, float), np.asarray(y, float); H = s.base(x, y)
        if s.pads:
            keep = smooth((lane_edge(x, y) + .3) / 1.4); W = np.zeros(np.shape(x)); A = np.zeros(np.shape(x)); V = np.zeros(np.shape(x))
            for c, u, hw, hl, z, *f in s.pads:
                dx, dy = x - c[0], y - c[1]; near = np.abs(dx) + np.abs(dy) < 45
                if not np.any(near): continue
                a = np.abs(dx * u[0] + dy * u[1]) - hw; b = np.abs(-dx * u[1] + dy * u[0]) - hl; w = (1 - smooth(np.hypot(np.maximum(a, 0), np.maximum(b, 0)) / (f[0] if f else 3.5))) ** 2 + 1e-9; w = np.where(near, w, 0); W += w; v = w ** 6 if AT.weinland else w; V += v; A += v * z  # on a slope each house keeps its own level
            m = np.minimum(W, 1) * keep; H = H * (1 - m) + np.where(V > 0, A / np.maximum(V, 1e-60), 0) * m
        return H

    def road(s, x, y):
        """Height of the paved surface, including the bridge deck."""
        from .buildings import bridge_deck
        H = s.h(x, y); on = (np.abs(np.asarray(x) - AT.bridge[0]) < 4) & (np.abs(np.asarray(y) - AT.bridge[1]) < 10); return np.where(on, np.maximum(H, bridge_deck(np.asarray(y) - AT.bridge[1], crown=AT.crown)), H)


def turf(x, y, houses):
    """How thickly grass grows, 0 to 1: short about the houses and lanes, long in the open meadow,
    and rushes at the water's edge. `houses` is the distance to the nearest."""
    e = lane_edge(x, y); w = np.abs(y - stream_y(x)); r = np.hypot(x, y - 20)
    grows = smooth((e - .5) / .9) * smooth((houses - .25) / .7) * smooth((w - 3.) / 1.2) * (1 - smooth((r - 118) / 8))
    kept = 1 - smooth((np.minimum(houses, e) - 3) / 5); kept = kept * smooth((y + 40) / 8)
    return grows * kept, grows * (1 - kept), smooth((w - 2.4) / .5) * (1 - smooth((w - 3.6) / 1.4)) * smooth((e - .5) / .9)


PARCELS = np.array([(.36, .29, .09), (.075, .125, .026), (.13, .18, .04), (.14, .09, .055), (.42, .33, .12), (.07, .11, .03), (.20, .22, .06)])


def ground_colour(x, y, houses, yards=()):
    """Grass, trodden earth, field parcels and stream bed, as a colour per vertex."""
    n = .5 + .25 * np.sin(x * .31 + 1.7 * np.sin(y * .13)) + .25 * np.sin(y * .27 + 2 * np.sin(x * .11)); C = np.array([.058, .092, .02]) * (1 - n[:, None]) + np.array([.105, .14, .034]) * n[:, None]
    r = np.hypot(x, y - 20); k = np.floor((np.arctan2(y - 20, x) + np.pi) / (np.pi / 5)); a = k * 1.9; u = x * np.cos(a) + y * np.sin(a); v = -x * np.sin(a) + y * np.cos(a)
    i = (np.floor(u / 19).astype(int) * 7 + np.floor(v / 75).astype(int) * 13 + k.astype(int) * 5) % len(PARCELS); f = (smooth((r - 122) / 6) * (np.abs(y - stream_y(x)) > 22) * (forest_mask(x, y) < 1.0) * (~vineyard(x, y) & (y < 70) if AT.weinland else 1))[:, None]; C = C * (1 - f) + PARCELS[i] * f
    if AT.weinland:
        q = AT.forest(x, y) > .9; C = np.where((q & (y > 60))[:, None], [.05, .055, .02], C); C = np.where(vineyard(x, y)[:, None], np.array([.12, .115, .04]), C)
    dirt = np.maximum(1 - smooth(lane_edge(x, y) / 1.5), .85 * (1 - smooth(houses / 1.3))); dirt = np.maximum(dirt, 1 - smooth((np.abs(y - stream_y(x)) - 3.2) / 1.6))
    for b in yards: dirt = np.maximum(dirt, .92 * (1 - smooth(b.dist(x, y) / 1.2)))
    dirt = dirt[:, None]; soil = np.array([.27, .235, .18]) if AT.weinland else np.array([.17, .13, .088])
    return C * (1 - dirt) + soil * dirt
