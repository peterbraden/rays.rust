"""Roof surfaces laid tile by tile, with ridge caps, barge boards and rafter ends."""
import math
import numpy as np
from .rng import N, R
from .mesh import FINE, Z, frame
from .regions import ST

def tiles(K,k,fn,ur,S,w=.2,ex=.17,ln=.36,flat=False):
    """Lay individual plain tiles on surface fn(u,s); s runs up-slope."""
    U=[];SS=[]
    for r in range(int(S/ex)+1):
        s=r*ex+.02
        a,b=ur(min(s+.1,S));n=int((b-a)/w+.5)
        if n<1:continue
        u=a+(np.arange(n+(r%2))+(.5 if r%2==0 else 0))*(b-a)/n
        U.append(np.clip(u,a+.03,b-.03));SS.append(np.full(len(u),s))
    U=np.concatenate(U)+0;SS=np.concatenate(SS);m=len(U);e=.02
    P=fn(U,SS);Tu=fn(U+e,SS)-fn(U-e,SS);Ts=fn(U,np.minimum(SS+e,S))-fn(U,np.minimum(SS+e,S)-2*e)
    Tu/=np.linalg.norm(Tu,axis=1)[:,None];Ts/=np.linalg.norm(Ts,axis=1)[:,None];Nn=np.cross(Tu,Ts);Nn/=np.linalg.norm(Nn,axis=1)[:,None]
    if Nn[:,2].mean()<0:Nn=-Nn
    h=w*.485
    o=np.array([(-h,ln),(h,ln),(h,.07),(h*.62,.018),(0,0),(-h*.62,.018),(-h,.07)]) if not flat else np.array([(-h,ln),(h,ln),(h,.05),(h*.6,.0),(0,0),(-h*.6,0),(-h,.05)])
    th=.016 if not flat else .008
    rot=N.normal(0,.018,m);lift=N.uniform(0,.009,m);sh=N.normal(0,.006,m);V=np.zeros((m,14,3))
    for i,(a,b) in enumerate(o):
        A=a+rot*(b-ln);Bk=b+sh;H=lift+.012+(1-b/ln)*(.034 if not flat else .018)
        V[:,i]=P+Tu*A[:,None]+Ts*Bk[:,None]+Nn*(H+th)[:,None];V[:,i+7]=V[:,i]-Nn*th
    F=list(range(7))+sum([[i,i+7,(i+1)%7+7,(i+1)%7] for i in range(1,7)],[]);Sz=[7]+[4]*6
    if not FINE[0]: F=F[:7]+[4,11,12,5,3,10,11,4];Sz=[7,4,4]  # the face and its lower edge
    # tiles whose head would pass the ridge are shortened
    L=(np.array(F)[None]+14*np.arange(m)[:,None]).ravel();top=P[:,2].max()+.09;V[:,:,2]=np.minimum(V[:,:,2],top)
    K.add(k,V.reshape(-1,3),L,np.tile(Sz,m),rnd=np.repeat(N.random(m),14))


