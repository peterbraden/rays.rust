"""The land as a village finds it: heights, water, and what follows from them. And lands to try it on."""
import math
import numpy as np
from scipy import ndimage

smooth = lambda t: (lambda q: q * q * (3 - 2 * q))(np.clip(t, 0, 1))


class Land:
    """A square of `z` heights, `cell` metres apart, and which of it is water."""
    def __init__(self, z, cell, water):
        self.z, self.cell, self.water = np.asarray(z, float), float(cell), np.asarray(water, bool)
        self.n = len(self.z)
        self.size = (self.n - 1) * self.cell
        gy, gx = np.gradient(ndimage.gaussian_filter(self.z, 1.), self.cell)
        self.gx, self.gy, self.slope = gx, gy, np.hypot(gx, gy)
        if self.water.any():
            self.shore, (i, j) = ndimage.distance_transform_edt(~self.water, return_indices=True)
            self.shore = self.shore * self.cell  # metres to the water
            self.above = self.z - self.z[i, j]  # height above the water nearest
            self.out = ndimage.distance_transform_edt(self.water) * self.cell  # metres out from the bank
        else:
            self.shore, self.above, self.out = np.full_like(self.z, 1e4), np.full_like(self.z, 1e3), np.zeros_like(self.z)
        # How far it stands over the country about it; and how far it leans to the noon sun (south).
        self.prominence = self.z - ndimage.uniform_filter(self.z, int(420 / self.cell), mode='nearest')
        self.sun = gy / np.sqrt(1 + self.slope ** 2)

    def at(self, field, x, y):
        """A field at points, interpolated."""
        return ndimage.map_coordinates(field, [np.ravel(y) / self.cell, np.ravel(x) / self.cell], order=1, mode='nearest').reshape(np.shape(x))

    def height(self, x, y):
        return self.at(self.z, x, y)

    def finer(self, cell):
        """The same land on a finer grid."""
        n = int(round(self.size / cell)) + 1
        at = np.mgrid[:n, :n] * cell / self.cell
        return Land(ndimage.map_coordinates(self.z, at, order=3, mode='nearest'), cell, ndimage.map_coordinates(self.water.astype(float), at, order=1, mode='nearest') > .5)


def surveyed(A, spacing, cell=4.):
    """A landscape's `survey` (north row first: height, water's level or NaN, colour) as land to
    plan on, `cell` metres apart."""
    A = A[::-1].astype(float); k = max(1, int(round(cell / spacing))); wet = ~np.isnan(A[..., 1]); z = np.where(wet, A[..., 1], A[..., 0]); mean = lambda f: ndimage.uniform_filter(f, k, mode='nearest')[::k, ::k]
    return Land(mean(z), k * spacing, mean(wet.astype(float)) > .5)


def noise(x, y, scale, rng, octaves=4, gain=.45):
    """Smooth noise of about -1 to 1."""
    out = 0.
    for k in range(octaves):
        g = rng.uniform(-1, 1, (64, 64))
        out = out + gain ** k * ndimage.map_coordinates(g, [y / scale * 2 ** k + 7, x / scale * 2 ** k + 7], order=3, mode='wrap')
    return out


def grid(size, cell):
    at = np.arange(int(size / cell) + 1) * cell
    return np.meshgrid(at, at)


def valley(seed, size=1000., cell=4.):
    """A river in a flood plain between terraces and hills."""
    rng = np.random.default_rng([seed, 1])
    x, y = grid(size, cell)
    a, b = rng.uniform(0, 6.3, 2)
    course = size * .47 + 75 * np.sin(x / 190 + a) + 28 * np.sin(x / 83 + b)
    lean = 75 / 190 * np.cos(x / 190 + a) + 28 / 83 * np.cos(x / 83 + b)
    d = np.abs(y - course) / np.sqrt(1 + lean ** 2)
    side = np.where(y > course, 1.25, .8)
    z = 20 + .004 * (size - x) + 1.1 * smooth((d - 5) / 4) + 3.2 * smooth((d - 38 - 14 * np.sin(x / 130 + b)) / 26) + side * 78 * smooth((d - 90) / 420) ** 1.15
    z = z + noise(x, y, 170, rng) * (1.2 + 13 * smooth((d - 90) / 180))
    return Land(z, cell, d < 5.5)


def lake(seed, size=1000., cell=4.):
    """A steep shore with a few easier shelves, ravines between them, over a lake."""
    rng = np.random.default_rng([seed, 2])
    x, y = grid(size, cell)
    a, b = rng.uniform(0, 6.3, 2)
    shore = 300 + 48 * np.sin(x / 170 + a) + 17 * np.sin(x / 61 + b)
    d = y - shore
    steep = .36 + .12 * np.sin(x / 210 + b)
    z = np.where(d > 0, 1.6 * smooth(d / 7) + .1 * np.minimum(d, 24) + steep * np.maximum(d - 24, 0) * (1 - .00035 * np.maximum(d, 0)), -.25 * np.minimum(-d, 90))
    for at, wide, drop in ((70 + rng.uniform(-14, 14), 30, .6), (165 + rng.uniform(-20, 20), 42, .6)):  # shelves, where it is less steep for a while
        z = z - drop * steep * wide * smooth((d - at) / wide) * (.6 + .4 * np.sin(x / 120 + at))
    z = z + noise(x, y, 120, rng) * 7 * smooth(d / 120)
    return Land(z, cell, d < 0)


def hill(seed, size=1000., cell=4.):
    """A long hill with a narrow top over rolling country, a brook at its foot."""
    rng = np.random.default_rng([seed, 3])
    x, y = grid(size, cell)
    t, c = rng.uniform(0, np.pi), size / 2
    u, v = (x - c) * math.cos(t) + (y - c) * math.sin(t), -(x - c) * math.sin(t) + (y - c) * math.cos(t)
    v = v + 26 * np.sin(u / 110 + seed)
    r = np.hypot(u / 1.9, v)
    z = 40 + 62 * (1 - smooth((r - 38) / 190)) + noise(x, y, 190, rng) * 11
    course = size * .1 + 22 * np.sin(x / 120 + seed)
    d = np.abs(y - course)
    z = z * smooth((d + 30) / 130) + 24 * (1 - smooth((d + 30) / 130)) - 1.4 * (1 - smooth((d - 2) / 4))
    return Land(z, cell, d < 2.5)


LANDS = dict(valley=valley, lake=lake, hill=hill)
