"""The land made fit to live on, and no more: ways cut and filled across their width, the square and
the churchyard levelled, and the slope left as it was between the houses."""
import numpy as np
from scipy import ndimage
from .grow import PATH, WIDTH, inside
from .land import smooth
from .lanes import along, resample


class Ground:
    """Heights on a grid `cell` metres apart about the village's middle; `plan` has its place on the land,
    `bed` the land's heights in full, under its water too, `spacing` metres apart."""
    def __init__(s, plan, half, bed, spacing, cell=.75):
        s.plan, s.half, s.cell = plan, half, cell; land = plan.land; c = plan.centre; n = int(round(2 * half / cell)) + 1; s.n = n
        at = np.arange(n) * cell - half; s.x, s.y = np.meshgrid(at, at); s.natural = ndimage.map_coordinates(bed, [(s.y + c[1]) / spacing, (s.x + c[0]) / spacing], order=1, mode='nearest'); s.z = s.natural.copy()
        s.wet = ndimage.map_coordinates(land.water.astype(float), [(s.y + c[1]) / land.cell, (s.x + c[0]) / land.cell], order=1, mode='nearest') > .5
        s.ways = []  # each way about the middle, a point a metre, with its height
        for w in plan.ways:
            P = resample(w.P, 1.); far = np.interp(along(P), along(w.P), w.far); k = np.flatnonzero(np.abs(P - c).max(1) < half + 8)
            if len(k) < 4: continue
            k = np.arange(k[0], k[-1] + 1); P = P[k]; wet = land.at(land.water.astype(float), *P.T) > .3; z = land.height(*P.T)
            if wet.any(): dry = np.flatnonzero(~wet); z = np.interp(np.arange(len(z)), dry, z[dry]) if len(dry) else z  # over a bridge
            s.ways.append([w, P - c, ndimage.gaussian_filter1d(z, 5., mode='nearest'), wet, far[k]])
        for _ in range(3): s.meet()
        s.room = np.full((n, n), 1e3); pull = np.zeros((n, n)); target = s.z.copy()
        for kind in sorted(WIDTH, key=WIDTH.get):  # the wider over the narrower
            mine = [q for q in s.ways if q[0].kind == kind]
            if not mine: continue
            P = np.concatenate([q[1] for q in mine]); Z = np.concatenate([q[2] for q in mine]); d, at = s.near(P); edge = d - WIDTH[kind] / 2; w = 1 - smooth((edge - .5) / (1.2 if kind == PATH else 2.4))
            target = target * (1 - w) + Z[at] * w; pull = np.maximum(pull, w); s.room = np.minimum(s.room, edge)
        # Where ways of different heights meet, one runs into the other.
        soft = ndimage.gaussian_filter(target, 1.4 / cell); s.z = np.where(pull > 0, s.natural * (1 - pull) + (target * .25 + soft * .75) * pull, s.natural)
        if plan.square is not None:
            Q = plan.square - c; m = inside(Q, s.x, s.y); A = np.stack([s.x[m], s.y[m], np.ones(m.sum())], 1); fit = np.linalg.lstsq(A, s.z[m], rcond=None)[0]; fit[:2] *= min(1., .05 / max(np.hypot(*fit[:2]), 1e-9)); fit[2] = (s.z[m] - A[:, :2] @ fit[:2]).mean()
            off = ndimage.distance_transform_edt(~m) * cell; w = 1 - smooth((off - .3) / 6.); s.z = s.z * (1 - w) + (fit[0] * s.x + fit[1] * s.y + fit[2]) * w; s.room = np.minimum(s.room, np.where(m, -1, off))
        if plan.church:
            p = plan.church[0] - c; d = np.hypot(s.x - p[0], s.y - p[1]); z0 = float(s.at(s.natural, *p)) + .3; w = 1 - smooth((d - 13.5) / 5.5); w = w * smooth((s.room + .2) / 1.5); s.z = s.z * (1 - w) + z0 * w; s.church = z0
        s.z = np.where(s.wet, s.natural, s.z); s.lived = s.z.copy()

    def near(s, P):
        """How far each point of the grid is from the nearest of these, and which that is."""
        q = np.round((P + s.half) / s.cell).astype(int); ok = ((q >= 0) & (q < s.n)).all(1); q, which = q[ok], np.flatnonzero(ok)
        m = np.ones((s.n, s.n), bool); ids = np.zeros((s.n, s.n), int); m[q[:, 1], q[:, 0]] = False; ids[q[:, 1], q[:, 0]] = which; d, (i, j) = ndimage.distance_transform_edt(m, return_indices=True); return d * s.cell, ids[i, j]

    def meet(s):
        """Bring the ends of the ways to the heights of those they leave."""
        for k, q in enumerate(s.ways):
            for e in (0, -1):
                best = min(((np.hypot(*(o[1] - q[1][e]).T).min(), i) for i, o in enumerate(s.ways) if i != k), default=(9, 0))
                if best[0] > 3: continue
                o = s.ways[best[1]]; z = o[2][np.hypot(*(o[1] - q[1][e]).T).argmin()]; t = np.arange(len(q[2])); t = t if e == 0 else t[::-1]; q[2] = q[2] + (z - q[2][e]) * (1 - smooth(t / min(24., max(len(t) - 1, 1)))) * (1 if k > best[1] else .5)

    def at(s, f, x, y):
        x, y = np.asarray(x, float), np.asarray(y, float); return ndimage.map_coordinates(f, [(y.ravel() + s.half) / s.cell, (x.ravel() + s.half) / s.cell], order=1, mode='nearest').reshape(x.shape)

    # What the builders of halftimber ask of their terrain.
    def base(s, x, y): return s.at(s.lived, x, y)
    h = ground = base

    def dig(s, boxes):
        """Clear the slope out of the houses' ground floors: (corners, height) each."""
        for Q, z in boxes:
            lo, hi = ((Q.min(0) + s.half) / s.cell).astype(int).clip(0), ((Q.max(0) + s.half) / s.cell).astype(int) + 2; b = np.s_[lo[1]:hi[1], lo[0]:hi[0]]; x, y = s.x[b], s.y[b]; m = np.full(x.shape, 9.)
            for (ax, ay), (bx, by) in zip(Q, np.roll(Q, -1, 0)): L = np.hypot(bx - ax, by - ay); m = np.minimum(m, ((bx - ax) * (y - ay) - (by - ay) * (x - ax)) / L)
            w = smooth((m - .1) / .5); s.z[b] = np.minimum(s.z[b], s.z[b] * (1 - w) + (z - .15) * w)
