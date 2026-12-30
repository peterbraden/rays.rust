#!/usr/bin/env python3
"""Convert a half-timbered village (the `halftimber` generator's GLB and its scene.json) to a scene.

    uv run --with numpy --with pillow scripts/convert-halftimber.py village.glb scene.json -o OUT

writes OUT/meshes/*.ply, the ground's colours as textures, and a scene for each camera,
OUT/<camera>.json, sharing them.

The GLB holds one mesh per material of each model, placed by its nodes. Each becomes an
`instances` object, so 155 million triangles cost the 9 million distinct ones. The renderer has
no vertex colours, so what varies by piece (a tile, a stone, a beam, a leaf) is told by splitting
each mesh into a few by colour, each its own material: presets of the renderer's library
(src/material/library.json: oak, plaster, stone, terracotta...) tinted to the colour, weathered by
its overlays (grime, moss, lichen, rain streaks). The file's coordinates local to each beam and
stone (`_LOC`) go with the meshes as pattern coordinates, so grain runs along every beam and no
two stones are cut from the same rock. Not carried over: the file's painted clouds and haze (the
sky here is a clear, hazy evening's).
"""
import argparse, json, math, struct
from pathlib import Path

import numpy as np
from PIL import Image

# How many colours to split each shader's meshes into; foliage is many overlapping instances,
# each split another instance for a ray to test.
SPLITS = {'wood': 4, 'masonry': 6, 'tile': 6, 'foliage': 3}
FEW = {'grass': 2, 'straw': 3, 'leaf': 3, 'flower': 4, 'meadowflower': 4}
FOREST_TINTS = 10
# Views mostly in shade, exposed for it (times --exposure).
EXPOSURE = {'lane': 2., 'market': 1.4, 'church': 1.6}


def read_glb(path):
    data = Path(path).read_bytes()
    magic, version, _ = struct.unpack_from('<4sII', data)
    assert magic == b'glTF' and version == 2, 'not a glTF 2.0 binary'
    n = struct.unpack_from('<I', data, 12)[0]
    return json.loads(data[20:20 + n]), memoryview(data)[20 + n + 8:]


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
    kind, c = p['shader'], np.asarray(colour, float)
    if kind == 'wood':
        if name == 'bark':
            return library('oak_bark', c)
        # Weathered towards grey as the file's; its grain drawn as coarse as hewn oak's.
        c = 1.2 * mix(c, np.array((.2, .17, .14)) * c.mean() / .17, p['grey'])
        return library('weathered_oak', c, scale=3 if name == 'timber' else 1.5)
    if kind == 'plaster':
        t = np.asarray(tint if tint is not None else p['light'], float)
        streaked = over('rain_streaks', library('plaster', t, scale=2), amount=.3, color=rgb(mix(t, (.34, .27, .18), .8)), scale=3)
        return over('grime', streaked, amount=.45, color=rgb(mix(t, (.2, .16, .11), .8)), reach=.25)
    if kind == 'masonry' and name in ('stone', 'sand', 'cobble', 'mortar', 'brick'):
        if name == 'mortar':
            return library('concrete', c)
        if name == 'brick':
            return over('grime', library('terracotta', c), amount=.5, reach=.05)
        if name == 'cobble':
            return library('weathered_grey_rock', c, scale=.6)
        if name == 'sand':
            return over('grime', library('limestone', c, roughness=.6, scale=2), amount=.5)
        return over('moss', over('lichen', library('weathered_grey_rock', c), amount=.12, scale=1.5), amount=.45)
    if kind == 'masonry':
        s = 1 / p['scale']
        return dict(type='lambertian', albedo=patterned(fractal(s, 31, s / 64), [(-.45, rgb(c, .6)), (.45, rgb(c, 1.1))]))
    if kind == 'tile':
        c = c * (tint if tint is not None else (1, 1, 1))
        if name.startswith('slate'):
            return over('lichen', library('slate', c), amount=.12)
        # Fired unevenly, then grown over in patches metres across.
        aged = over('lichen', library('terracotta', c), amount=.12, color=[.34, .33, .25], rim=[.42, .41, .33])
        return over('moss', aged, amount=.35 * p['moss_amount'] / .8, scale=2)
    if kind == 'foliage':
        t = p['translucency']
        return dict(type='leaf', reflectance=rgb(c, 1 - t), transmittance=rgb(c, t), roughness=p['rough'])
    if kind == 'glass':
        if 'emission' in p:
            return {'type': 'diffuse-light', 'color': list(p['emission']), 'intensity': p['emission_strength'], 'two_sided': True}
        return dict(type='plastic', albedo=[.025, .028, .028], roughness=p['rough'], normal=relief(fractal(.2, 51, .05, amplitude=.0008)))
    if kind == 'water':
        return dict(type='plastic', albedo=rgb(p['color']), refractive_index=1.33, roughness=.02,
                    normal=relief(fractal(.9, 61, .06, stretch=[1, 1, .45], amplitude=.008), fractal(.14, 62, .03, amplitude=.0008)))
    if kind == 'forest':
        return dict(type='lambertian', albedo=rgb(mix(tint, p['haze_color'], .2)))
    assert kind == 'plain', kind
    if p['metal'] > .5:
        return dict(type='metal', reflective=rgb(p['color']), roughness=p['rough'])
    return dict(type='lambertian', albedo=rgb(p['color'])) if p['rough'] > .6 else dict(type='plastic', albedo=rgb(p['color']), roughness=p['rough'])


