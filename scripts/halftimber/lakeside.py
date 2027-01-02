"""The lake set: ten designs on a quay."""
import math
from types import SimpleNamespace
import numpy as np
from . import lakes, planting
from .gltf import GLB
from .layout import Box
from .mesh import Builder, Kit
from .settle import age
from .rng import N, R, seed
from .walls import stones

f = dict
WIN, FR, LOG, SM = (lambda h=3.3, **k: f(kind='windows', h=h, **k)), (lambda h=3.6, **k: f(kind='french', h=h, **k)), (lambda h=3.1, **k: f(kind='loggia', h=h, **k)), (lambda h=1.7, **k: f(kind='small', h=h, **k))
OCHRE, ROSE, BRICK, STRAW, SKY, CREAM, SIENNA, WHITE = (.62, .37, .12), (.62, .3, .21), (.44, .135, .075), (.7, .53, .27), (.36, .46, .5), (.72, .63, .46), (.58, .25, .1), (.76, .72, .63)
BROWN, GREEN, GREY = (.13, .065, .035), (.06, .13, .085), (.2, .2, .18)

# design: (seed, maker, wall, trim, shutters)
HOUSES = dict(
    CasaOcra=(7, lambda: lakes.townhouse(W=9.6, arches=3, side=(True, False), floors=[FR(n=3, balcony='mid', hood='hood'), WIN(n=3), SM(n=3)], decor=1), OCHRE, WHITE, BROWN),
    CasaLoggia=(8, lambda: lakes.townhouse(W=7.4, arches=2, support='column', floors=[WIN(n=2, hood='hood'), LOG(n=4)], chim=(.7,)), ROSE, WHITE, BROWN),
    CasaStretta=(9, lambda: lakes.townhouse(W=5.8, arches=2, low=.9, floors=[FR(3.3, n=2, balcony='long'), WIN(3.0, n=2), WIN(2.9, n=2)], chim=(.3,)), BRICK, CREAM, GREEN),
    Palazzo=(10, lambda: lakes.townhouse(W=14.2, arches=5, support='column', floors=[FR(4.2, n=5, balcony='mid', hood='triangle'), WIN(3.7, n=5, hood='segment'), SM(2.0, n=5)], decor=1, chim=(.2, .85), altana=True), STRAW, WHITE, BROWN),
    CasaCeleste=(11, lambda: lakes.townhouse(W=8.2, arches=2, floors=[FR(3.4, n=3, balcony='each'), WIN(3.1, n=3)], chim=(.5,)), SKY, WHITE, GREY),
    CasaCrema=(12, lambda: lakes.townhouse(W=6.6, arches=2, low=.95, floors=[WIN(3.2, n=2, hood='hood'), WIN(3.0, n=2), LOG(2.8, n=3)], chim=(.2,)), CREAM, WHITE, GREEN),
    CasaSiena=(13, lambda: lakes.townhouse(W=10.4, arches=3, side=(False, True), floors=[FR(3.5, n=4, balcony='long'), WIN(3.2, n=4)], decor=0, chim=(.3, .8)), SIENNA, CREAM, BROWN),
    Villa=(14, lakes.villa, (.7, .47, .22), WHITE, GREEN), Romanica=(15, lakes.romanesque, None, None, None), Ballatoio=(16, lakes.gallery_house, (.6, .53, .41), WHITE, BROWN))
TERRACE = 9.
AGES = dict(Villa=('monument', .5), Romanica=('monument', 1.), Palazzo=('masonry', .7))  # kind of movement and its strength
ROW = ('CasaOcra', 'CasaLoggia', 'CasaStretta', 'Palazzo', 'CasaCeleste', 'CasaCrema', 'CasaSiena')


def quay(x0, x1, dep, z=-1.35):
    """Granite quay with a stair into the water and mooring posts."""
    K = Kit(); flat = lambda x, y, zz: (lambda a, b, d=0: np.array([x + a, y + b, zz + d])); front = lambda x, zz: (lambda a, b, d=0: np.array([x + a, -dep - d, zz + b])); s0, s1 = (x0 + x1) / 2 - 3, (x0 + x1) / 2 + 3
    K.box('mortar', (x0, -dep, z - 3), (x1, 0, -.03)); stones(K, flat(x0, -dep + .62, 0), x1 - x0, dep - .75, row=.62, k='paving', ln=(.6, 1.5), d=-.012)
    for a, b in ((x0, s0), (s1, x1)): stones(K, flat(a, -dep - .12, .05), b - a, .72, row=.72, k='granite', ln=(1.2, 2.2), d=0); stones(K, front(a, z - 1), b - a, 1 - z - .02, row=.38, k='gneiss', ln=(.4, 1.0), d=.05)
    for i in range(9): K.box('granite', (s0, -dep - .34 * (i + 1), z - 3), (s1, -dep - .34 * i, -.17 * (i + 1) + .02))
    for x in np.arange(x0 + 3, x1, 6.5):
        if not s0 - .6 < x < s1 + .6: lakes.lathe(K, 'granite', (x, -dep + .35, .04), [(.17, 0), (.15, .1), (.13, .5), (.17, .58), (.17, .66), (.08, .74)], 14)
    return K


