"""The mill: on the village's own bank of a stream, its wheel in a race dug along its wall.

`site` chooses the ground on the land's grid, for the plan to keep clear; `stand` finds where the bank
there takes the building, on the survey itself; `build` raises it."""
import math
import numpy as np
from scipy import ndimage
from halftimber import props as pr
from halftimber.buildings import mill
from halftimber.layout import Box
from halftimber.mesh import FINE, Kit, frame
from halftimber.rng import seed
from halftimber.settle import age
from .land import smooth

DEEP, LONG = 8.2, 11.  # the building: back from the water, and along it
OFF = .95  # from the wall to the middle of the wheel
DOOR = 2.6  # from its front to the end of its lane
AXLE, DIP = 1.75, .95  # the axle over the water, and the race's bed under it


def running(land, lake=30., long=10.):
    """Where the water runs: what is no lake, and many times as long as it is wide (a pond isn't)."""
    wide = ndimage.binary_dilation(land.out > lake, iterations=int(lake / land.cell) + 2); water = land.water & ~wide
    at, n = ndimage.label(water, np.ones((3, 3))); out = np.zeros_like(water)
    for k in range(1, n + 1):
        m = at == k; w = 2 * float(land.out[m].max())
        if m.sum() * land.cell ** 2 > long * w * w: out |= m
    return out


def site(land, run, p):
    """Where a mill reached at `p` stands on the bank beyond it: its middle, and the way to the water."""
    off = ndimage.gaussian_filter(ndimage.distance_transform_edt(~run) * land.cell, 1.5); gy, gx = np.gradient(off); r = -np.array([float(land.at(gx, *p)), float(land.at(gy, *p))])
    if np.hypot(*r) < 1e-6: return None
    r = r / np.hypot(*r); d = float(land.at(ndimage.distance_transform_edt(~run) * land.cell, *p)); return p + r * (d - DEEP / 2 - .5), r


def front(M, r):
    """Before its door, where the lane ends."""
    return M - r * (DEEP / 2 + DOOR)


def stand(M, r, level, bed, spacing, reach=9):
    """The mill's place on the survey, near where the plan has it: the wheel all in the water, the wall
    along the bank and the house on dry land. None if the bank there has no such place. In metres from
    the survey's corner; `level` is the water's height (NaN where dry), `bed` the ground's."""
    k = 34; i, j = np.round(M[::-1] / spacing).astype(int); n = int(k / spacing); lo = np.maximum([i - n, j - n], 0); box = np.s_[lo[0]:i + n + 1, lo[1]:j + n + 1]; wet = np.isfinite(level[box])
    if not wet.any() or wet.all(): return None
    dry = (ndimage.distance_transform_edt(~wet) - ndimage.distance_transform_edt(wet)) * spacing  # less than 0 in the water
    at = lambda f, q: ndimage.map_coordinates(f, [q[..., 1] / spacing - lo[0], q[..., 0] / spacing - lo[1]], order=1, mode='nearest'); best = None
    along, across = np.linspace(-.5, .5, 7), np.linspace(0, 1, 6)
    for turn in np.radians(np.arange(-40, 41, 8)):
        q = np.array([r[0] * math.cos(turn) - r[1] * math.sin(turn), r[0] * math.sin(turn) + r[1] * math.cos(turn)]); v = np.array([-q[1], q[0]])
        for a in np.arange(-reach, reach + .1, 1.5):
            for b in np.arange(-reach, reach + .1, .5):
                C = M + v * a + q * b; W = C + q * DEEP / 2
                wheel = at(dry, W + q * np.array([.3, OFF, 1.7])[:, None, None] + v * (along * 6.)[:, None]); wall = at(dry, W + v * (along * LONG)[:, None]); floor = W - q * (across[1:, None, None] * (DEEP + 2)) + v * (along * LONG)[:, None]
                z = at(bed[box], floor); cost = 4. * np.maximum(wheel + .6, 0).mean() + .8 * np.abs(wall).mean() + 3. * np.maximum(.3 - at(dry, floor), 0).mean() + .5 * np.ptp(z) + .05 * (abs(a) + abs(b)) + .6 * abs(turn)
                if best is None or cost < best[0]: best = (cost, C, q, float(wheel.max()), float((at(dry, floor) > 0).mean()))
    if best[3] > .2 or best[4] < .85: return None
    near = level[box][np.hypot(*(np.stack(np.meshgrid(np.arange(wet.shape[1]), np.arange(wet.shape[0])), -1) + lo[::-1] - best[1] / spacing).transpose(2, 0, 1)) * spacing < 14]
    return best[1], best[2], float(np.nanmedian(near))


