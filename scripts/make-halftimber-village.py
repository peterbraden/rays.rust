#!/usr/bin/env python3
"""Build a half-timbered village and write it as a scene for each of its views.

    uv run --with numpy --with pillow scripts/make-halftimber-village.py OUT [--region franken] [--views lane ...] [--quarter [SEED] | --joined [SEED]]

`halftimber/` generates the buildings, paving, water, ground and village life, in the manner of a
--region: half-timbered towns of `franken`, `schwaben`, `hessen`, `niedersachsen` and `mittelrhein`,
the vineyard village of `zuerich`, and two by the southern lakes, `ticino` on its quay and `collina`
on climbing lanes (`scene-<region>.json`, or `scene.json`, has the sun and the cameras). This writes OUT/meshes/*.ply, the ground's colours and
masks as images, and OUT/<view>.json. Everything written is built from the code here, so none of
it is kept in the repository.

The village is one mesh per material of each model, placed by its nodes. Each becomes an
`instances` object. The renderer has no vertex colours, so what varies by piece (a tile, a stone,
a beam) is told by splitting each mesh into a few by colour, each its own material: presets of
the renderer's library (src/material/library.json: oak, plaster, stone, terracotta...) tinted to
the colour, weathered by its overlays (grime, moss, lichen, rain streaks). Coordinates local to
each beam and stone (`_LOC`) go with the meshes as pattern coordinates, so grain runs along every
beam and no two stones are cut from the same rock.

What grows is the renderer's own (but for the flowers in window boxes and garden beds): `planting.py`
says only where trees stand and how tall, which are `forest`s of its species at those `places`, and
how thickly grass grows, masks which its `grass` follows.

With --quarter, joined houses chosen by wave function collapse (`halftimber/quarter.py`) stand at the
square's corner, and the views are of them. With --joined the whole village is of such houses, in rows
along the square and every lane (`halftimber/streets.py`); every building is written twice, and a view takes the
plain one of those further than --afar from its camera. By the lakes --joined SEED chooses the fronts
along the water instead (`halftimber/quay.py`): porticoes, loggias, balconies and colours.
"""
import argparse, json, math
from pathlib import Path

import numpy as np
from PIL import Image

from halftimber import hillside, lakeside, planting, settle, village, walls
from halftimber.regions import REGIONS

BUILD = {**dict.fromkeys(REGIONS, village.build), 'ticino': lakeside.build, 'collina': hillside.build}
# How many colours to split each shader's meshes into.
SPLITS = {'wood': 4, 'paint': 2, 'masonry': 6, 'tile': 6, 'foliage': 3}
FEW = {'flower': 4, 'persiana': 3}
AFAR = 38.  # metres at which a building is plain
# Views mostly in shade, exposed for it (times --exposure).
EXPOSURE = {'lane': 2., 'market': 1.4, 'church': 1.6, 'corner': 1.4, 'arch': 1.6, 'street': 1.9}


def accessor(doc, blob, i):
    a = doc['accessors'][i]
    v = doc['bufferViews'][a['bufferView']]
    t = {5123: '<u2', 5125: '<u4', 5126: '<f4'}[a['componentType']]
    k = {'SCALAR': 1, 'VEC3': 3, 'VEC4': 4}[a['type']]
    x = np.frombuffer(blob, t, a['count'] * k, v['byteOffset'] + a.get('byteOffset', 0)).reshape(-1, k)
    return x / 65535. if a.get('normalized') else x


def write_ply(path, P, F, N=None, L=None):
    used, F = np.unique(F, return_inverse=True)
    F = F.reshape(-1, 3)
    V = np.hstack([X[used] for X in (P, N, L) if X is not None])
    head = ['ply', 'format binary_little_endian 1.0', f'element vertex {len(V)}']
    head += [f'property float {c}' for c in ['x', 'y', 'z'] + ([] if N is None else ['nx', 'ny', 'nz']) + ([] if L is None else ['px', 'py', 'pz'])]
    head += [f'element face {len(F)}', 'property list uchar uint vertex_indices', 'end_header\n']
    faces = np.empty(len(F), [('n', 'u1'), ('v', '<u4', 3)])
    faces['n'], faces['v'] = 3, F
    with open(path, 'wb') as f:
        f.write('\n'.join(head).encode())
        f.write(V.astype('<f4').tobytes())
        f.write(faces.tobytes())