# ---------- the ground ----------
def ground(out, P, N, C, F, size=4096, half=(100., 620.)):
    """The ground as a mesh with texture coordinates, its vertex colours as images: one of all of
    it, and one finer of the village. The vertices are a grid, so the colours are resampled on it."""
    xs, zs = np.unique(P[:, 0]), np.unique(P[:, 2])
    assert len(xs) * len(zs) == len(P), 'the ground is not a grid'
    grid = np.zeros((len(zs), len(xs), 3))
    grid[np.searchsorted(zs, P[:, 2]), np.searchsorted(xs, P[:, 0])] = C
    at = (np.arange(size) + .5) / size * 2 - 1

    def resample(h):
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
                f.write(f'v {p[0]:.4f} {p[1]:.4f} {p[2]:.4f}\n')
            for p in P[used]:
                f.write(f'vt {(p[0] / h + 1) / 2:.7f} {(p[2] / h + 1) / 2:.7f}\n')
            for n in N[used]:
                f.write(f'vn {n[0]:.4f} {n[1]:.4f} {n[2]:.4f}\n')
            for t in G:
                f.write('f ' + ' '.join(f'{i}/{i}/{i}' for i in t) + '\n')
        noise = dict(node='add', inputs=[fractal(.25, 71, .004), fractal(6., 72, .2, amplitude=.6)])
        texture = patterned(noise, [(q, dict(texture=path, wrap='clamp')) for q, path in zip((-.7, .7), paths)])
        definition = dict(type='lambertian', albedo=texture, normal=relief(fractal(.25, 71, .004, amplitude=.03)))
        if name == 'village':
            # The colours are grass turning to trodden earth, which is redder than it is green:
            # turf (half the file's own tones, half blades) and a trail's dirt by that.
            t = np.clip((image[..., 0] / image[..., 1] - .8) / .4, 0, 1)
            share = out / 'ground-earth.png'
            Image.fromarray((t * t * (3 - 2 * t) * 255 + .5).astype('u1')[::-1]).save(share)
            turf = dict(type='mix', materials=[definition, dict(type='library', name='lawn')], amount=.5)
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


def few_tints(found, shader_of):
    """The forest's tints, one a tree, as FOREST_TINTS of them."""
    keys = [k for k in found if k[1] and shader_of(k[0]) == 'forest']
    if not keys:
        return found
    counts = np.repeat(np.arange(len(keys)), [len(found[k]) for k in keys])
    label, means = split(np.array([k[1] for k in keys])[counts], FOREST_TINTS)
    label = dict(zip(counts, label))
    for i, k in enumerate(keys):
        found.setdefault((k[0], tuple(means[label[i]])), []).extend(found.pop(k))
    return found


def main():
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument('glb')
    a.add_argument('scene')
    a.add_argument('-o', '--out', type=Path, required=True)
    a.add_argument('--exposure', type=float, default=1.1)
    a = a.parse_args()
    a.out = a.out.resolve()
    (a.out / 'meshes').mkdir(parents=True, exist_ok=True)
    doc, blob = read_glb(a.glb)
    cfg = json.loads(Path(a.scene).read_text())
    prim = [m['primitives'][0] for m in doc['meshes']]
    params = [doc['materials'][p['material']] for p in prim]
    found = few_tints(places(doc), lambda m: params[m]['extras']['shader'])

    parts, objects, materials, names = {}, [], {}, {}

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
        if L is not None and shader == 'wood':
            L = np.stack([-L[:, 1], L[:, 0], L[:, 2]], 1)
        if shader == 'ground':
            for src, definition in ground(a.out, P, N, C, F):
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
            objects.append(dict(type='instances', item=item, places=where,
                                material=named(material(params[m]['name'], params[m]['extras'], colour, tint), params[m]['name'])))

    el, az = math.radians(cfg['sun']['elevation']), math.radians(cfg['sun']['azimuth'])
    sun = [math.sin(az) * math.cos(el), math.sin(el), -math.cos(az) * math.cos(el)]
    # Haze in a shallow layer, a few times clear air's. Thicker, it pales the sky further, but its
    # glow about the sun takes the samples of the sky's light and leaves the shade noisy.
    objects.insert(0, dict(type='skysphere', sun_direction=[round(v, 5) for v in sun], mie_coefficient=6e-5, mie_thickness=600))
    yup = lambda v: [v[0], v[2], -v[1]]
    for name, c in cfg['cameras'].items():
        scene = dict(width=1500, height=1000, supersamples=64, samples_per_chunk=4, chunk_size=32, max_depth=6,
                     path_termination='russian_roulette', adaptive=dict(threshold=.02, min_samples=32),
                     output=dict(exposure=round(a.exposure * EXPOSURE.get(name, 1), 3), tonemap='filmic', saturation=.85),
                     # Blender's lens is for a sensor 36 mm wide; ours the image's height at unit distance.
                     camera=dict(location=yup(c['position']), lookat=yup(c['target']), up=[0, 1, 0],
                                 angle=round(math.atan(36 / c['lens'] / 1.5), 6), aperture=0),
                     # The file's sky is brighter beside its sun than a clear evening's: the sun at two
                     # fifths of its strength (and warm) under the sky of the whole.
                     sun=dict(intensity=14, color=[.42, .39, .36], angular_radius=cfg['sun']['angle'] / 2),
                     materials=materials, objects=objects)
        (a.out / f'{name}.json').write_text(json.dumps(scene))
    print(f"{len(objects)} objects, {sum(len(o.get('places', [])) for o in objects):,} instances, "
          f"{len(materials)} materials, {sum(len(p) for p in parts.values())} meshes; cameras: {', '.join(cfg['cameras'])}")


if __name__ == '__main__':
    main()
