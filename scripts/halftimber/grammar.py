"""How a region's houses are put together, read off those drawn for it in regions.py.

Every front there is a word of panels, `GwFwG`. Which panels stand side by side in such words, which
end them, how often each comes and how wide a bay is are what wave function collapse needs to write
new ones in the same hand.
"""
import re
from collections import Counter
from functools import lru_cache
from types import SimpleNamespace
import numpy as np
from .collapse import collapse
from .palette import STREET
from .regions import ST, REGIONS
from .walls import WEIGHT

SWAP = str.maketrans('/\\', '\\/')
mirrored = lambda s: s[::-1].translate(SWAP)
weight = lambda s: sum(WEIGHT.get(t, 1.) for t in s)


def grammar():
    """That of the region in use."""
    return learn(next(k for k, v in REGIONS.items() if v.name == ST.name))


@lru_cache(None)
def learn(region):
    st = REGIONS[region]; designs = [*st.town.values(), *st.cottages.values()]; fronts = [(d, f) for d in designs for f in d.get('front') or ()]
    words = [f for _, f in fronts] + [*st.hall, st.gate, st.side[0] + st.side[1:-1] * 2 + st.side[-1]] + [d['gfront'] for d in designs if d.get('gfront') and not d.get('farm')]
    pairs, first, mid = set(), Counter(), Counter()
    for s in words + [mirrored(s) for s in words]:
        s = s.replace(' ', '')
        if s[0] not in 'od': first[s[0]] += 1
        for run in re.split('[od]', s): pairs |= set(zip(run, run[1:]))
        mid.update(t for t in s[1:-1] if t not in 'od')
    panels = sorted({*first, *mid, 'w'}); own = [designs[i] for i in range(len(st.town))]
    follow = np.array([[(a, b) in pairs for b in panels] for a in panels]); window = np.array([p in 'wb' for p in panels]); wide = np.array([weight(p) for p in panels])
    mirror = np.array([[b == mirrored(a) for b in panels] for a in panels]); grounds = Counter(d['ground'] for d in own)
    return SimpleNamespace(panels=panels, follow=follow, window=window, mirror=mirror,
        above=(window[:, None] == window[None]) & (abs(wide[:, None] - wide[None]) < .3),  # windows over windows, posts about over posts
        first=np.array([float(first[p]) for p in panels]), mid=np.array([mid[p] ** .6 for p in panels]), end=max((p for p in first if p not in 'wb'), key=first.get),
        unit=float(np.median([(d['L'] if d.get('eaves') else d['W']) / weight(f.replace(' ', '')) for d, f in fronts])),
        timbers=[d.get('timber') or st.timber for d in own], shutters=[d.get('shut') for d in own],
        grounds={g: max(3.3 * grounds[g] / len(own), .05 * (g == 'stone')) for g in ('stone', 'plaster', 'timber')},
        colours=STREET if region == 'franken' else st.plasters)


def facade(n, floors, rng, busy=1.):
    """Bays of each upper storey, lowest first, of n panels: as the region sets them side by side,
    windows over windows, and each storey mirroring itself. busy: how much windows are liked."""
    g = grammar(); like = np.where(g.window, busy, 1.); W, L = [], []; at = lambda f, i: f * n + i
    for f in range(floors):
        for i in range(n):
            w = (g.mid if 0 < i < n - 1 else g.first + 0.) * like
            if n < 3: w = np.where(g.window, g.mid * busy, 0.)
            if 2 * i == n - 1: w = w * g.mirror.diagonal()  # the middle panel is its own mirror image
            if i >= (n + 1) // 2: w = (w > 0) | (w @ g.mirror > 0)  # follows from the other half
            W.append(w)
            if i: L.append((at(f, i - 1), at(f, i), g.follow | (g.window[:, None] & g.window[None]) if n < 3 else g.follow))
            if f: L.append((at(f - 1, i), at(f, i), g.above))
            if i < n - 1 - i: L.append((at(f, i), at(f, n - 1 - i), g.mirror))
    got = collapse(W, L, rng)
    return None if got is None else [''.join(g.panels[q] for q in got[f * n:(f + 1) * n]) for f in range(floors)]


def fitted(w, floors, rng, busy=1.):
    """A facade for a wall w wide, of as many panels as come nearest the region's own widths."""
    target = w / grammar().unit; off = lambda q: max(-np.log(q), 1.5 * np.log(q))  # bays rather wide than squeezed
    got = [facade(n, floors, rng, busy) for n in range(max(1, round(target / 1.5)), max(1, round(target / .88)) + 1) for _ in range(3)]
    fit = [(max(off(weight(s) / target) for s in f), f) for f in got if f and all(3 * sum(t in 'wb' for t in s) >= len(s) for s in f)]
    good = [f for q, f in fit if q < min(fit)[0] + .1]; return good[int(rng.integers(len(good)))] if good else ['w'] * floors


def blank(w):
    """Panels of a wall without windows."""
    g = grammar(); n = max(2, round(w / g.unit)); return g.end + '.' * (n - 2) + mirrored(g.end)