def split(C, k):
    """Label each triangle's colour with one of at most k groups (k-means); the groups' means."""
    U, inv, n = np.unique(np.round(C, 4), axis=0, return_inverse=True, return_counts=True)
    inv = inv.ravel()
    if len(U) <= k:
        return inv, U
    order = np.argsort(U.sum(1))
    share = np.cumsum(n[order]) / n.sum()
    M = U[order[np.searchsorted(share, (np.arange(k) + .5) / k).clip(0, len(U) - 1)]]
    for _ in range(20):
        g = ((U[:, None] - M[None]) ** 2).sum(2).argmin(1)
        M = np.array([np.average(U[g == j], axis=0, weights=n[g == j]) if (g == j).any() else M[j] for j in range(k)])
    return g[inv], M


# ---------- materials ----------
def rgb(c, k=1.):
    return [round(float(min(max(x * k, 0), .95)), 4) for x in np.asarray(c, float)[:3]]


def mix(a, b, t):
    return np.asarray(a, float)[:3] * (1 - t) + np.asarray(b, float)[:3] * t


def fractal(scale, seed, smallest=None, stretch=None, **k):
    n = dict(node='fractal', scale=scale, seed=seed, smallest=smallest or scale / 32, roughness=.6, **k)
    return dict(node='transform', scale=stretch, input=n) if stretch else n


def patterned(pattern, stops):
    return dict(pattern=pattern, color_map=[[v, c] for v, c in stops])


def relief(*nodes):
    return dict(graph=dict(node='add', inputs=list(nodes)) if len(nodes) > 1 else nodes[0], amount=1)


# The mean colours of the library's presets, which a tint divides out: rendered 1.2 m across, lit
# evenly.
MEANS = {'weathered_oak': (.397, .378, .342), 'oak_bark': (.125, .096, .062), 'plaster': (.741, .726, .686),
         'weathered_grey_rock': (.184, .149, .113), 'limestone': (.741, .698, .598),
         'concrete': (.369, .364, .35), 'terracotta': (.543, .249, .131), 'slate': (.124, .132, .145)}


def library(name, colour, **k):
    """A preset, tinted so its mean is `colour`."""
    return dict(type='library', name=name, tint=[round(float(c / m), 4) for c, m in zip(np.asarray(colour, float), MEANS[name])], **k)


def over(name, base, **k):
    return dict(type='library', name=name, over=base, **k)


def material(name, p, colour, tint):
    """What a material of the file is here: its name and parameters, a group's colour and its
    instance's tint."""
    kind, c = p['shader'], np.asarray(colour, float) * (tint if tint is not None else (1, 1, 1))
    if kind == 'wood':
        if name == 'bark':
            return library('oak_bark', c)
        # The grain drawn as coarse as hewn oak's.
        return library('weathered_oak', c, scale=3 if name.startswith('timber') else 1.5)
    if kind == 'paint':  # brushed along the grain, which shows through
        grain = fractal(.03, 41, .001, stretch=[1, 14, 1])
        return dict(type='plastic', albedo=patterned(grain, [(-.6, rgb(c, .84)), (.3, rgb(c, 1.06))]), roughness=.35,
                    normal=relief(fractal(.03, 41, .001, stretch=[1, 14, 1], amplitude=.0005)))
    if kind == 'plaster':
        if name == 'lime':
            return library('plaster', c, scale=2)
        moulded = name == 'stucco'
        streaked = over('rain_streaks', library('plaster', c, scale=2), amount=.15 if moulded else .3, color=rgb(mix(c, (.34, .27, .18), .8)), scale=3)
        return over('grime', streaked, amount=.45, color=rgb(mix(c, (.2, .16, .11), .8)), reach=.12 if moulded else .25)
    if kind == 'masonry':
        if name == 'mortar':
            return library('concrete', c)
        if name in ('brick', 'brickwork'):
            return over('grime', library('terracotta', c), amount=.5, reach=.05)
        if name in ('cobble', 'paving'):
            return library('weathered_grey_rock', c, scale=.6)
        if name in ('sand', 'granite', 'carvedstone', 'turned'):
            return over('grime', library('limestone', c, roughness=.6, scale=2), amount=.5)
        if name == 'majolica':
            return dict(type='plastic', albedo=rgb(c), roughness=.12)
        if name == 'schist':
            return over('lichen', library('weathered_grey_rock', c), amount=.1, scale=1.5)
        assert name in ('stone', 'gneiss'), name
        return over('moss', over('lichen', library('weathered_grey_rock', c), amount=.12, scale=1.5), amount=.45 if name == 'stone' else .2)
    if kind == 'tile':
        if name.startswith('slate'):
            return over('lichen', library('slate', c), amount=.07, scale=2, color=[.13, .135, .11], rim=[.16, .165, .14])
        if name == 'piode':
            return over('moss', over('lichen', library('weathered_grey_rock', c), amount=.25, scale=2), amount=.2, scale=2)
        # Fired unevenly, then grown over in patches metres across.
        aged = over('lichen', library('terracotta', c), amount=.07, scale=3, color=[.25, .24, .17], rim=[.31, .3, .23])
        return over('moss', aged, amount=.35 * p['moss'] / .8, scale=2)
    if kind == 'foliage':
        t = p.get('translucency', .1)
        return dict(type='leaf', reflectance=rgb(c, 1 - t), transmittance=rgb(c, t), roughness=p['rough'])
    if kind == 'glow':
        return {'type': 'diffuse-light', 'color': list(p['emission']), 'intensity': 2.2, 'two_sided': True}
    if kind == 'glass':  # of a window with a room behind it
        return dict(type='thin_dielectric', refractive_index=1.5)
    if kind == 'water':
        lake = name == 'lake'  # whose waves are in its mesh
        return dict(type='plastic', albedo=rgb(c), refractive_index=1.33, roughness=.02,
                    normal=relief(*[] if lake else [fractal(.9, 61, .06, stretch=[1, 1, .45], amplitude=.008)], fractal(.3 if lake else .14, 62, .03, amplitude=.0015 if lake else .0008)))
    assert kind == 'plain', kind
    if name == 'leaded':  # a window with nothing behind it, its panes uneven
        return dict(type='plastic', albedo=rgb(c), roughness=p['rough'], normal=relief(fractal(.2, 51, .05, amplitude=.0008)))
    if p['metal'] > .5:
        return dict(type='metal', reflective=rgb(c), roughness=p['rough'])
    return dict(type='lambertian', albedo=rgb(c)) if p['rough'] > .6 else dict(type='plastic', albedo=rgb(c), roughness=p['rough'])


