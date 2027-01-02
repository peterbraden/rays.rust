"""Lake fronts by wave function collapse: another quay for each seed.

A row along the water is cut into plots. Each plot's house has slots for its portico, three storeys
(the third may be sky), its roof and its colours, and `collapse` fills them all together. What may
stand on what is learnt from the fronts written by hand (`hillside.RIVA` and `COLLE`): which kinds
of storey with which balconies follow one another, and which end a wall. Windows keep to the bays
of the storey below. Across a party wall first floors, loggias and colours differ, and one house in
the row at most has an altana. The houses themselves are `lakes.townhouse`'s.
"""
from collections import Counter, namedtuple
import numpy as np
from . import hillside, lakes
from .collapse import collapse
from .lakeside import BRICK, BROWN, CREAM, GREEN, GREY, SIENNA, SKY, WHITE

Storey = namedtuple('Storey', 'kind n balcony hood')
SKYWARD = Storey('sky', 0, None, 'frame')
Portico = namedtuple('Portico', 'arches support')
PLOTS = {2: (5.8, 8.2), 3: (9., 10.6), 4: (11.4, 12.6), 5: (13.8, 14.6)}  # arches: widths
BAYS = dict(windows=(2.5, 3.8), french=(2.5, 3.8), small=(2.5, 3.8), loggia=(1.8, 2.5))  # metres to an opening
FRIEZE = 3.35  # a storey's least height for a frieze over its windows
PALACE = 11.  # from this width a front has a palace's pediments
LEVELS = 3
COLOURS = [(w, CREAM if w in (BRICK, SIENNA) else WHITE, s) for w in (*hillside.WALLS, SKY) for s in ((GREY,) if w == SKY else (BROWN, GREEN))]


def learn():
    """From the fronts written by hand: how often each storey (kind, balcony) follows another, None
    standing for the ground below the first and the sky over the last; and how often porticoes of so
    many arches have piers or columns."""
    follow, support = Counter(), Counter()
    specs = [v[-1](None) for v in hillside.RIVA.values()] + [v[-1](3.) for v in hillside.COLLE.values()]
    for s in specs:
        kinds = [None] + [(f['kind'], f.get('balcony')) for f in s['floors']] + [None]
        follow.update(zip(kinds, kinds[1:]))
        if s.get('arches'): support[min(s['arches'], 4), s.get('support', 'pier')] += 1
    return follow, support


def plots(total, rng):
    """Arches and width of each house of a row `total` long: one of them a palace, no two neighbours
    alike in width."""
    while True:
        n = [int(rng.choice((4, 5), p=(.4, .6)))]
        while sum(np.mean(PLOTS[a]) for a in n) < total - 3: n.append(int(rng.choice((2, 3), p=(.76, .24))))
        n = [n[i] for i in rng.permutation(len(n))]; w = np.array([rng.uniform(*PLOTS[a]) for a in n]); k = total / w.sum(); w *= k
        if abs(k - 1) < .03 and not np.argmax(n) in (0, len(n) - 1) and (abs(np.diff(w)) > .5).all() and not any(a == b == c for a, b, c in zip(n, n[1:], n[2:])): return n, w


def arches(w):
    """As many arches as a front of width w takes."""
    return min(PLOTS, key=lambda a: max(PLOTS[a][0] - w, w - PLOTS[a][1], 0))


def key(s): return None if s == SKYWARD else (s.kind, s.balcony)


