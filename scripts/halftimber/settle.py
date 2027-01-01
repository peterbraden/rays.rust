"""Age: how old buildings move. A finished building is bent as a whole, so frames, windows and tiles stay together.

The field is made of the movements that a survey of an old house would list, each with its own limit:
settlement of the corners, the lean that follows from it, racking storey by storey, twist, floors that sag between the walls,
jetties that droop, walls that belly out, ridges that hang and rafters that give unevenly. The ground and the threshold do not move.
The mesh is bent when it is written (gltf.surface), after long pieces have been divided; until then it stays straight and measurable.
"""
import math
import numpy as np

AGE = [1.]  # overall strength: 0 gives plumb and level buildings

# most: greatest lean as a share of the height. The rest: lean per storey, its limit at the eaves, settlement of a corner, sag of a floor and of the ridge (share of the span), belly of a wall, roof unevenness, noise (metres)
KINDS = dict(
    timber=dict(rack=.034, limit=.3, settle=.17, floor=1 / 75, ridge=1 / 34, belly=.05, roof=.045, noise=.018, twist=.018, wave=(1.5, 4.5), most=.045),
    masonry=dict(rack=.016, limit=.18, settle=.13, floor=1 / 140, ridge=1 / 44, belly=.1, roof=.055, noise=.022, twist=.008, wave=(2., 5.5), most=.03),
    monument=dict(rack=.006, limit=.16, settle=.045, floor=0., ridge=1 / 110, belly=.03, roof=.025, noise=.012, twist=.003, wave=(2., 5.5), most=.015))
smooth = lambda t: (lambda t: t * t * (3 - 2 * t))(np.clip(t, 0, 1))


def field(size, levels, zr, seed, kind='timber', amount=1., free=(True, True), along_x=False):
    """The movement as a function of position. size: extent along x and y (y from 0); levels: ground, each floor, eaves; zr: ridge.

    free: whether the left and right walls stand clear; a party wall keeps its place. along_x: the ridge runs parallel to the front."""
    p = KINDS[kind]; g = np.random.default_rng(9000 + seed); W, L = size; Z = np.array(levels, float); n = len(Z); s = amount; ze, z0 = Z[-1], Z[0]; h = np.diff(Z)
    lean = g.normal(0, .55, 2) * p['rack']; step = np.clip(lean + g.normal(0, 1., (n - 1, 2)) * p['rack'], -2 * p['rack'], 2 * p['rack']) * h[:, None]
    if n > 1: step[0] *= .45  # the ground floor, often stone, moves least
    D = np.concatenate([np.zeros((1, 2)), np.cumsum(step, 0)]); m = np.abs(D).max(0); D *= np.minimum(1, p['limit'] / np.maximum(m, 1e-9)); top = max(zr, ze + .5)
    D = np.vstack([D, D[-1] + np.clip(g.normal(0, 1, 2) * p['rack'], -1.6 * p['rack'], 1.6 * p['rack']) * (top - ze) * .8]); ZD = np.append(Z, top)
    c = g.uniform(-1, 1, 4) * p['settle']; c -= max(c.max(), 0); c = np.maximum(c, -1.6 * p['settle'])  # corners only go down
    twist = float(np.clip(g.normal(0, .5), -1, 1)) * p['twist']; belly = g.uniform(.35, 1., 4) * p['belly'] * np.where(g.random(4) < .75, 1, -.6); fs = p['floor'] * W * g.uniform(.6, 1.2); rs = p['ridge'] * (W if along_x else L) * g.uniform(.7, 1.25); at = g.uniform(.4, .6); droop = g.uniform(.03, .09) if kind == 'timber' else 0.
    k = g.normal(0, 1, (3, 7, 3)); k /= np.linalg.norm(k, axis=2)[..., None]; k *= (2 * math.pi / g.uniform(*p['wave'], (3, 7)))[..., None]; ph = g.uniform(0, 2 * math.pi, (3, 7)); q = 2 * math.pi / g.uniform(1.6, 4.5, 6); a = g.uniform(0, math.pi, 6); pr = g.uniform(0, 2 * math.pi, 6)
    z1 = Z[1] if n > 1 else z0 + 2.5; fl, fr = map(float, free)

    def move(X):
        X = np.asarray(X, float); x, y, z = X.T; u, v = np.clip(x / W + .5, -.15, 1.15), np.clip(y / L, -.15, 1.15); rise = np.clip((z - z0) / (z1 - z0), 0, 1); up = np.clip(z - z0, 0, None); keep = np.clip(fl + (fr - fl) * u, 0, 1); d = np.zeros_like(X)
        d[:, 0] = np.interp(z, ZD, D[:, 0]); d[:, 1] = np.interp(z, ZD, D[:, 1])
        s0 = c[0] * (1 - u) * (1 - v) + c[1] * u * (1 - v) + c[2] * u * v + c[3] * (1 - u) * v; tx = ((c[1] - c[0]) * (1 - v) + (c[2] - c[3]) * v) / W; ty = ((c[3] - c[0]) * (1 - u) + (c[2] - c[1]) * u) / L
        d[:, 2] = s0 * smooth(rise); high = np.clip(z - z1, 0, None); d[:, 0] -= tx * high * .7; d[:, 1] -= ty * high * .7
        t = twist * np.clip((z - z0) / (ze - z0), 0, 1.3); d[:, 0] -= t * (y - L / 2); d[:, 1] += t * x
        w = np.clip((z - z0) / (ze - z0), 0, 1); b = np.sin(math.pi * w); near = lambda e: np.exp(-(e / 1.6) ** 2); across, along = np.sin(math.pi * np.clip(u, 0, 1)), np.sin(math.pi * np.clip(v, 0, 1))
        d[:, 1] += (-belly[0] * near(y) + belly[1] * near(y - L)) * across * b; d[:, 0] += (-belly[2] * fl * near(x + W / 2) + belly[3] * fr * near(x - W / 2)) * along * b
        d[:, 2] -= fs * across * smooth((z - z0 - 1.) / 1.6) * (1 - .6 * smooth((z - ze) / (top - ze))); d[:, 2] -= droop * np.clip(-y, 0, 1.3) * rise
        r = np.clip(u if along_x else v, 0, 1); hang = np.sin(math.pi * r ** (math.log(.5) / math.log(at))); roof = smooth((z - ze + .3) / (top - ze + .3)); d[:, 2] -= rs * hang * roof
        gable = smooth((r - .02) / .2) * smooth((.98 - r) / .2); d[:, 2] += p['roof'] * .42 * np.sin(np.multiply.outer(x, q * np.cos(a)) + np.multiply.outer(y, q * np.sin(a)) + pr).sum(1) * smooth((z - ze + .4) / 1.2) * (.35 + .65 * gable)
        for i in range(3): d[:, i] += p['noise'] * .55 * np.sin(X @ k[i].T + ph[i]).sum(1) * smooth(up / 1.8)
        d[:, 0] *= keep; return X + d * s
    P = np.array([(x, y, ze) for x in (-W / 2, W / 2) for y in (0, L)]); far = np.linalg.norm((move(P) - P)[:, :2], axis=1).max(); s = s * min(1., amount * p['most'] * (ze - z0) / max(far, 1e-9))
    return move