# ---------- the ground ----------
def ground(out, P, N, C, F, colour=None, earth=None, size=4096, near=100., shift=(0., 0.), burnt=True):
    """The ground as a mesh with texture coordinates, its vertex colours as images: one of all of
    it, and one finer of the village. They are `colour` of x and y if given; else the vertices are a
    grid, and the colours are resampled on it. `earth` is how much of it is trodden, likewise; else
    it is told by the colours. `shift` is where in the scene its middle stands."""
    half = near, float(np.abs(P[:, [0, 2]]).max())
    at = (np.arange(size) + .5) / size * 2 - 1
    if colour is None:
        xs, zs = np.unique(P[:, 0]), np.unique(P[:, 2])
        assert len(xs) * len(zs) == len(P), 'the ground is not a grid'
        grid = np.zeros((len(zs), len(xs), 3))
        grid[np.searchsorted(zs, P[:, 2]), np.searchsorted(xs, P[:, 0])] = C

    def resample(h):
        if colour is not None:
            return colour(*np.meshgrid(at * h, -at * h))

        def weights(axis):
            q = at * h
            i = np.clip(np.searchsorted(axis, q) - 1, 0, len(axis) - 2)
            return i, np.clip((q - axis[i]) / (axis[i + 1] - axis[i]), 0, 1)
        (i, a), (j, b) = weights(xs), weights(zs)
        rows = grid[j] * (1 - b)[:, None, None] + grid[j + 1] * b[:, None, None]
        return rows[:, i] * (1 - a)[None, :, None] + rows[:, i + 1] * a[None, :, None]

    inner = np.abs(P[F][:, :, [0, 2]]).max((1, 2)) < half[0]
    made = []
    for name, h, which in (('village', half[0], inner), ('hills', half[1], ~inner)):
        if not which.any():
            continue
        image = resample(h)
        paths = []
        for shade, k in (('dark', .55), ('light', 1.3)):
            v = np.clip(image * k, 0, 1)
            v = np.where(v <= .0031308, 12.92 * v, 1.055 * v ** (1 / 2.4) - .055)
            path = out / f'ground-{name}-{shade}.png'
            # v runs up the image, from its bottom row.
            Image.fromarray((v * 255 + .5).astype('u1')[::-1]).save(path)
            paths.append(str(path))
        used, G = np.unique(F[which], return_inverse=True)
        G = G.reshape(-1, 3) + 1
        obj = out / 'meshes' / f'ground-{name}.obj'
        with open(obj, 'w') as f:
            for p in P[used]:
                f.write(f'v {p[0] + shift[0]:.4f} {p[1]:.4f} {p[2] + shift[1]:.4f}\n')
            for p in P[used]:
                f.write(f'vt {(p[0] / h + 1) / 2:.7f} {(p[2] / h + 1) / 2:.7f}\n')
            for n in N[used]:
                f.write(f'vn {n[0]:.4f} {n[1]:.4f} {n[2]:.4f}\n')
            for t in G:
                f.write('f ' + ' '.join(f'{i}/{i}/{i}' for i in t) + '\n')
        noise = dict(node='add', inputs=[fractal(.25, 71, .004), fractal(6., 72, .2, amplitude=.6)])
        texture = patterned(noise, [(q, dict(texture=path, wrap='clamp')) for q, path in zip((-.7, .7), paths)])
        definition = dict(type='lambertian', albedo=texture, normal=relief(fractal(.25, 71, .004, amplitude=.03)))
        if earth is not None and burnt and name == 'village':  # burnt grass lying in it
            definition = dict(type='mix', materials=[definition, dict(type='library', name='dry_grass_mat', tint=[.55, .66, .5])], amount=.25)
        if name == 'village':
            # The colours are grass turning to trodden earth, which is redder than it is green:
            # turf (half the file's own tones, half blades) and a trail's dirt by that.
            t = np.clip((image[..., 0] / image[..., 1] - .8) / .4, 0, 1)
            t = t * t * (3 - 2 * t) if earth is None else earth(*np.meshgrid(at * h, -at * h))
            share = out / 'ground-earth.png'
            Image.fromarray((t * 255 + .5).astype('u1')[::-1]).save(share)
            turf = dict(type='mix', materials=[definition, dict(type='library', name='lawn')], amount=.5) if earth is None or not burnt else definition
            definition = dict(type='mix', materials=[turf, dict(type='library', name='trail_dirt', tint=[1.1, 1.15, 1.3])],
                              amount=dict(texture=str(share), wrap='clamp', linear=True))
        made.append((str(obj), definition))
    return made


