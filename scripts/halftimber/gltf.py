"""Minimal GLB writer (glTF 2.0), for scripts/make-halftimber-village.py to read. Z-up in, Y-up out. Beside what glTF has, a material's
extras say what it is, a node's how it is tinted, and _LOC gives each piece's own coordinates, along its grain first."""
import json, struct
import numpy as np
from .mesh import smooth_normals
from .palette import MATERIALS, shader, vertex_colour

yup = lambda V: np.stack([V[:, 0], V[:, 2], -V[:, 1]], 1)


class GLB:
    def __init__(s):
        s.bin, s.off = [], 0
        s.j = dict(asset=dict(version='2.0', generator='halftimber'), scene=0, scenes=[dict(nodes=[])], nodes=[], meshes=[], materials=[], accessors=[], bufferViews=[])
        s.mat, s.stats = {}, {}

    def accessor(s, a, kind, ctype, target=34962, **k):
        b = a.tobytes(); b += b'\0' * (-len(b) % 4)
        s.j['bufferViews'].append(dict(buffer=0, byteOffset=s.off, byteLength=len(b), target=target)); s.off += len(b); s.bin.append(b)
        s.j['accessors'].append(dict(bufferView=len(s.j['bufferViews']) - 1, componentType=ctype, count=a.size if kind == 'SCALAR' else len(a), type=kind, **k))
        return len(s.j['accessors']) - 1

    def material(s, name):
        if name not in s.mat:
            m = MATERIALS[name]; ex = {k: v for k, v in m.items() if k not in ('ramp', 'bevel', 'smooth')}; ex['shader'] = shader(name)
            g = dict(name=name, doubleSided=True, pbrMetallicRoughness=dict(metallicFactor=m.get('metal', 0.), roughnessFactor=m['rough']), extras=ex)
            if 'emission' in m: g['emissiveFactor'] = list(m['emission'])
            s.j['materials'].append(g); s.mat[name] = len(s.j['materials']) - 1
        return s.mat[name]

    def mesh(s, name, builder, colour=None):
        V, F, loc, rnd = builder.arrays(True); mat = builder.material; sh = shader(mat)
        P = yup(V).astype('f4'); at = dict(POSITION=s.accessor(P, 'VEC3', 5126, min=P.min(0).tolist(), max=P.max(0).tolist()))
        if MATERIALS[mat].get('smooth'): at['NORMAL'] = s.accessor(yup(smooth_normals(V, F)).astype('f4'), 'VEC3', 5126)
        C = vertex_colour(mat, rnd) if colour is None else np.broadcast_to(colour, (len(V), 3)); C = np.concatenate([C, np.ones((len(V), 1))], 1)
        at['COLOR_0'] = s.accessor((np.clip(C, 0, 1) * 65535 + .5).astype('u2'), 'VEC4', 5123, normalized=True)
        if sh in ('wood', 'paint', 'masonry'): at['_LOC'] = s.accessor(loc.astype('f4'), 'VEC3', 5126)
        s.j['meshes'].append(dict(name=name, primitives=[dict(attributes=at, indices=s.accessor(F.astype('u4'), 'SCALAR', 5125, 34963), material=s.material(mat))]))
        s.stats[name] = len(F)
        return len(s.j['meshes']) - 1

    def node(s, name, parent=None, loc=(0, 0, 0), rot=0., scale=None, mesh=None, extras=None):
        """rot is about the vertical axis, in radians."""
        n = dict(name=name)
        if any(loc): n['translation'] = [float(loc[0]), float(loc[2]), -float(loc[1])]
        if rot: n['rotation'] = [0., float(np.sin(rot / 2)), 0., float(np.cos(rot / 2))]
        if scale: n['scale'] = [float(scale)] * 3
        if mesh is not None: n['mesh'] = mesh
        if extras: n['extras'] = extras
        s.j['nodes'].append(n); i = len(s.j['nodes']) - 1
        (s.j['scenes'][0]['nodes'] if parent is None else s.j['nodes'][parent].setdefault('children', [])).append(i)
        return i

    def model(s, name, K, tints={}):
        """Store an object's meshes once; place() then puts it in the scene any number of times."""
        return [(k, b.material, s.mesh(f'{name}.{k}', b)) for k, b in K.b.items() if b.n]

    def place(s, model, name, parent=None, loc=(0, 0, 0), rot=0., scale=None, tints={}):
        """tints maps a material to a colour for this placement."""
        e = s.node(name, parent, loc, rot, scale)
        for k, mat, m in model: s.node(f'{name}.{k}', e, mesh=m, extras=dict(tint=[float(c) for c in tints[k]]) if k in tints and MATERIALS[mat].get('tint') else None)
        return e

    def kit(s, name, K, parent=None, loc=(0, 0, 0), rot=0., tints={}): return s.place(s.model(name, K), name, parent, loc, rot, None, tints)

    def write(s, path):
        B = b''.join(s.bin); s.j['buffers'] = [dict(byteLength=len(B))]; J = json.dumps(s.j, separators=(',', ':')).encode(); J += b' ' * (-len(J) % 4)
        with open(path, 'wb') as f:
            f.write(struct.pack('<4sII', b'glTF', 2, 28 + len(J) + len(B))); f.write(struct.pack('<I4s', len(J), b'JSON') + J); f.write(struct.pack('<I4s', len(B), b'BIN\0') + B)