def slates(K, k, fn, ur, S, ex=(.2, .125), w=(.27, .17)):
    """Old German slating: pieces cut to a curve, laid in slightly rising courses, large at the eaves and small at the ridge."""
    U, A, H, E = [], [], [], []; s = .02; r = 0
    while s < S:
        q = s / S; e, v = ex[0] + (ex[1] - ex[0]) * q, w[0] + (w[1] - w[0]) * q; a, b = ur(min(s + e * .6, S)); n = int((b - a) / v + .5)
        if n >= 1:
            x = a + (np.arange(n + 1) + (.5 if r % 2 else 0)) * (b - a) / n + N.normal(0, .012, n + 1); x = x[(x > a - .02) & (x < b + .02)]; U.append(np.clip(x, min(a + v * .36, (a + b) / 2), max(b - v * .36, (a + b) / 2))); A.append(np.full(len(x), s)); H.append(np.full(len(x), v * .56)); E.append(np.full(len(x), e))
        s += e; r += 1
    U, A, H, E = (np.concatenate(q) for q in (U, A, H, E)); m = len(U); e = .02; P = fn(U, A); Tu = fn(U + e, A) - fn(U - e, A); q = np.minimum(A + e, S); Ts = fn(U, q) - fn(U, q - 2 * e); Tu /= np.linalg.norm(Tu, axis=1)[:, None]; Ts /= np.linalg.norm(Ts, axis=1)[:, None]; Nn = np.cross(Tu, Ts); Nn /= np.linalg.norm(Nn, axis=1)[:, None]; flip = Nn[:, 2].mean() < 0; Nn = -Nn if flip else Nn
    o = [(-1, 1), (1, 1), (1, .2), (.72, .06), (.3, 0), (-.15, .03), (-.6, .14), (-1, .34)]; c = len(o); rot = .05 + N.normal(0, .022, m); lift = N.uniform(0, .006, m); V = np.zeros((m, 2 * c, 3)); ln = np.minimum(E * 2.1, S - A + .05)
    for i, (x, z) in enumerate(o): X = x * H; Y = z * ln if z == 1 else z * E * 1.05; X, Y = X - rot * (Y - ln), Y + rot * X; V[:, i] = P + Tu * X[:, None] + Ts * Y[:, None] + Nn * (lift + .02 + (1 - np.clip(Y / ln, 0, 1)) * .018)[:, None]; V[:, i + c] = V[:, i] - Nn * .007
    F = list(range(c)) + [j for i in range(1, c) for j in (i, i + c, (i + 1) % c + c, (i + 1) % c)]; F, Sz = (F, [c] + [4] * (c - 1)) if FINE[0] else (F[:c], [c]); V[:, :, 2] = np.minimum(V[:, :, 2], P[:, 2].max() + .09); K.add(k, V.reshape(-1, 3), (np.array(F)[None] + 2 * c * np.arange(m)[:, None]).ravel(), np.tile(Sz, m), rnd=np.repeat(N.random(m), 2 * c))


def pantiles(K, k, fn, ur, S, w=.23, ex=.3):
    """S-shaped interlocking tiles, all aligned up the slope."""
    a0, b0 = ur(0.); n = max(2, int(round((b0 - a0) / w))); w = (b0 - a0) / n; m = 7 if FINE[0] else 4; q = np.linspace(-.5, .5, m) * w * 1.04; prof = .026 * np.cos(2 * np.pi * np.linspace(-.5, .5, m) - .6); U, SS = [], []
    for r in range(int(S / ex) + 1):
        s = r * ex + .02; a, b = ur(min(s + ex * .6, S)); u = a0 + (np.arange(n) + .5) * w; u = u[(u > a) & (u < b)]; U.append(u); SS.append(np.full(len(u), s))
    U, SS = np.concatenate(U), np.concatenate(SS); c = len(U); e = .02; P = fn(U, SS); Tu = fn(U + e, SS) - fn(U - e, SS); Ts = fn(U, np.minimum(SS + e, S)) - fn(U, np.minimum(SS + e, S) - 2 * e)
    Tu /= np.linalg.norm(Tu, axis=1)[:, None]; Ts /= np.linalg.norm(Ts, axis=1)[:, None]; Nn = np.cross(Tu, Ts); Nn /= np.linalg.norm(Nn, axis=1)[:, None]; Nn = -Nn if Nn[:, 2].mean() < 0 else Nn; j = N.normal(0, .005, c); V = []
    for b, lift, th in ((ex * 1.12, .03, 0), (0., .05, 0), (0., .05, -.02)):
        for x, z in zip(q, prof): V.append(P + Tu * (x + j)[:, None] + Ts * b + Nn * (z + lift + th))
    V = np.stack(V, 1); V[:, :, 2] = np.minimum(V[:, :, 2], P[:, 2].max() + .1); F = [x for r in (0, 1) for i in range(m - 1) for x in (r * m + i, r * m + i + 1, r * m + m + i + 1, r * m + m + i)]
    K.add(k, V.reshape(-1, 3), (np.array(F)[None] + 3 * m * np.arange(c)[:, None]).ravel(), [4] * (2 * (m - 1) * c), rnd=np.repeat(N.random(c), 3 * m))


def cover(K, tile, fn, ur, S, tw=.2):
    if tile == 'pantile': pantiles(K, tile, fn, ur, S)
    elif tile == 'slate' and ST.scales: slates(K, tile, fn, ur, S)
    else: tiles(K, tile, fn, ur, S, w=tw, ex=.17, flat=tile == 'slate')