# ---------- the scene ----------
def places(doc):
    """Where each mesh stands: (mesh, tint) -> [[x, y, z, yaw, scale]]."""
    found = {}

    def walk(i, at, yaw, scale):
        n = doc['nodes'][i]
        t = np.array(n.get('translation', (0, 0, 0)), float) * scale
        c, s = math.cos(yaw), math.sin(yaw)
        at = at + [c * t[0] + s * t[2], t[1], -s * t[0] + c * t[2]]
        q = n.get('rotation', (0, 0, 0, 1))
        assert q[0] == q[2] == 0, 'only turns about the vertical'
        yaw += 2 * math.atan2(q[1], q[3])
        k = n.get('scale', (1, 1, 1))
        assert k[0] == k[1] == k[2], 'only uniform scales'
        scale *= k[0]
        if 'mesh' in n:
            tint = n.get('extras', {}).get('tint')
            found.setdefault((n['mesh'], tuple(tint) if tint else None), []).append(
                [round(float(v), 4) for v in at] + [round(math.degrees(yaw) % 360, 3), round(float(scale), 4)])
        for j in n.get('children', []):
            walk(j, at, yaw, scale)
    for i in doc['scenes'][doc['scene']]['nodes']:
        walk(i, np.zeros(3), 0., 1.)
    return found


# ---------- what grows ----------
def leaf(r, autumn=None, sun=None):
    """A leaf reflecting `r`, letting a little less through, yellower; its autumn colours."""
    through = lambda c: [round(.8 * c[0], 3), round(.85 * c[1], 3), round(.5 * c[2], 3)]
    d = dict(type='leaf', reflectance=r, transmittance=through(r))
    for k, c in (('autumn', autumn), ('autumn_sun', sun)):
        if c:
            d[k] = dict(reflectance=c, transmittance=through(c))
    return d