def sheet(g, name, mat, x, y, zf, colour):
    X, Y = np.meshgrid(x, y); V = np.stack([X, Y, zf(X, Y)], -1).reshape(-1, 3); w = len(x); i = (np.arange(len(y) - 1)[:, None] * w + np.arange(w - 1)).reshape(-1, 1); b = Builder(mat); b.add(V, np.concatenate([i + [0, 1, w + 1], i + [0, w + 1, w]])); c = colour(V) if callable(colour) else np.tile(colour, (len(V), 1)); g.node(name, None, mesh=g.mesh(name, b, colour=c))


def build(region='ticino', log=lambda *a: None, setting=True, joined=None):
    """joined: a seed for other houses in the row, chosen by wave function collapse (quay.py)."""
    houses, row = HOUSES, ROW
    if joined is not None:
        from . import quay as fronts; new = fronts.houses(62.2, joined); houses = {**new, **{n: d for n, d in HOUSES.items() if n not in ROW}}; row = tuple(new)
    kits, P = {}, SimpleNamespace(placed=[], gardens=[]); g = GLB(); town = g.node('Buildings'); tints = {}
    for n, (sd, make, wall, trim, shut) in houses.items():
        seed(sd); kits[n] = planting.grow(make()); age(kits[n], sd, *AGES.get(n, ('masonry', 1.)), free=(n not in row or n == row[0], n not in row or n == row[-1]), along_x=n != 'Romanica'); log(n); w = wall or WHITE; tints[n] = dict(plaster=w, stucco=trim or WHITE, bugnato=tuple(.93 * c for c in w), persiana=shut or BROWN)
        tints[n] = {k: v for k, v in tints[n].items() if k in kits[n].b}
    def put(n, x, y, z=0., rot=0.):
        K = kits[n]; u = np.array([math.cos(rot), math.sin(rot)]); v = np.array([-u[1], u[0]]); W, D = K.size
        P.placed.append(dict(name=n, model=n, loc=(x, y), z=z, rot=rot, tints=tints[n], box=Box(np.array([x, y]) + v * D / 2, u, W / 2, D / 2))); g.kit(n, K, town, (x, y, z), rot, tints[n])
    total = sum(kits[n].size[0] + .02 for n in row); x = -total / 2
    for n in row: w = kits[n].size[0] + .02; put(n, x + w / 2, 0); x += w
    e = total / 2; put('Romanica', -27, 27, TERRACE); put('Ballatoio', -3, 29, TERRACE, .12); put('Villa', e + 24, 8, .0)
    if setting:
        env = g.node('Setting'); seed(3); log('setting'); g.kit('Quay', quay(-e - 14, e + 44, 9.5), env)
        K = Kit(); K.box('mortar', (-e - 14, 20.05, -1), (e + 6, 20.6, TERRACE)); stones(K, lambda a, b, d=0: np.array([-e - 14 + a, 20.05 - d, b]), total + 20, TERRACE, row=.4, k='gneiss', ln=(.4, 1.1), d=.06); stones(K, lambda a, b, d=0: np.array([-e - 14 + a, 19.95 + b, TERRACE + d]), total + 20, .7, row=.7, k='granite', ln=(1.2, 2.4), d=.14); g.kit('Terrace', K, env)
        hill = lambda X, Y: (TERRACE - .04) * (Y > 20.4) + np.clip(Y - 58, 0, None) * .42 * (1 + .25 * np.sin(X / 190 + 1) + .2 * np.sin(X / 71)) + np.clip(Y - 58, 0, 200) / 200 * 9 * np.sin(X / 31 + Y / 47) - .06 - np.clip((Y - 1100) / 500, 0, None) ** 2 * 260
        sheet(g, 'Land', 'ground', np.concatenate([np.linspace(-2600, -160, 60), np.linspace(-150, 150, 61), np.linspace(160, 2600, 60)]), np.concatenate([[-1., 10, 20.3, 20.5, 40, 58], np.linspace(70, 1500, 80)]), hill, lambda V: np.array([.2, .185, .155]) + np.clip((V[:, 1:2] - 58) / 120, 0, 1) * np.array([-.1, -.075, -.095])); P.colour = lambda x, y: np.array([.2, .185, .155]) + np.clip((y - 58) / 120, 0, 1)[..., None] * np.array([-.1, -.075, -.095])
        q = N.uniform(0, 2 * np.pi, (14, 1, 1)); th = N.normal(1.2, .55, (14, 1, 1)); k = 2 * np.pi / N.uniform(.9, 4., (14, 1, 1)); wave = lambda X, Y: -1.35 + (.012 / k * np.sin(k * (X * np.cos(th) + Y * np.sin(th)) + q)).sum(0) * np.clip((Y + 120) / 40, 0, 1)
        sheet(g, 'Lake', 'lake', np.arange(-85, 105, .3), np.arange(-90, -9.4, .3), wave, (.012, .04, .045)); sheet(g, 'FarLake', 'lake', [-3000, 3000], [-3000, -89], lambda X, Y: X * 0 - 1.42, (.012, .04, .045)); 
        for a, b in ((-3000, -84), (104, 3000)): sheet(g, f'Lake{a}', 'lake', [a, b], [-90, 0], lambda X, Y: X * 0 - 1.42, (.012, .04, .045))
    P.plants = planting.lakeside(P); return g, kits, P
