"""Places buildings along the lanes and around the square without overlaps."""
import math
import numpy as np
from .rng import R
from .terrain import AT, dist_path, in_poly, outside_poly, stream_y


class Box:
    """Oriented rectangle: centre, x-axis direction, half sizes."""
    def __init__(s, c, u, hw, hl): s.c, s.u, s.hw, s.hl = np.array(c, float), np.array(u, float), hw, hl; s.v = np.array([-s.u[1], s.u[0]])

    def pts(s, m=0., n=2):
        a, b = np.meshgrid(np.linspace(-1, 1, n), np.linspace(-1, 1, n)); return s.c + a.reshape(-1, 1) * (s.hw + m) * s.u + b.reshape(-1, 1) * (s.hl + m) * s.v

    def hits(s, o, gap=0.):
        d = o.c - s.c
        for ax in (s.u, s.v, o.u, o.v):
            if abs(d @ ax) > sum(h * abs(w @ ax) for h, w in ((s.hw, s.u), (s.hl, s.v), (o.hw, o.u), (o.hl, o.v))) + gap: return False
        return True

    def dist(s, x, y): p = np.stack([np.asarray(x) - s.c[0], np.asarray(y) - s.c[1]], -1); return np.hypot(np.maximum(np.abs(p @ s.u) - s.hw, 0), np.maximum(np.abs(p @ s.v) - s.hl, 0))


def stand(model, front, out):
    """Placement of a building whose front door side is centred on `front` and looks along `out`: (origin, rotation, Box)."""
    W, L = model.size; f, d = np.array(front, float), np.array(out, float) / np.linalg.norm(out)
    if model.eaves: th = math.atan2(d[1], d[0]); anchor = np.array([W / 2, L / 2])
    else: th = math.atan2(d[0], -d[1]); anchor = np.array([0, 0.])
    c, s = math.cos(th), math.sin(th); M = np.array([[c, -s], [s, c]]); o = f - M @ anchor; return o, th, Box(o + M @ [0, L / 2], M[:, 0], W / 2, L / 2)


class Planner:
    def __init__(s, models): s.models, s.boxes, s.placed, s.used = models, [], [], {k: 0 for k in models}

    def free(s, b, gap=.75, lane=.35):
        P = b.pts(n=5); x, y = P.T
        if any(b.hits(o, gap) for o in s.boxes) or in_poly(x, y, AT.square).any() or (np.abs(y - stream_y(x)) < 11).any(): return False
        return all(dist_path(x, y, l.P).min() > l.w / 2 + lane for l in AT.lanes)

    def put(s, name, front, out, force=False, **k):
        o, th, b = stand(s.models[name], front, out)
        if not force and not s.free(b): return False
        s.boxes.append(b); s.placed.append(dict(model=name, loc=o, rot=th, box=b, front=np.array(front, float), out=np.array(out, float) / np.linalg.norm(out), **k)); s.used[name] += 1; return True

    def fill(s, at, length, choose, gap, set_back, tries=5, skew=0.):
        """Walk along a frontage. at(d) returns the point on the building line and the direction to face."""
        d = 0.
        while d < length:
            best = None; names = choose(); names = sorted(names, key=lambda n: s.used[n] + R.random() * 1.6)[:tries]
            for n in names:
                m = s.models[n]; w = m.size[1] if m.eaves else m.size[0]
                if d + w > length + 2: continue
                p, out = at(d + w / 2)
                if skew: a = R.gauss(0, skew * .6); out = np.array([out[0] * math.cos(a) - out[1] * math.sin(a), out[0] * math.sin(a) + out[1] * math.cos(a)])
                if s.put(n, p - out * R.uniform(*set_back), out, street=True): best = w; break
            d += best + R.uniform(*gap) if best else .8


def plan(p, groups):
    """All ordinary houses. Landmarks must already be in the planner p."""
    E = np.roll(AT.square, -1, 0) - AT.square; w = AT.weinland  # houses facing the square first
    for a, e in zip(AT.square, E):
        L = np.linalg.norm(e); t = e / L; n = np.array([-t[1], t[0]]); p.fill(lambda d: (a + t * d - n * .1, n), L, lambda: groups['town'], (.8, 1.1), (.3, 1.2) if w else (.0, .15))
    lanes = {l.name: l for l in AT.lanes}
    for name, near, far, share, gap, sb, span in AT.fronts:
        l = lanes[name]
        for sg in (1, -1):
            def at(d, sg=sg): P, _, N_ = l.at(d + span[0]); return P + N_ * sg * l.w / 2, -N_ * sg
            p.fill(at, min(span[1], l.L) - span[0], lambda: groups[near] if R.random() < share else groups[far], gap, sb, skew=AT.skew if w else 0.)
    if w:  # a loose second row behind the street fronts, facing the nearest lane
        for _ in range(900):
            q = np.array([R.uniform(-78, 84), R.uniform(-34, 66)]); d = [np.hypot(*(l.P - q).T) for l in AT.lanes]; k = int(np.argmin([x.min() for x in d])); j = int(np.argmin(d[k])); m = d[k][j]
            if not 13 < m < 27: continue
            out = (AT.lanes[k].P[j] - q) / m; a = R.gauss(0, .2); out = np.array([out[0] * math.cos(a) - out[1] * math.sin(a), out[0] * math.sin(a) + out[1] * math.cos(a)]); n = R.choice(groups['back'])
            s = p.models[n]; b = stand(s, q, out)[2]
            if p.free(b, 2.2, 1.5): p.put(n, q, out, force=True, back=True)