NEEDLE = lambda r: dict(type='leaf', reflectance=r, transmittance=[round(.4 * c, 3) for c in r], roughness=.2)
BARK = lambda name, tint=(1, 1, 1): dict(type='library', name=name, tint=list(tint))
LEAVES = {
    'OAK': leaf([.07, .13, .03], [.36, .2, .05]), 'OAK_2': leaf([.09, .15, .035], [.42, .27, .06]),
    'BEECH': leaf([.065, .14, .03], [.45, .22, .05]), 'BEECH_2': leaf([.085, .16, .035], [.5, .3, .06]),
    'MAPLE': leaf([.075, .14, .035], [.5, .27, .04], [.48, .1, .04]),
    'CHESTNUT': leaf([.12, .165, .035]), 'DOWNY_OAK': leaf([.085, .11, .045]), 'BIRCH': leaf([.1, .17, .04], [.5, .36, .05]), 'ALDER': leaf([.06, .12, .035], [.2, .19, .05]),
    'WILLOW': leaf([.11, .16, .06], [.4, .36, .1]), 'FRUIT': leaf([.09, .15, .045], [.4, .26, .06]),
    'HAZEL': leaf([.08, .15, .035], [.42, .33, .08]), 'HAWTHORN': leaf([.06, .125, .03], [.4, .16, .05]),
    'OLIVE': leaf([.13, .15, .09]), 'VINE': leaf([.09, .16, .035], [.45, .3, .06]),
    'CYPRESS': NEEDLE([.04, .075, .035]), 'SPRUCE': NEEDLE([.035, .075, .035]), 'SPRUCE_2': NEEDLE([.045, .09, .035]),
    'PINE': NEEDLE([.065, .11, .05]), 'LARCH': dict(NEEDLE([.1, .15, .05]), autumn=dict(reflectance=[.45, .3, .06], transmittance=[.3, .2, .03])),
}
BARKS = {'OAK_BARK': BARK('oak_bark'), 'BEECH_BARK': BARK('beech_bark'), 'BIRCH_BARK': BARK('birch_bark'), 'PINE_BARK': BARK('pine_bark'),
         # Beyond the village a trunk is a pixel or two: a plain colour.
         'FAR_BARK': dict(type='lambertian', albedo=[.13, .1, .075]), 'FAR_PALE_BARK': dict(type='lambertian', albedo=[.3, .28, .25])}
# What grows as each kind of tree: species, its height (m) full grown, share, bark, leaves.
TREES = {
    'village': [('english-oak', 20, 3, 'OAK_BARK', ['OAK', 'OAK_2']), ('european-beech', 28, 2, 'BEECH_BARK', ['BEECH', 'BEECH_2']), ('sugar-maple', 22, 2, 'OAK_BARK', ['MAPLE'])],
    'waterside': [('grey-alder', 12, 3, 'BEECH_BARK', ['ALDER']), ('weeping-willow', 15, 2, 'OAK_BARK', ['WILLOW']), ('silver-birch', 18, 2, 'BIRCH_BARK', ['BIRCH'])],
    'fruit': [('hawthorn', 5, 1, 'OAK_BARK', ['FRUIT'])],
    'olive': [('olive', 7, 1, 'OAK_BARK', ['OLIVE'])],
    'cypress': [('italian-cypress', 15, 1, 'OAK_BARK', ['CYPRESS'])],
    'scrub': [('shrub', 2, 3, 'FAR_BARK', ['HAZEL']), ('juniper', 2.5, 2, 'FAR_BARK', ['CYPRESS']), ('hawthorn', 5, 2, 'FAR_BARK', ['HAWTHORN'])],
    'vine': [('hazel', 4.5, 1, 'FAR_BARK', ['VINE'])],
    'conifer': [('norway-spruce', 25, 6, 'FAR_BARK', ['SPRUCE', 'SPRUCE_2']), ('scots-pine', 20, 2, 'FAR_BARK', ['PINE']), ('european-larch', 28, 1, 'FAR_BARK', ['LARCH'])],
    'wood': [('european-beech', 28, 4, 'FAR_BARK', ['BEECH', 'BEECH_2']), ('english-oak', 20, 2, 'FAR_BARK', ['OAK', 'OAK_2']), ('silver-birch', 18, 1, 'FAR_PALE_BARK', ['BIRCH'])],
    'hedge': [('hawthorn', 5, 3, 'FAR_BARK', ['HAWTHORN']), ('hazel', 4.5, 3, 'FAR_BARK', ['HAZEL']), ('english-oak', 20, 1, 'FAR_BARK', ['OAK', 'OAK_2'])],
}
# The woods by the lakes: sweet chestnut (an oak's habit in paler leaf), oak and beech.
SOUTHERN = dict(TREES, wood=[('english-oak', 20, 4, 'FAR_BARK', ['CHESTNUT']), ('english-oak', 18, 3, 'FAR_BARK', ['DOWNY_OAK', 'OAK']), ('european-beech', 28, 2, 'FAR_BARK', ['BEECH', 'BEECH_2']), ('silver-birch', 18, 1, 'FAR_PALE_BARK', ['BIRCH'])])
# How far through autumn: the village's trees green, the hills' just turning.
AUTUMN = {'village': (0, 0), 'waterside': (0, 0), 'fruit': (0, 0), 'olive': (0, 0), 'cypress': (0, 0), 'scrub': (0, 0), 'vine': (.1, .1), 'conifer': (.15, .1), 'wood': (.15, .2), 'hedge': (.12, .15)}
# Leaves a twig on the trees seen close to, in full summer crowns (each species' own is 30 to 45, an olive's small ones 120).
FULL = {'english-oak': 85, 'european-beech': 85, 'sugar-maple': 75, 'silver-birch': 50, 'grey-alder': 55, 'olive': 300}
GROUND = ['village-ground', 'hills-ground']  # a grown village has only the first