def box(C, r):
    """The building's outline, about the village's middle: `r` its first axis, towards the water."""
    return Box(C, r, DEEP / 2, LONG / 2)


def prepare(G, C, r, level):
    """Level a yard for it over the water, and dig its race; the height of its floor."""
    b = box(C, r); z = max(float(G.base(*front(C, r))), level + 1.1); q = np.stack([G.x - C[0], G.y - C[1]], -1); x, y = q @ r, q @ b.v
    w = (1 - smooth((b.dist(G.x, G.y) - 2.5) / 5.)) * (1 - smooth((x - DEEP / 2 + .4) / .5)); w = np.where(G.wet, 0, w * smooth((G.room + 1.5) / 3.)); G.z = G.z * (1 - w) + z * w
    race = (1 - smooth((np.abs(x - DEEP / 2 - OFF) - .9) / .7)) * (1 - smooth((np.abs(y) - 3.4) / 3.)); G.z = np.minimum(G.z, G.z * (1 - race) + (level - DIP) * race); G.lived = G.z.copy(); return z


def build(C, r, level, z, kits, place):
    """The mill, its wheel, and the trestle that bears the axle's outer end; `place` puts a kit in the world."""
    found = z - level + DIP + .5
    for e, fine in (('', True), ('~', False)): FINE[0] = fine; seed(209); kits['Mill' + e] = K = mill(found); age(K, 209, 'timber', .6); u = -r; v = np.array([-u[1], u[0]]); place('Mill' + e, (*(C - v * LONG / 2), z), math.atan2(u[1], u[0]), True)
    FINE[0] = True; seed(210); W = C + r * (DEEP / 2 + OFF); turn = math.atan2(-r[1], -r[0]) - math.pi / 2; K = kits['MillWheel'] = Kit(); pr.mill_wheel(K); place('MillWheel', (*W, level + AXLE), turn, False)
    K = kits['MillRace'] = Kit(); low = -AXLE - DIP - .4; F = frame((0, -.86, 0), (1, 0, 0), (0, -1, 0))  # outside the wheel, across its axle
    for s in (-1, 1): K.path('timber', F, [(s * .95, low), (s * .28, -.2)], .2, -.1, .1, wob=0)
    K.path('timber', F, [(-.6, -.26), (.6, -.26)], .2, -.1, .1, wob=0); K.path('timber', F, [(-.85, -AXLE + .5), (.85, -AXLE + .5)], .14, -.06, .06, wob=0)
    for s in (-1, 1):  # and a gate in the race at either end, its board up
        for y in (.62, -.86): K.path('timber', frame((s * 3.3, y, 0), (1, 0, 0), (0, -1, 0)), [(0, low), (0, -AXLE + 1.5)], .18, -.09, .09, wob=0)
        E = frame((s * 3.3, .62, 0), (0, -1, 0), (-1, 0, 0)); K.path('timber', E, [(-.15, -AXLE + 1.45), (1.63, -AXLE + 1.45)], .18, -.09, .09, wob=0); K.prism('wood', [(.1, -AXLE + .35), (1.38, -AXLE + .35), (1.38, -AXLE + 1.05), (.1, -AXLE + 1.05)], -.03, .03, E)
    place('MillRace', (*W, level + AXLE), turn, False)