def caps(K, mat, P0, P1, dz=None, r=.135):
    """Overlapping half-round cap tiles along a ridge or hip."""
    P0, P1 = np.array(P0, float), np.array(P1, float); L = np.linalg.norm(P1 - P0); d = (P1 - P0) / L; u = np.cross(d, [0, 0, 1.]); u /= np.linalg.norm(u); n = np.cross(u, d); m = 9
    a = np.pi * (-.08 + 1.16 * np.arange(m) / (m - 1)); s = 0
    while s < L - .05:
        e = min(s + .36, L); q = R.uniform(-.006, .006); V = []
        for t, rr in ((s, r), (min(e + .03, L), r * .85)):
            c = P0 + d * t; c = c + [0, 0, (dz(c[1]) if dz else 0)]
            V.append(c + np.outer(rr * np.cos(a), u) + np.outer(rr * .95 * np.sin(a) - .035 + q, n))
        F = []
        for i in range(m - 1): F += [i, i + 1, i + 1 + m, i + m]
        K.add(mat, np.concatenate(V), F + list(range(m)), [4] * (m - 1) + [m]); s = e


def gable_roof(K, W, y0, y1, ze, pitch, over=None, sag=.1, tile=None, kick=True, verge=True, tw=.2, hip=0., hip_pitch=62):
    """Ridge along Y; ze is the height where the slope meets the wall plane x=+-W/2.

    hip > 0 cuts that many metres off the top of each gable (a half-hipped roof). Returns the ridge height."""
    over = ST.over if over is None else over; tile = tile or ST.roof; t = math.tan(pitch); zr = ze + t * W / 2 + .16 / math.cos(pitch); xe = W / 2 + over * math.cos(pitch); xk = W / 2 * .72 if kick else 99
    x = np.linspace(xe, 0, 60); z = zr - t * x; z = np.where(x > xk, z + (x - xk) ** 2 * (.32 if kick else 0), z)
    c = np.concatenate([[0], np.cumsum(np.hypot(np.diff(x), np.diff(z)))]); S = c[-1]; ph = R.random() * 6; zh = zr - hip; kp = math.tan(math.radians(hip_pitch))
    ins = lambda q: np.maximum(0, (q - zh) / kp) if hip else 0. * q
    dz = lambda y: -sag * np.sin(np.pi * np.clip((y - y0) / (y1 - y0), 0, 1)) + .018 * np.sin(y * 1.7 + ph) * (sag > 0)
    ih = int(np.argmin(abs(z - zh))) if hip else 59; idx = sorted({0, 14, 28, 40, 50, 59, ih, *((4, 8, 11, 18, 22, 25) if ST.scales else ())}); cap = 'slatecap' if tile == 'slate' else 'cap'
    for sg in (1, -1):
        fn = lambda u, s, sg=sg: np.stack([sg * np.interp(s, c, x), u + 0 * s, np.interp(s, c, z) + dz(u)], -1)
        def ur(s): i = float(ins(np.interp(s, c, z))); return y0 + i, y1 - i
        cover(K, tile, fn, ur, S - .05, tw); g = []
        for off in (-.005, -.09):
            for f in np.linspace(0, 1, 14):
                for i in idx: q = float(ins(z[i])); y = y0 + .02 + q + f * (y1 - y0 - .04 - 2 * q); g.append((sg * x[i], y, z[i] + dz(y) + off / math.cos(pitch)))
        K.slab('wood', g, 14, len(idx))
        if verge:
            for y, n in ((y0, -1), (y1, 1)):
                K.path('timber', frame((0, y, 0), (sg, 0, 0), (0, n, 0)), [(x[i], z[i] - .1 / math.cos(pitch)) for i in sorted({0, 14, 28, min(45, ih), ih}) if i <= ih], .2, -.04, .02, wob=0)
        if over > .3:
            for y in np.arange(y0 + .45, y1 - .2, .8):
                K.path('timber', frame((0, y, 0), (sg, 0, 0), (0, 1, 0)), [(W / 2 - .1, np.interp(W / 2 - .1, x[::-1], z[::-1]) - .22), (xe - .06, z[0] - .17)], .12, -.05, .05, wob=0)
    if ST.finials:
        from .rhine import finial
        for y in ((y0, y1) if over > .3 else (y0,) if W > 2 else ()): i = float(ins(zr)) + .12; finial(K, 0, y + (i if y == y0 else -i), zr + dz(y) + .05, min(1., .5 + W / 14))
    top = float(ins(zr)); caps(K, cap, (0, y0 + top, zr), (0, y1 - top, zr), dz)
    if hip:
        hw = hip / t; hp = math.radians(hip_pitch); Sh = hip / math.sin(hp)
        for ye, sg in ((y0, 1), (y1, -1)):
            fn = lambda u, s: np.stack([u + 0 * s, ye + sg * (s - .3) * math.cos(hp), zh + (s - .3) * math.sin(hp)], -1)
            cover(K, tile, fn, lambda s: (-hw * (1 - max(0, s - .3) / Sh) - .02, hw * (1 - max(0, s - .3) / Sh) + .02), Sh + .22, tw)
            lo = (ye - sg * .13, zh - .25); A = [(-hw - .02, *lo), (hw + .02, *lo), (0, ye + sg * top, zr)]; V = A + [(a, b + sg * .06, q - .07) for a, b, q in A]
            K.add('wood', V, [0, 1, 2, 5, 4, 3, 0, 3, 4, 1, 1, 4, 5, 2, 2, 5, 3, 0], [3, 3, 4, 4, 4], closed=True)
            for q in (-1, 1): caps(K, cap, (q * hw, ye, zh + .03), (0, ye + sg * top, zr), r=.12)
    return zr