# How wide the trees' leaf cards may look, in pixels, in the village and beyond it: at full size a view
# that sees all the trees at many sizes has more triangles than the kernels count to (16.8 million).
CARDS = {'panorama': (3, 5)}


def trees(plants, cache, view, lake=False, shift=(0., 0.), surface=GROUND, summer=False):
    """A forest of each kind, a tree at each of its places, as finely as `view` needs; by a `lake`, or in `summer`, in summer leaf."""
    fine, coarse = CARDS.get(view, (2, 3))
    rng = np.random.default_rng(5)
    made = []
    for n, (kind, at) in enumerate(plants.items()):
        mix = (SOUTHERN if lake else TREES)[kind]
        share = np.array([s[2] for s in mix], float)
        of = rng.choice(len(mix), len(at), p=share / share.sum())
        near = kind in ('village', 'waterside', 'fruit', 'olive', 'cypress')
        made.append(dict(type='forest', seed=80 + n, surface=surface, lod=dict(pixels=fine if near else coarse), cache=str(cache), variants=3 if near else 2,
                         autumn=0 if lake or summer else AUTUMN[kind][0], autumn_spread=0 if lake or summer else AUTUMN[kind][1],
                         places=[[round(x + shift[0], 3), round(shift[1] - y, 3), round(h / mix[k][1], 4), int(k)] for (x, y, h), k in zip(at, of)],
                         species=[dict(species=s, bark=bark, leaves=leaves, params=dict(scale=height, scale_v=0, leaf_quality=.7 if near else .3, **({'leaves': FULL[s]} if near and s in FULL else {}))) for s, height, _, bark, leaves in mix]))
    return made


def masks(out, region, plan, half=125., size=1250, shift=(0., 0.)):
    """`planting.turf` as images over the village: the node that reads each. A grown village has its own."""
    grown = getattr(plan, 'grown', None)
    if grown:
        half, size = grown.half, 2400
    at = (np.arange(size) + .5) / size * 2 * half - half
    x, z = (q.ravel() for q in np.meshgrid(at, at))
    y = -z
    houses = np.full(len(x), 99.)
    for b in [] if grown else [q['box'] for q in plan.placed] + getattr(plan, 'joined', []):
        houses = np.minimum(houses, b.dist(x, y))
    nodes = {}
    for name, v in zip(('kept', 'meadow', 'bank'), grown.turf(x, y) if grown else planting.turf(region, plan, x, y, houses)):
        path = out / f'grass-{name}.png'
        Image.fromarray((np.clip(v, 0, 1).reshape(size, size) * 255 + .5).astype('u1')).save(path)
        nodes[name] = dict(node='image', src=str(path), min=[shift[0] - half, shift[1] - half], max=[shift[0] + half, shift[1] + half])
    return nodes


def grass(mask, dry=False, surface=GROUND):
    """The grass about the camera: every blade near it, and past that fewer, broader ones."""
    meadow = [dict(preset='meadow', weight=3), dict(preset='rough', weight=2, height=.3), dict(preset='bent', weight=1), dict(preset='fescue', weight=1),
              dict(preset='timothy', weight=.3), dict(preset='clover', weight=.4), dict(preset='oxeye', weight=.25), dict(preset='buttercup', weight=.4), dict(preset='daisy', weight=.3)]
    kept = [dict(preset='rough', weight=2, height=.16), dict(preset='fescue', weight=2, height=.14), dict(preset='meadow', weight=1, height=.18),
            dict(preset='clover', weight=.5), dict(preset='daisy', weight=.4), dict(preset='dandelion', weight=.1)]
    rushes = [dict(preset='sedge', weight=3), dict(preset='reed', weight=.6, height=.9), dict(preset='tall', weight=1)]
    summer = dict(preset='summer', **(dict(dryness=.5, patchiness=.45, patch_scale=7) if dry else dict(patchiness=.1)), species_zones=5, dead_fraction=.18 if dry else .06, wind=dict(direction=[1, .4], strength=.2, gustiness=.5, scale=6))
    population = lambda name, reach, density, species, seed, **k: dict(grass=dict(
        reach=reach, density=density, species=species, conditions=summer, seed=seed, where=mask[name], cell=.25 if reach < 50 else .5, **k))
    # Past where blades can be told apart, a few as wide as many.
    broad = lambda height, **k: [dict(preset='meadow', height=height, width=.018, segments=3, **k), dict(preset='rough', height=1.15 * height, width=.02, segments=3, weight=.6, **k)]
    return dict(type='ecosystem', seed=9, surface=surface, populations=[
        population('meadow', 34, 220, meadow, 1), population('kept', 34, 420, kept, 2), population('bank', 50, 120, rushes, 3),
        population('meadow', 130, 60, broad(.32), 4), population('kept', 130, 100, broad(.17), 5), population('bank', 130, 60, broad(.5), 6)])