def age(K, seed, kind='timber', amount=1., free=(True, True), along_x=False):
    """Give a finished building its movement. K.levels may list the heights of ground, floors and eaves."""
    s = AGE[0] * amount
    if s <= 0: return K
    zr = float(getattr(K, 'zr', 7.)); lv = getattr(K, 'levels', None) or [0., 2.8, max(3.2, zr * .55)]; W, L = K.size
    f = field((W, L), lv, zr, seed, kind, s, free, along_x); K.move = f
    for b in K.b.values(): b.move = f
    for a in K.anchors:
        if 'at' in a: a['at'] = [round(float(v), 3) for v in f(np.array([a['at']], float))[0]]
    return K


def divide(V, F, loc, rnd, move, slack=.009, most=3.):
    """Halve the edges that would cut a corner of the movement by more than slack, keeping neighbouring triangles joined."""
    done = []; Y = move(V)
    for _ in range(6):  # slivers along a kink would go on for ever; stopping between two passes leaves no gaps
        if not len(F): break
        E = np.stack([F, np.roll(F, -1, 1)], -1); ln = np.linalg.norm(V[E[..., 0]] - V[E[..., 1]], axis=-1); cut = ln > most; i, j = np.nonzero((ln > .7) & ~cut); u, inv = np.unique(E[i, j].min(1).astype(np.int64) * len(V) + E[i, j].max(1), return_inverse=True); a, b = u // len(V), u % len(V); cut[i, j] = (np.linalg.norm(move((V[a] + V[b]) / 2) - (Y[a] + Y[b]) / 2, axis=1) > slack)[inv]; any_ = cut.any(1); done.append(F[~any_]); F, E, cut = F[any_], E[any_], cut[any_]
        if not len(F): break
        n = len(V); e = np.sort(E, -1).astype(np.int64); key = e[..., 0] * n + e[..., 1]; u, inv = np.unique(key[cut], return_inverse=True); a, b = u // n, u % n; mid = np.zeros(cut.shape, int); mid[cut] = n + inv
        M = (V[a] + V[b]) / 2; V = np.concatenate([V, M]); Y = np.concatenate([Y, move(M)]); loc = np.concatenate([loc, (loc[a] + loc[b]) / 2]); rnd = np.concatenate([rnd, rnd[a]]); c = cut.sum(1); out = []
        k = c == 3; f, m = F[k], mid[k]; out += [np.stack(t, 1) for t in ((f[:, 0], m[:, 0], m[:, 2]), (m[:, 0], f[:, 1], m[:, 1]), (m[:, 2], m[:, 1], f[:, 2]), (m[:, 0], m[:, 1], m[:, 2]))]
        for w, first in ((1, True), (2, False)):
            k = c == w; f, m = F[k], mid[k]; r = np.argmax(cut[k] if first else ~cut[k], 1); i = np.arange(len(f)); g = lambda A, j: A[i, (r + j) % 3]
            if first: out += [np.stack([g(f, 0), g(m, 0), g(f, 2)], 1), np.stack([g(m, 0), g(f, 1), g(f, 2)], 1)]
            else: A, B, C, P, Q = g(f, 0), g(f, 1), g(f, 2), g(m, 1), g(m, 2); out += [np.stack([P, C, Q], 1), np.stack([A, B, P], 1), np.stack([A, P, Q], 1)]
        F = np.concatenate(out)
    else: done.append(F)
    return V, np.concatenate(done), loc, rnd


def turn(f, V, N, P, h=1e-4):
    """Normals after the movement: the inverse transpose of its derivative."""
    J = np.stack([(f(V + d) - P) / h for d in np.eye(3) * h], 2); c = np.stack([np.cross(J[:, :, 1], J[:, :, 2]), np.cross(J[:, :, 2], J[:, :, 0]), np.cross(J[:, :, 0], J[:, :, 1])], 2); n = np.einsum('nij,nj->ni', c, N); return n / np.linalg.norm(n, axis=1)[:, None]