def design(widths, touching, rng, first=None):
    """A front for each width. touching[i]: whether house i has a party wall with i + 1; first: the
    heights their first floors must have, for a back door above to meet a lane, or None for those
    that may choose. Returns for each what
    `lakes.townhouse` takes, and its (wall, trim, shutters)."""
    follow, support = learn(); shore = {v[1] for v in hillside.RIVA.values()}; m = len(widths); pairs = [i for i in range(m - 1) if touching[i]]
    storeys = [SKYWARD] + [Storey(k, n, b, h) for k, b in sorted({x for p in follow for x in p if x}, key=str) for n in range(2, 8)
                           for h in (('frame', 'hood', 'triangle', 'segment') if k in ('windows', 'french') else ('frame',))]
    porticoes = [Portico(a, s) for a in PLOTS for s in ('pier', 'column')]
    fits = lambda s, w: BAYS[s.kind][0] <= w / s.n <= BAYS[s.kind][1]

    def weigh(s, level, w, back):
        if s == SKYWARD: return 0. if level < 2 else 1.6 if w < PALACE else .4
        if not fits(s, w) or s.balcony == 'mid' and s.n % 2 == 0 or level == 0 and not follow[None, key(s)]: return 0.
        if level == 2 and not follow[key(s), None] or level == 1 and back and s.kind == 'small': return 0.  # its back door needs the height
        grand = w >= PALACE; hood = dict(frame=1., hood=.0 if grand else .7, triangle=1.5 * grand, segment=1. * grand)[s.hood] if level == 0 else dict(frame=1., hood=0., triangle=0., segment=1. * grand)[s.hood] if level == 1 else s.hood == 'frame'
        # a loggia is what these fronts are known for, and few of the hand's have one
        return hood * (sum(c for (_, b), c in follow.items() if b == key(s)) + 1) * (3. if s.kind == 'loggia' else 1.)

    over = lambda a, b: bool(a == b == SKYWARD or a != SKYWARD and follow[key(a), key(b)] and (b == SKYWARD or b.kind == 'loggia' and b.n > a.n or b.kind != 'loggia' and b.n == a.n))
    stands = lambda p, s: 0 <= s.n - p.arches <= 1
    differ = lambda a, b: a[0] != b[0] or a[2:] != b[2:]
    table = lambda A, B, ok: np.array([[ok(a, b) for b in B] for a in A])
    beside = [table(storeys, storeys, differ)] + [table(storeys, storeys, lambda a, b: not (a.kind == b.kind == 'loggia' or a.kind == b.kind == 'small' or a.balcony and a.balcony == b.balcony))] * 2
    up, base = table(storeys, storeys, over), table(porticoes, storeys, stands); paint = table(COLOURS, COLOURS, lambda a, b: a[0] != b[0]); lone = np.array([[1, 1], [1, 0]], bool)
    at = lambda i, k: 6 * i + k  # slots of house i: portico, storeys, roof, colours
    weights, links = [], []
    for i, w in enumerate(widths):
        a = arches(w); weights += [[(support[min(a, 4), p.support] + .5) * (p.arches == a) for p in porticoes], *([weigh(s, k, w, first and first[i]) for s in storeys] for k in range(LEVELS)), [1., 0. if w < 9. else .5 if w < PALACE else 2.], [(1. if c[2] != GREEN else .6) * (1. if c[0] in shore else .3) for c in COLOURS]]
        links += [(at(i, 0), at(i, 1), base), (at(i, 1), at(i, 2), up), (at(i, 2), at(i, 3), up)] + [(at(i, 4), at(j, 4), lone) for j in range(i)]
        links += [(at(j, 5), at(i, 5), paint) for j in range(max(0, i - 2), i)]
    for i in pairs: links += [(at(i, 1 + k), at(i + 1, 1 + k), beside[k]) for k in range(LEVELS)]
    for _ in range(400):
        T = collapse(weights, links, rng)
        if T is None: raise ValueError('no row of fronts fits')
        rows = [[storeys[T[at(i, k)]] for k in (1, 2, 3)] for i in range(m)]; kinds = [{s.kind for s in r} for r in rows]
        if sum('loggia' in k for k in kinds) >= max(1, m // 5) and sum('french' in k for k in kinds) >= m // 3: break
    out = []
    for i, w in enumerate(widths):
        p = porticoes[T[at(i, 0)]]; f = [s for s in rows[i] if s != SKYWARD]; altana = bool(T[at(i, 4)])
        plain = [k for k, s in enumerate(f[:-1]) if s.kind in ('windows', 'french') and s.hood == 'frame' and not f[k + 1].balcony and (k or not first or not first[i] or first[i] > FRIEZE)]
        decor = int(rng.choice(plain)) if plain and not (out and out[-1][0]['decor'] is not None) and rng.random() < .75 else None
        for more in np.linspace(0, .6, 60):  # the eaves of neighbours are never level: if chance won't part them, taller storeys do
            floors = [dict(kind=s.kind, n=s.n, h=first[i] if first and first[i] and not k else max(height(s, k, f[k + 1] if k + 1 < len(f) else None, w, rng), FRIEZE * (k == decor)) + more * (s.kind != 'small'), balcony=s.balcony, hood=s.hood) for k, s in enumerate(f)]; top = sum(q['h'] for q in floors)
            if not out or not touching[i - 1] or abs(top - sum(q['h'] for q in out[-1][0]['floors'])) > .35: break
        chim = (.17, .83) if altana or w > PALACE else (.3, .8) if w > 9.5 else (float(rng.choice((.2, .3, .5, .7))),)
        out.append((dict(arches=p.arches, support=p.support, low=float(rng.uniform(.88, 1.)), floors=floors, decor=decor, chim=chim, altana=altana, pitch=float(rng.uniform(21, 24))), COLOURS[T[at(i, 5)]]))
    return out


def height(s, level, above, w, rng):
    """A storey's height: the first is the noblest, and under a balcony there is room for its corbels."""
    lo, hi = dict(loggia=(2.8, 3.1), small=(1.7, 2.), french=(3.3, 3.6), windows=(3., 3.3))[s.kind]; h = rng.uniform(lo, hi)
    if level == 0 and s.kind != 'small': h += .5 if w >= PALACE else .1
    if s.hood != 'frame': h = max(h, dict(hood=3.4, triangle=4.1, segment=3.7)[s.hood])
    return float(max(h, 3.4) if above and above.balcony else h)


def row(total, sd):
    """A row of houses wall to wall, `total` long: a list of (width, townhouse's arguments, colours)."""
    rng = np.random.default_rng(sd); _, w = plots(total, rng); return [(float(a), *d) for a, d in zip(w, design(w, [True] * len(w), rng))]


def houses(total, sd):
    """The same as designs for `lakeside.build`: (seed, maker, wall, trim, shutters) by name."""
    R = row(total, sd); return {f'Casa{i + 1}': (1000 + 50 * sd + i, lambda w=w, d=d, side=(i == 0, i == len(R) - 1): lakes.townhouse(W=w, side=side, **d), *c) for i, (w, d, c) in enumerate(R)}
