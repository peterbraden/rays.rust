#!/usr/bin/env python3
"""Checks of the lazy country: that it is the same country whatever is asked of it first and from
wherever, and that its places and roads are where such things are."""
import math
import sys
import time
import numpy as np
from settlement import country as cn


class Hills:
    """Hills without end, a river every 5 km between them, and streams that join those."""
    def __init__(s): s.meet = [(s.bed(y) , y, 2.) for y in np.arange(-60000., 60000., 3000.)]

    @staticmethod
    def bed(y): return 420 * np.sin(y / 1900.) + 200 * np.sin(y / 700. + 1)

    def window(s, i0, j0, i1, j1):
        y, x = np.mgrid[i0:i1, j0:j1] * cn.CELL; u = (x - s.bed(y) + 2500) % 5000 - 2500; v = (y + 1500) % 3000 - 1500; k = np.floor((x - s.bed(y) + 2500) / 5000)
        hill = 170 * (1 - np.exp(-(np.maximum(np.abs(u) - 350, 0) / 900) ** 2)) * (.75 + .25 * np.sin(x / 1300. + 2 * np.sin(y / 2100.)) * np.cos(y / 1700. + k)); dale = 1 - .8 * np.exp(-(v / 260) ** 2) * (u > 0)
        z = 100 - y * .002 + hill * dale + 6 * np.sin(x / 210.) * np.sin(y / 260.) * (hill > 20) + np.minimum(np.abs(u), 60) * .06
        wide = np.where(np.abs(u) < 14, 12., np.where((np.abs(v) < 13) & (u > 0) & (u < 1900), 3., 0.)); flow = np.where(wide > 5, 8., np.where(wide > 0, 1., 0.)); return z, wide, flow, np.where(wide > 0, z, np.nan), np.ones_like(z, bool)


def told(c, box):
    """All a window holds, to compare: places by kind, roads by where they run in it."""
    places, roads = c.view(*box); x0, y0, x1, y1 = box; q = {}
    for r in roads:
        P = c.points(r); on = ((P >= [x0, y0]) & (P <= [x1, y1])).all(1); q[r.key] = (r.kind, P[on].tobytes(), r.new[on].tobytes(), r.cost)
    return {(k, p.key, tuple(p.p), p.good) for k, p in places}, q


def test_the_country_is_the_same_wherever_it_is_seen_from():
    land = Hills(); near = (-1500., -1500., 1500., 1500.); a = cn.Country(land, 5); t = time.time(); first = told(a, near); took = time.time() - t; alone = dict(a.count)
    b = cn.Country(land, 5)
    for box in ((3000., 2000., 5000., 4000.), (-4000., -500., -1000., 2500.)): b.view(*box)  # come from elsewhere
    assert told(b, near) == first, 'another way there, another country'
    assert told(a, near) == first
    c = cn.Country(land, 6); assert told(c, near)[0] != first[0], 'the seed changes nothing'
    print(f'  {len(first[0])} places, {len(first[1])} roads; alone from {alone["tiles"]} tiles and {alone["routes"]} routes in {took:.0f} s', end='')


def test_places_stand_apart_on_dry_ground_and_roads_reach_them():
    c = cn.Country(Hills(), 5); places, roads = c.view(-2500., -2500., 2500., 2500.)
    for i, (k, p) in enumerate(places):
        for l, q in places[:i]: assert math.dist(p.p, q.p) >= cn.APART[max(k, l)], (k, l, p.p, q.p)
    ends = np.concatenate([c.points(r)[[0, -1]] for r in roads]); assert all(np.hypot(*(ends - p.p).T).min() < cn.CELL for k, p in places), 'a place without a road'
    for r in roads:
        z = np.array([c.window('z', i, j, i + 1, j + 1)[0, 0] for i, j in r.cells]); s = np.concatenate([[0], np.cumsum(np.hypot(*np.diff(c.points(r), axis=0).T))]); g = np.abs(np.diff(z) / np.diff(s)); assert np.percentile(g, 95) < 2.2 * cn.GRADE[r.kind], (r.key, np.percentile(g, 95))
    print(f'  {len(places)} places, {len(roads)} roads', end='')


if __name__ == '__main__':
    bad = 0
    for k, f in list(globals().items()):
        if k.startswith('test_') and (len(sys.argv) < 2 or any(a in k for a in sys.argv[1:])):
            print(k, end=' ', flush=True)
            try: f(); print(' ok')
            except AssertionError as e: bad += 1; print(' FAILED', e)
    sys.exit(bad)