def pent(K, F, w, z, out=.62, drop=.42):
    """Narrow tiled roof across a gable, sheltering the windows below it."""
    O = F(0, 0, 0); U = F(1, 0, 0) - O; n = F(0, 0, 1) - O; S = math.hypot(out, drop); g = .12
    fn = lambda u, s: O + u[:, None] * U + n * (out * (1 - s / S))[:, None] + Z * (z - drop + drop * s / S)[:, None]
    tiles(K, 'tile' if ST.roof != 'slate' else 'slate', fn, lambda s: (-g, w + g), S - .02, w=.2, ex=.16, flat=ST.roof == 'slate')
    V = [F(a, z - drop * q - o, out * q) for o in (.01, .06) for a, q in ((-g, 0), (w + g, 0), (w + g, 1), (-g, 1))]; K.add('wood', V, [0, 1, 2, 3, 7, 6, 5, 4, 0, 4, 5, 1, 1, 5, 6, 2, 2, 6, 7, 3, 3, 7, 4, 0], [4] * 6, closed=True)
    for a in np.linspace(.1, w - .1, max(3, int(w / 1.3))): K.path('timber', frame(F(a, 0, 0), n, U), [(0, z - .62), (out - .08, z - drop - .07)], .09, -.045, .045, wob=0)


def flying_rafters(K, W, y, sg, ze, pitch, depth):
    """Struts and an outer tie carrying a deep roof overhang at a gable."""
    t = math.tan(pitch)
    for f in (.12, .55):
        z = ze + t * W / 2 * f; x = W / 2 * (1 - f) - .1
        for s in (-1, 1): G = frame((s * x, y, 0), (0, sg, 0), (1, 0, 0)); K.path('timber', G, [(-.05, z), (depth - .05, z)], .13, -.065, .065, wob=0); a, b = np.array([0, z - .85]), np.array([depth - .15, z - .05]); K.path('timber', G, [a + (b - a) * q + np.array([.12, -.1]) * 4 * q * (1 - q) for q in np.linspace(0, 1, 7)], .1, -.045, .045, wob=0)
    f = .55; z = ze + t * W / 2 * f; x = W / 2 * (1 - f); K.path('timber', frame((0, y + sg * (depth - .12), 0), (1, 0, 0), (0, sg, 0)), [(-x, z), (x, z)], .13, -.05, .05, wob=0)


def horse_heads(K, y, sg, zr):
    """Crossed boards carved as horse heads at the gable top."""
    F = frame((0, y, zr), (1, 0, 0), (0, sg, 0)); P = [(-.45, -.62), (-.3, -.7), (.36, .18), (.62, .2), (.68, .32), (.5, .42), (.42, .56), (.33, .46), (.18, .36), (.04, .1)]
    for s in (1, -1): K.prism('wood', [(s * a, b) for a, b in P][::s], .02 if s > 0 else .055, .05 if s > 0 else .085, F)
