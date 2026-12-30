"""The lie of the land: lanes, stream, market square, church knoll, fields and hills, all as functions of (x, y)."""
import numpy as np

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


LANES = [
    Lane('Bruecke', [(14, -150), (8, -110), (3, -80), (2, -62), (2, -52), (1, -42), (0, -34), (-3, -18), (-3, -4), (1, 9), (2, 20)], 6.0, True),
    Lane('Oberdorf', [(6, 42), (13, 58), (14, 76), (7, 96), (6, 125), (14, 160)], 5.2, True),
    Lane('Kirchweg', [(-8, 38), (-17, 45), (-27, 54.5)], 4.0, True),
    Lane('Ostgasse', [(17, 28), (32, 25), (46, 31), (62, 29), (90, 36), (130, 34)], 4.4, False),
    Lane('Westgasse', [(-3, -10), (-18, -15), (-35, -10), (-46, 4), (-44, 20), (-33, 33), (-17, 45)], 3.8, False),
    Lane('Muehlgasse', [(-1, -27), (14, -31), (30, -25), (39, -10), (37, 8), (32, 25)], 3.8, False),
]
SQUARE = np.array([(-13, 21), (-3, 18.5), (15, 18), (20, 30), (15, 43), (0, 45), (-12, 42), (-16, 32)], float)
FOUNTAIN = (1.5, 31.); CHURCH = (-30., 57.); CHURCH_DIR = np.array([.7, -.714]); KNOLL = np.array(CHURCH) - CHURCH_DIR * 9.5; BRIDGE = (2., -52.)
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
    for l in LANES:
        if only is None or l.paved == only: d = np.minimum(d, dist_path(x, y, l.P) - l.w / 2)
    return np.minimum(d, outside_poly(x, y, SQUARE)) if only is not False else d


def forest_mask(x, y):
    r = np.hypot(x, y - 20); return np.sin(x * .017 + 1) + np.sin(y * .021 + x * .009) + .5 * np.sin(x * .05 + y * .03) + (r - 235) / 95


class Terrain:
    def __init__(s): s.pads = []

    def base(s, x, y):
        x, y = np.asarray(x, float), np.asarray(y, float); r = np.hypot(x, y - 20); ds = np.abs(y - stream_y(x))
        h = np.interp(y, [-46, -32, 14, 46, 80, 125], [0, .5, 4.6, 5.6, 8.2, 11.5]) * (1 - .25 * smooth((np.abs(x) - 40) / 90))
        h = h + .22 * np.sin(x * .07 + 1) * np.sin(y * .06) * smooth((ds - 8) / 12)
        h = h + 4.8 * (1 - smooth((np.hypot(x - KNOLL[0], y - KNOLL[1]) - 15) / 17))
        d = np.clip((r - 105) / 240, 0, 1); h = h + smooth(d) * (62 + 24 * np.sin(x * .011 + .6) + 13 * np.sin(x * .023 + 2 + y * .008)) * smooth((ds - 18) / 150)
        return h * smooth((ds - 7) / 14) + (-2.3) * (1 - smooth((ds - 2.2) / 4.6)) * (1 - smooth((ds - 7) / 14) * 0)

    def h(s, x, y):
        """Ground height, levelled around each building."""
        x, y = np.asarray(x, float), np.asarray(y, float); H = s.base(x, y)
        if s.pads:
            keep = smooth((lane_edge(x, y) + .3) / 1.4); W = np.zeros(np.shape(x)); A = np.zeros(np.shape(x))
            for c, u, hw, hl, z in s.pads:
                dx, dy = x - c[0], y - c[1]; near = np.abs(dx) + np.abs(dy) < 45
                if not np.any(near): continue
                a = np.abs(dx * u[0] + dy * u[1]) - hw; b = np.abs(-dx * u[1] + dy * u[0]) - hl; w = (1 - smooth(np.hypot(np.maximum(a, 0), np.maximum(b, 0)) / 3.5)) ** 2 + 1e-9; w = np.where(near, w, 0); W += w; A += w * z
            m = np.minimum(W, 1) * keep; H = H * (1 - m) + np.where(W > 0, A / np.maximum(W, 1e-9), 0) * m
        return H

    def road(s, x, y):
        """Height of the paved surface, including the bridge deck."""
        from .buildings import bridge_deck
        H = s.h(x, y); on = (np.abs(np.asarray(x) - BRIDGE[0]) < 4) & (np.abs(np.asarray(y) - BRIDGE[1]) < 10); return np.where(on, np.maximum(H, bridge_deck(np.asarray(y) - BRIDGE[1])), H)


def turf(x, y, houses):
    """How thickly grass grows, 0 to 1: short about the houses and lanes, long in the open meadow,
    and rushes at the water's edge. `houses` is the distance to the nearest."""
    e = lane_edge(x, y); w = np.abs(y - stream_y(x)); r = np.hypot(x, y - 20)
    grows = smooth((e - .5) / .9) * smooth((houses - .25) / .7) * smooth((w - 3.) / 1.2) * (1 - smooth((r - 118) / 8))
    kept = 1 - smooth((np.minimum(houses, e) - 3) / 5); kept = kept * smooth((y + 40) / 8)
    return grows * kept, grows * (1 - kept), smooth((w - 2.4) / .5) * (1 - smooth((w - 3.6) / 1.4)) * smooth((e - .5) / .9)


PARCELS = np.array([(.36, .29, .09), (.075, .125, .026), (.13, .18, .04), (.14, .09, .055), (.42, .33, .12), (.07, .11, .03), (.20, .22, .06)])


def ground_colour(x, y, houses):
    """Grass, trodden earth, field parcels and stream bed, as a colour per vertex."""
    n = .5 + .25 * np.sin(x * .31 + 1.7 * np.sin(y * .13)) + .25 * np.sin(y * .27 + 2 * np.sin(x * .11)); C = np.array([.058, .092, .02]) * (1 - n[:, None]) + np.array([.105, .14, .034]) * n[:, None]
    r = np.hypot(x, y - 20); k = np.floor((np.arctan2(y - 20, x) + np.pi) / (np.pi / 5)); a = k * 1.9; u = x * np.cos(a) + y * np.sin(a); v = -x * np.sin(a) + y * np.cos(a)
    i = (np.floor(u / 19).astype(int) * 7 + np.floor(v / 75).astype(int) * 13 + k.astype(int) * 5) % len(PARCELS); f = (smooth((r - 122) / 6) * (np.abs(y - stream_y(x)) > 22) * (forest_mask(x, y) < 1.0))[:, None]; C = C * (1 - f) + PARCELS[i] * f
    dirt = np.maximum(1 - smooth(lane_edge(x, y) / 1.5), .85 * (1 - smooth(houses / 1.3))); dirt = np.maximum(dirt, 1 - smooth((np.abs(y - stream_y(x)) - 3.2) / 1.6))[:, None]
    return C * (1 - dirt) + np.array([.17, .13, .088]) * dirt