def main():
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument('out', type=Path)
    a.add_argument('--region', choices=BUILD, default='franken')
    a.add_argument('--views', nargs='*', help='of the region\'s cameras; all by default')
    a.add_argument('--age', type=float, default=1., help='how far the old houses have settled and leant; 0 for upright ones')
    a.add_argument('--lit', type=float, default=0., help='how many of the windows are lit, 0 to 1')
    a.add_argument('--quarter', nargs='?', type=int, const=2, metavar='SEED', help='joined houses at the square\'s corner')
    a.add_argument('--joined', nargs='?', type=int, const=4, metavar='SEED', help='joined houses along every lane; by a lake, other fronts on the water')
    a.add_argument('--grown', type=Path, metavar='SCENE', help='grow the village on the landscape of this scene, as surveyed (see grow-village.py --survey), instead of the ones laid by hand')
    a.add_argument('--seed', type=int, default=1, help='the grown village\'s')
    a.add_argument('--houses', type=int, default=90, help='how many plots a grown village has')
    a.add_argument('--afar', type=float, default=AFAR, help='metres from the camera at which a joined village\'s buildings are plain; less takes less memory')
    a.add_argument('--exposure', type=float, default=1.1)
    a = a.parse_args()
    a.out = a.out.resolve()
    (a.out / 'meshes').mkdir(parents=True, exist_ok=True)
    settle.AGE[0], walls.LIT[0] = a.age, a.lit
    lake = a.region in ('ticino', 'collina')
    if lake and a.quarter is not None:
        raise SystemExit(f'no quarter in {a.region}: --joined chooses its fronts on the water')
    shift, around = (0., 0.), None
    if a.grown:
        if lake or a.quarter is not None or a.joined is not None:
            raise SystemExit('a village is grown in a town\'s region, and its houses are joined already')
        from settlement import village as grown
        around = json.loads(a.grown.read_text())
        land = next(o for o in around['objects'] if o['type'] == 'landscape')
        model, kits, plan = grown.build(a.region, land['survey']['file'], land['survey']['spacing'], a.seed, a.houses, log=print)
        shift = grown.place(plan, land['survey'])
    else:
        model, kits, plan = BUILD[a.region](a.region, **{k: v for k, v in dict(quarter=a.quarter, joined=a.joined).items() if v is not None})
    doc, blob = model.j, memoryview(b''.join(model.bin))
    here = Path(__file__).parent / 'halftimber'
    joining, cfg = (json.loads(f.read_text()) for f in (here / 'scene.json', here / f'scene-{a.region}.json' if (here / f'scene-{a.region}.json').exists() else here / 'scene.json'))
    prim = [m['primitives'][0] for m in doc['meshes']]
    params = [doc['materials'][p['material']] for p in prim]
    found = {k: [[v[0] + shift[0], v[1], v[2] + shift[1], *v[3:]] for v in at] for k, at in places(doc).items()}

    parts, objects, materials, names, geometries = {}, [], {**LEAVES, **BARKS}, {}, {}

    def named(definition, base):
        key = json.dumps(definition, sort_keys=True)
        if key not in names:
            names[key] = f'{base}.{len(names)}'
            materials[names[key]] = definition
        return names[key]

    for m in sorted({m for m, _ in found}):
        at, mat = prim[m]['attributes'], params[m]
        shader = mat['extras']['shader']
        P, F = accessor(doc, blob, at['POSITION']), accessor(doc, blob, prim[m]['indices']).reshape(-1, 3)
        N = accessor(doc, blob, at['NORMAL']) if 'NORMAL' in at else None
        C = accessor(doc, blob, at['COLOR_0'])[:, :3]
        # Coordinates local to each piece, along the grain first; the library's woods run up y.
        L = accessor(doc, blob, at['_LOC']) if '_LOC' in at else None
        if L is not None and shader in ('wood', 'paint'):
            L = np.stack([-L[:, 1], L[:, 0], L[:, 2]], 1)
        if shader == 'ground':
            for name, (src, definition) in zip(GROUND, ground(a.out, P, N, C, F, *(planting.sward(a.region) if lake else ()), **(dict(colour=plan.grown.colour, earth=plan.grown.earth, near=plan.grown.half + 1, shift=shift, burnt=False) if a.grown else {}))):
                geometries[name] = dict(type='smoothmesh', src=src)
                objects.append(dict(type='smoothmesh', src=src, material=named(definition, 'ground')))
            continue
        k = FEW.get(mat['name'], SPLITS.get(shader, 1))
        label, means = split(C[F].mean(1), k) if k > 1 else (np.zeros(len(F), int), C[:1])
        parts[m] = []
        for g, colour in enumerate(means):
            if (label == g).any():
                path = a.out / 'meshes' / f"{doc['meshes'][m]['name']}.{g}.ply"
                write_ply(path, P, F[label == g], N, L)
                parts[m].append((dict(type='mesh' if N is None else 'smoothmesh', src=str(path)), colour))
    for (m, tint), where in found.items():
        for item, colour in parts.get(m, []):
            objects.append(dict(type='instances', item=item, places=where, _of=doc['meshes'][m]['name'].rpartition('.')[0],
                                material=named(material(params[m]['name'], params[m]['extras'], colour, tint), params[m]['name'])))

    # The grass, which each view has about its own camera; the trees are each view's.
    lawn = grass(masks(a.out, a.region, plan, shift=shift), dry=lake, surface=list(geometries))

    def sky(at):
        el, az = math.radians(at['elevation']), math.radians(at['azimuth'])
        return dict(type='skysphere', sun_direction=[round(v, 5) for v in (math.sin(az) * math.cos(el), math.sin(el), -math.cos(az) * math.cos(el))],
                    mie_coefficient=6e-5, mie_thickness=600)
    # Haze in a shallow layer, a few times clear air's. Thicker, it pales the sky further, but its
    # glow about the sun takes the samples of the sky's light and leaves the shade noisy.
    placed = lambda v: [v[0] + shift[0], v[2], shift[1] - v[1]]
    cameras = joining['quarter'] if a.quarter is not None else {**cfg['cameras'], **joining['quarter'], **joining['joined']} if a.joined is not None and not lake else cfg['cameras']
    if a.grown:
        cameras = plan.grown.cameras
    views = {k: c for k, c in cameras.items() if not a.views or k in a.views}
    for name, c in views.items():
        seen = [sky(c.get('sun', cfg['sun']))]  # some views are of another hour
        for o in objects:  # each building fine or plain, by how far off it stands
            o = dict(o); of = o.pop('_of', ''); base = of.rstrip('~')
            if of.startswith(tuple(c.get('hide', ()))): continue  # what its author leaves out of the view
            if base + '~' in kits:
                far = lambda p: math.dist((*plan.afar.get(base, (p[0], -p[2])), 8 + c.get('ground', 0)), c['position']) > a.afar  # 8 m: about its eaves
                o['places'] = [p for p in o['places'] if far(p) == (of != base)]
            if o.get('places', True): seen.append(o)
        planted = trees(plan.plants, a.out / '.forest-cache', name, lake, shift, list(geometries), summer=bool(a.grown)) + [lawn]  # as green as the landscape's woods
        scene = dict(width=1500, height=1000, supersamples=64, samples_per_chunk=4, chunk_size=32, max_depth=6,
                     path_termination='russian_roulette', adaptive=dict(threshold=.02, min_samples=32),
                     output=dict(exposure=round(a.exposure * EXPOSURE.get(name, 1), 3), tonemap='filmic', saturation=.85),
                     # Blender's lens is for a sensor 36 mm wide; ours the image's height at unit distance.
                     camera=dict(location=placed(c['position']), lookat=placed(c['target']), up=[0, 1, 0],
                                 angle=round(math.atan(36 / c['lens'] / 1.5), 6), aperture=0),
                     # The file's sky is brighter beside its sun than a clear evening's: the sun at two
                     # fifths of its strength (and warm) under the sky of the whole.
                     sun=dict(intensity=14, color=[.42, .39, .36], angular_radius=cfg['sun']['angle'] / 2),
                     materials=materials, geometries=geometries, objects=seen + planted)
        if around:
            grown.settle(scene, around, plan)
        (a.out / f'{name}.json').write_text(json.dumps(scene))
    print(f"{len(objects) + 1} objects, {sum(len(o.get('places', [])) for o in objects):,} instances, {sum(map(len, plan.plants.values())):,} trees, "
          f"{len(materials)} materials, {sum(len(p) for p in parts.values())} meshes; views: {', '.join(views)}")


if __name__ == '__main__':
    main()
