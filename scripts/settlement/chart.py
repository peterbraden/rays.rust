"""A village's plan drawn as a map."""
import math
import numpy as np
from PIL import Image, ImageDraw
from scipy import ndimage
from .grow import LANE, PATH, ROAD, STAIRS, WIDTH
from .lanes import resample


def draw(plan, span=440., scale=3, middle=None, over=2):
    """The `span` metres about the village, `scale` pixels to the metre, drawn `over` times finer."""
    land, k = plan.land, scale * over; c = np.array(plan.centre if middle is None else middle, float); c = np.clip(c, span / 2, land.size - span / 2) if span < land.size else np.full(2, land.size / 2); lo = c - span / 2; n = int(span * k)
    at = (np.arange(n) + .5) / k; x, y = np.meshgrid(lo[0] + at, lo[1] + span - at)
    z = ndimage.zoom(land.z, 4, order=3); f = lambda a, order=1: ndimage.map_coordinates(a, [y / land.size * (a.shape[0] - 1), x / land.size * (a.shape[1] - 1)], order=order, mode='nearest')
    h = f(z); gy, gx = np.gradient(h); gx, gy = gx * k, -gy * k
    shade = np.clip((1 - .75 * gx * -1 * .7 - .75 * gy * .7 * 1) / np.sqrt(1 + gx ** 2 + gy ** 2), .45, 1.35)[..., None]
    grass, high, steep = np.array([196, 205, 158.]), np.array([214, 206, 172.]), np.array([176, 168, 140.]); t = np.clip((h - land.z.min()) / np.ptp(land.z), 0, 1)[..., None]
    rgb = grass * (1 - t) + high * t; s = np.clip((np.hypot(gx, gy) - .35) / .4, 0, 1)[..., None]; rgb = (rgb * (1 - s) + steep * s) * (.45 + .55 * shade)
    if plan.gardens is not None:
        g = f(plan.gardens.astype(float), 0).astype(int); edge = np.zeros_like(g, bool); edge[1:] |= g[1:] != g[:-1]; edge[:, 1:] |= g[:, 1:] != g[:, :-1]; edge = ndimage.binary_dilation(edge, iterations=max(1, over // 2))
        tone = np.random.default_rng(1).uniform(-1, 1, (g.max() + 2, 1)); rgb = np.where((g >= 0)[..., None], rgb * .55 + (np.array([150, 180, 110.]) + 12 * tone[g]) * .45, rgb); rgb = np.where((edge & (ndimage.maximum_filter(g, 3) >= 0))[..., None], rgb * .8, rgb)
    for step, dark in ((2.5, .93), (10., .78)):
        q = np.floor(h / step); line = np.zeros_like(q, bool); line[1:] |= q[1:] != q[:-1]; line[:, 1:] |= q[:, 1:] != q[:, :-1]; rgb = np.where(line[..., None], rgb * dark, rgb)
    wet = f(ndimage.zoom(ndimage.gaussian_filter(land.water.astype(float), .8), 4, order=3))[..., None]; deep = np.clip(f(land.out) / 60, 0, 1)[..., None]; rgb = np.where(wet > (.5 if land.out.max() > 30 else .42), np.array([142, 182, 200.]) * (1 - .3 * deep), rgb)
    im = Image.fromarray(np.clip(rgb, 0, 255).astype('u1')); d = ImageDraw.Draw(im); px = lambda P: [(float((p[0] - lo[0]) * k), float((lo[1] + span - p[1]) * k)) for p in np.atleast_2d(P)]

    def stroke(P, w, colour):
        d.line(px(P), fill=colour, width=max(1, int(round(w * k))), joint='curve')
        for q in px(P[[0, -1]]): r = w * k / 2; d.ellipse([q[0] - r, q[1] - r, q[0] + r, q[1] + r], fill=colour)
    for rim in (1.2, 0):
        if plan.square is not None and rim: d.line(px(np.vstack([plan.square, plan.square[:1]])), fill=(120, 105, 85), width=int(1.2 * k))
        for kind, colour in ((PATH, (232, 222, 196)), (LANE, (240, 230, 205)), (ROAD, (250, 238, 205))):
            for w in plan.ways:
                if w.kind == kind: stroke(w.P, WIDTH[kind] + rim, (120, 105, 85) if rim else colour)
    if plan.square is not None: d.polygon(px(plan.square), fill=(250, 238, 205))
    for w in plan.ways:  # steps across where it is steep
        P = resample(w.P, 1.); g = np.abs(np.gradient(ndimage.gaussian_filter1d(land.height(*P.T), 2.))); t = np.gradient(P, axis=0)
        for p, u, q in zip(P, t, g):
            if q > STAIRS and land.at(land.water.astype(float), *p) < .3: v = np.array([-u[1], u[0]]) * WIDTH[w.kind] / 2; d.line(px(np.array([p - v, p + v])), fill=(150, 110, 80), width=max(1, int(k / 5)))
    far = np.array([p.far for p in plan.plots]) if plan.plots else np.zeros(0)
    for p, a in zip(plan.plots, far):
        t = math.exp(-(a / plan.size) ** 2); colour = tuple(int(u * t + v * (1 - t)) for u, v in zip((176, 62, 44), (208, 142, 92))); Q = p.corners; d.polygon(px(Q), fill=colour, outline=(70, 35, 28)); a_, b_ = (Q[0] + Q[3]) / 2, (Q[1] + Q[2]) / 2; d.line(px(np.array([a_, b_])), fill=(110, 48, 36), width=max(1, int(k / 4)))
    if plan.church:
        p, a = plan.church; u = np.array([math.cos(a), math.sin(a)]); v = np.array([-u[1], u[0]]); R = lambda x0, x1, w: px(np.array([p + u * x0 - v * w, p + u * x1 - v * w, p + u * x1 + v * w, p + u * x0 + v * w])); r = 18 * k; q = px(p)[0]
        d.ellipse([q[0] - r, q[1] - r, q[0] + r, q[1] + r], outline=(95, 85, 70), width=max(1, int(k / 2))); d.polygon(R(-11, 11, 4.5), fill=(75, 75, 95), outline=(30, 30, 45)); d.polygon(R(-15.5, -10.5, 2.6), fill=(50, 50, 72), outline=(30, 30, 45))
    for name, p in plan.places.items(): q = px(p)[0]; r = 4.5 * k; d.rectangle([q[0] - r, q[1] - r, q[0] + r, q[1] + r], fill=(60, 90, 130) if name == 'mill' else (90, 75, 60), outline=(30, 30, 45))
    d.line(px(np.array([lo + [12, 12], lo + [62, 12]])), fill=(40, 40, 40), width=int(1.4 * k))  # fifty metres
    return im.resize((n // over,) * 2, Image.LANCZOS)
