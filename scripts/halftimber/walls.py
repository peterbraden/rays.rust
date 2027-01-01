"""Wall details: timber framing, windows, stonework, doors, gables, planting."""
import math
import numpy as np
from .rng import N, R
from .mesh import FINE, Z, frame
from .regions import ST

D0, D1 = -.05, .05  # beam depth behind and in front of the plaster face
BOXF = [0,3,2,1,4,5,6,7,0,1,5,4,1,2,6,5,2,3,7,6,3,0,4,7]; BOXS = [4]*6


def leaves(K, k, C, size, nrm=None, sp=1.):
    """Scatter small folded blades (straw, dung) at points C."""
    C = np.asarray(C).reshape(-1, 3); m = len(C); a = N.normal(0, 1, (m, 3)); a = a * sp + np.asarray(nrm) * 1.6 if nrm is not None else a
    a /= np.linalg.norm(a, axis=1)[:, None]; b = np.cross(a, N.normal(0, 1, (m, 3))); b /= np.linalg.norm(b, axis=1)[:, None]; c = np.cross(a, b); z = (size * N.uniform(.6, 1.25, m))[:, None]
    V = np.stack([C - b * z, C + c * z * .55 + a * z * .18, C + b * z, C - c * z * .55 + a * z * .18], 1).reshape(-1, 3); i = 4 * np.arange(m)[:, None]; K.add(k, V, (i + np.array([0, 1, 2, 0, 2, 3])).ravel(), [3] * (2 * m), rnd=np.repeat(N.random(m), 4))


rect = lambda a, b, c, d: [(a, b), (c, b), (c, d), (a, d)]
LIT = [0.]  # share of the regional lit-window rate; raise it for evening scenes


HEX = [(math.cos(a), math.sin(a)) for a in np.arange(6) * math.pi / 3]


def clip(P, a, b, c, d):
    """Convex polygon cut to a rectangle."""
    for i, v, s in ((0, a, 1), (0, c, -1), (1, b, 1), (1, d, -1)):
        Q = []
        for p, q in zip(P, P[1:] + P[:1]):
            u, w = s * (p[i] - v), s * (q[i] - v)
            if u >= 0: Q.append(p)
            if u * w < 0: t = u / (u - w); Q.append((p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t))
        P = Q
        if len(P) < 3: return []
    return P


def hexagons(K, F, a, b, c, d, y, mat):
    """Hexagonal panes, each a little out of plane, held by strips of lead."""
    n = max(2, round((c - a) / .105)); r = (c - a) / n / 1.5; h = r * math.sqrt(3); m = int((d - b) / h) + 2; V, T, Z_, LV, LT, LZ = [], [], [], [], [], []; w = .0042; x0 = a - (n * 1.5 * r - (c - a)) / 2
    for i in range(n + 1):
        for j in range(m):
            o = (x0 + i * 1.5 * r, b + (j + (.5 if i % 2 else 0)) * h); P = clip([(o[0] + r * p, o[1] + r * q) for p, q in HEX], a, b, c, d)
            if len(P) < 3: continue
            s, t = N.normal(0, .028, 2); k = len(V); V += [F(p, q, y + (p - o[0]) * s + (q - o[1]) * t) for p, q in P]; T += range(k, k + len(P)); Z_.append(len(P))
            for p, q in zip(P, P[1:] + P[:1]):
                L = math.hypot(q[0] - p[0], q[1] - p[1])
                if L < .004 or (p[0] + q[0], p[1] + q[1]) < (2 * o[0], 2 * o[1]) and a + .01 < (p[0] + q[0]) / 2: continue  # every strip once
                e = (-(q[1] - p[1]) / L * w, (q[0] - p[0]) / L * w); k = len(LV); LV += [F(p[0] - e[0], p[1] - e[1], y + .003), F(q[0] - e[0], q[1] - e[1], y + .003), F(*q, y + .0085), F(*p, y + .0085), F(q[0] + e[0], q[1] + e[1], y + .003), F(p[0] + e[0], p[1] + e[1], y + .003)]; LT += [k, k + 1, k + 2, k + 3, k + 3, k + 2, k + 4, k + 5]; LZ += [4, 4]
    K.add(mat, V, T, Z_); K.add('lead', LV, LT, LZ)
    for q in (.33, .67): z = b + (d - b) * q; K.path('iron', F, [(a, z), (c, z)], .009, y + .008, y + .017, wob=0)


def pane(K, F, a, b, c, d, y, mat):
    """One hand-made pane: very slightly out of plane, so that neighbours reflect differently."""
    t = N.normal(0, .0011, 4); K.add(mat, [F(a, b, y + t[0]), F(c, b, y + t[1]), F(c, d, y + t[2]), F(a, d, y - t[0] + t[1] - t[2] + 2 * t[0] - 2 * t[1] + 2 * t[2])], [0, 1, 2, 3], [4])


def drape(K, F, a, c, z0, z1, y):
    """A gathered curtain panel."""
    n = max(8, int((c - a) / .018)); x = np.linspace(a, c, n); ph = R.random() * 6; f = 2 * math.pi / .085; V = []
    for z, k in ((z0, 1.), (z0 + (z1 - z0) * .5, .8), (z1, .45)): V += [F(u, z, y + .013 * k * math.sin(f * u + ph + .7 * math.sin(9 * u))) for u in x]
    K.add('linen', V, [q for r in (0, 1) for i in range(n - 1) for q in (r * n + i, r * n + i + 1, r * n + n + i + 1, r * n + n + i)], [4] * (2 * (n - 1)))


def window(K, F, a0, b0, a1, b1, lit=False, box=False, shut=None, d=0, cols=2, rows=3, sides=(-1, 1), proud=0., deep=False, plain=False):
    """Casement window in a real opening. deep=True sets it back in a masonry reveal."""
    d += proud; cut = K.open(F, rect(a0, b0, a1, b1)); y = d - .15 if deep and cut else d; B = lambda p, q, w, lo, hi, k='frame': K.path(k, F, [p, q], w, y + lo, y + hi, wob=0); glass = 'glass' if cut else 'leaded'
    for x in (a0, a1): B((x, b0), (x, b1), .09, -.03, .06)
    B((a0 - .045, b1), (a1 + .045, b1), .09, -.03, .066); B((a0 - .06, b0), (a1 + .06, b0), .075, -.03, .1); m = (a0 + a1) / 2; w = (a1 - a0) / cols; f = .048
    def hinges(c, l, r, lo, hi):
        for z in (lo + .16, hi - .16): x = l if c == 0 else r; B((x, z - .035), (x, z + .035), .016, .04, .056, 'iron')
    for c in range(cols):
        l, r = a0 + w * c + (.045 if c == 0 else .004), a0 + w * (c + 1) - (.045 if c == cols - 1 else .004); lo, hi = b0 + .04, b1 - .047
        for x in (l + f / 2, r - f / 2): B((x, lo), (x, hi), f, .004, .046)
        for z in (lo + f / 2, hi - f / 2): B((l + f, z), (r - f, z), f, .006, .043)
        if ST.leaded and not plain: hexagons(K, F, l + f - .004, lo + f - .004, r - f + .004, hi - f + .004, y + .022, glass); hinges(c, l, r, lo, hi); continue
        gx, gz = [l + f - .004, (l + r) / 2, r - f + .004], np.linspace(lo + f - .004, hi - f + .004, rows + 1); B(((l + r) / 2, lo + f), ((l + r) / 2, hi - f), .02, .008, .036)
        for z in gz[1:-1]: B((l + f, z), (r - f, z), .02, .01, .034)
        for i in (0, 1):
            for j in range(rows): pane(K, F, gx[i], gz[j], gx[i + 1], gz[j + 1], y + .022, glass)
        hinges(c, l, r, lo, hi)
    B((m + .012, (b0 + b1) / 2 - .05), (m + .012, (b0 + b1) / 2 + .05), .016, .046, .07, 'iron')
    if cut:
        k = R.random(); h = b1 - b0; v = a1 - a0
        if k < .5: e = R.uniform(.2, .33); drape(K, F, a0 + .02, a0 + v * e, b0 + .02, b1 - .03, y - .07); drape(K, F, a1 - v * e, a1 - .02, b0 + .02, b1 - .03, y - .07)
        elif k < .75: drape(K, F, a0 + .02, a1 - .02, b0 + .02, b0 + h * R.uniform(.42, .55), y - .07)
        if lit and R.random() < LIT[0] * 8: K.add('glow', [F(a0, b0, y - .4), F(a1, b0, y - .4), F(a1, b1, y - .4), F(a0, b1, y - .4)], [0, 1, 2, 3], [4])
    s = .01 + proud if not deep else .02
    if shut:
        w = (a1 - a0) * .5
        for sg, x in [(q, a0 - .07 if q < 0 else a1 + .07) for q in sides]:
            for i in range(4): p = x + sg * w * (i + .5) / 4; K.path(shut, F, [(p, b0 - .02), (p, b1 + .03)], w / 4 - .006, s + .07, s + .1, wob=0)
            for z in (b0 + .18, b1 - .16):
                K.path(shut, F, [(x + sg * .02, z), (x + sg * (w - .02), z)], .07, s + .1, s + .122, wob=0); K.path('iron', F, [(x - sg * .03, z), (x + sg * w * .55, z)], .028, s + .122, s + .13, wob=0)
    if box:  # planter; the vegetation goes in at the anchor
        g = s + .1
        for lo, hi, q in ((g, g + .02, 0), (g + .2, g + .22, 0)): K.prism('timber', rect(a0 - .04, b0 - .24, a1 + .04, b0 - .05), lo, hi, F)
        for x in (a0 - .04, a1 + .02): K.prism('timber', rect(x, b0 - .24, x + .02, b0 - .05), g + .02, g + .2, F)
        K.prism('soil', rect(a0 - .02, b0 - .235, a1 + .02, b0 - .085), g + .02, g + .2, F); p = F((a0 + a1) / 2, b0 - .085, g + .11); u = F(1, 0, 0) - F(0, 0, 0); q = lambda v, h: (K.M[:3, :3] @ v + K.M[:3, 3] * h).round(4).tolist(); K.anchors.append(dict(kind='flowerbox', at=q(p, 1), along=q(u, 0), length=round(float(a1 - a0 + .04), 3), width=.18))


def stones(K,F,w,h,holes=(),row=.27,k='stone',ln=(.3,.7),d=.05,b0=0):
    if k=='stone' and ST.rubble:k,row,ln=ST.rubble,row*.55,(ln[0]*.6,ln[1]*.85)  # split slate: thin courses with sharp edges
    b=b0
    while b<h-.03:
        t=min(row*R.uniform(.8,1.2),h-b);t=h-b if h-b-t<.1 else t;iv=[(0,w)]
        for(x0,y0,x1,y1)in holes:
            if b+t*.6>y0 and b+t*.4<y1:iv=[q for(p,r)in iv for q in((p,min(r,x0)),(max(p,x1),r)) if q[1]-q[0]>.05]
        for p,r in iv:
            while r-p>.02:
                e=R.uniform(*ln);e=r-p if r-p-e<.16 else e;g=.012;o=d+R.uniform(-.015,.02);j=lambda:R.uniform(-.008,.008)
                K.prism(k,[(p+g+j(),b+g+j()),(p+e-g+j(),b+g+j()),(p+e-g+j(),b+t-g+j()),(p+g+j(),b+t-g+j())],-.06,o,F);p+=e
        b+=t


def arch_door(K,F,cx,w,h,b0=0):
    r=w/2;hs=h-r;n=9
    for i in range(6):
        x=cx-r+w*(i+.5)/6;t=hs+math.sqrt(max(r*r-(x-cx)**2,.0));K.path('door',F,[(x,b0),(x,b0+t)],w/6-.008,-.1,.03,wob=0)
    for y in(.45,1.5):K.path('iron',F,[(cx-r+.03,b0+y),(cx+r*.55,b0+y)],.05,.03,.045,wob=0)
    K.path('iron',F,[(cx+r*.68,b0+1.0),(cx+r*.68,b0+1.16)],.035,.03,.09,wob=0)
    for sg in(-1,1):
        y=0
        while y<hs-.02:
            t=min(R.uniform(.28,.42),hs-y);wd=R.uniform(.2,.32);p,q=sorted((cx+sg*r,cx+sg*(r+wd)));K.prism('sand',[(p,b0+y+.008),(q,b0+y+.008),(q,b0+y+t-.008),(p,b0+y+t-.008)],-.08,.1,F);y+=t
    for i in range(n):
        a,b=math.pi*(i+.03)/n,math.pi*(i+.97)/n;q=r+(.36 if i==n//2 else .28)
        K.prism('sand',[(cx+x*math.cos(t),b0+hs+x*math.sin(t)) for x,t in((r,a),(q,a),(q,b),(r,b))],-.08,.11 if i!=n//2 else .15,F)
    K.prism('sand',[(cx-r-.35,b0-.36),(cx+r+.35,b0-.36),(cx+r+.35,b0-.0),(cx-r-.35,b0)],0,.45,F)
    K.prism('sand',[(cx-r-.5,b0-.5),(cx+r+.5,b0-.5),(cx+r+.5,b0-.2),(cx-r-.5,b0-.2)],0,.8,F)


def curve(p,q,bow,n=6):
    p,q=np.array(p,float),np.array(q,float);d=q-p;o=np.array([-d[1],d[0]]);return [p+d*t+o*bow*4*t*(1-t) for t in np.linspace(0,1,n)]


WEIGHT = {'K': 1.45, 'G': 1.25, 'F': 1.3, 'o': 1.45, 'M': 1.6, 'A': 1.35, 'b': .88, 'd': 1.1}


def edges(bays, w):
    """Post positions: the ends of each bay along a wall of width w."""
    e = np.cumsum([0] + [WEIGHT.get(t, 1.) for t in bays]); return e / e[-1] * w


def side_bays(w, lit_back=False):
    """Pattern for a side or rear wall in the current style."""
    s = ST.side; n = max(3, int(round(w / ST.bay))); mid = (s[1:-1] * n)[:n - 2]; return s[0] + mid + s[-1]


def under(K, F, a, b, z0, z1, kind):
    C = lambda p, q, bow, wd=.1: K.path('timber', F, curve(p, q, bow), wd, D0, D1 - .016); a += .06; b -= .06; m, h = (a + b) / 2, (z0 + z1) / 2
    if kind == 'x': C((a, z0), (b, z1), .1); C((b, z0), (a, z1), -.1)
    elif kind == 'k':
        for s in (1, -1): p, q = ((a, z0), (b, z1)) if s > 0 else ((b, z0), (a, z1)); carved(K, F, wave(p, q, -s * .09), .085, (.27, .73), .045, -.016 if s > 0 else -.02)
    elif kind == 'O':  # wheel
        r = min(h - z0, m - a) * .96; t = np.linspace(0, 2 * math.pi, 25); K.path('timber', F, [(m + r * math.cos(x), h + r * math.sin(x)) for x in t], .075, D0, D1 - .012, wob=0)
        for s in (1, -1): p, q = ((a, z0), (b, z1)) if s > 0 else ((b, z0), (a, z1)); K.path('timber', F, wave(p, q, -s * .06), .08, D0, D1 - (.016 if s > 0 else .02))
        K.prism('timber', [(m + .09 * math.cos(x), h + .09 * math.sin(x)) for x in t[:-1]], D0, D1 - .004, F)
    elif kind == 'v': C((a, z1), (m, z0), -.08); C((b, z1), (m, z0), .08)
    elif kind == 'r': C((a, z0), (b, z1), .16, .085); C((b, z0), (a, z1), -.16, .085); K.prism('timber', [(m, h - .15), (m + .15, h), (m, h + .15), (m - .15, h)], D0, D1 - .006, F)
    elif kind == 'f': C((a - .04, z1 - .02), (a + (b - a) * .42, z0), -.05, .12); C((b + .04, z1 - .02), (b - (b - a) * .42, z0), .05, .12)


def carved(K, F, P, wd, horns=(.5,), s=.09, o=-.016, sides=(1, -1)):
    """A brace sawn from a curved plank, with pointed horns left standing on its edges at the given shares of its length."""
    P = np.array(P, float); K.path('timber', F, P, wd, D0, D1 + o); c = np.concatenate([[0], np.cumsum(np.linalg.norm(np.diff(P, axis=0), axis=1))]); at = lambda q: np.array([np.interp(q, c, P[:, 0]), np.interp(q, c, P[:, 1])])
    for i, h in enumerate(horns):
        q = h * c[-1]; p = at(q); d = at(min(q + .03, c[-1])) - at(max(q - .03, 0)); d = d / np.linalg.norm(d); dr = 1 if h < .5 or h == .5 and i % 2 == 0 else -1; d = d * dr
        for e in sides: n = np.array([-d[1], d[0]]) * e * dr; G = lambda x, y: tuple(p + d * x * s + n * (wd * .36 + y * s)); K.prism('timber', [G(-1.1, 0), G(-.35, .42), G(.1, 1.0), G(.75, 1.5), G(.62, .85), G(.72, .4), G(1.15, 0)], D0, D1 + o - .007, F)


def wave(p, q, k=.1, n=13):
    """S-curve from p to q."""
    p, q = np.array(p, float), np.array(q, float); d = q - p; m = np.array([-d[1], d[0]]); return [p + d * t + m * k * math.sin(2 * math.pi * t) for t in np.linspace(0, 1, n)]


def panel(K, F, t, a, b, z0, z1):
    """Fill one windowless bay between two posts; z0 and z1 are the inner faces of sill and plate."""
    T = lambda p, q, wd=.14, o=-.008: K.path('timber', F, [p, q], wd, D0, D1 + o); C = lambda p, q, bow, wd=.15: K.path('timber', F, curve(p, q, bow, 9), wd, D0, D1 - .016)
    h = z1 - z0; w = b - a; m = (a + b) / 2; y = lambda f: z0 + h * f
    if t == 'x': C((a, z0), (b, z1), 0); C((b, z0), (a, z1), 0)
    elif t == 'c':  # curved cross: each brace is an S
        T((a, y(.5)), (b, y(.5)), .13, -.012)
        for s in (1, -1): p, q = ((a, z0), (b, z1)) if s > 0 else ((b, z0), (a, z1)); K.path('timber', F, [(p[0] + (q[0] - p[0]) * (f + .09 * math.sin(2 * math.pi * f)), z0 + h * (f - .05 * math.sin(2 * math.pi * f))) for f in np.linspace(0, 1, 13)], .14, D0, D1 - .016)
    elif t == 'q':
        T((a, y(.5)), (b, y(.5))); under(K, F, a, b, z0, y(.5) - .06, 'x'); c = y(.75) + .03; r = min(w * .5, h * .22)
        for s in (1, -1): C((m + s * r, c), (m, c + r), 0, .1); C((m, c - r), (m + s * r, c), 0, .1)
    elif t in '/\\':
        T((a, y(.55)), (b, y(.55)))
        if t == '/': C((a, z0), (b, z1), -.07)
        else: C((b, z0), (a, z1), .07)
    elif t == 'G':
        T((a, y(.52)), (b, y(.52)), .13, -.014); r = w * .5 - .03
        for s, x in ((1, a), (-1, b)): carved(K, F, wave((x + s * .03, y(.5)), (x + s * r, z0), s * .13), .13, (.45,), .085); carved(K, F, wave((x + s * .03, y(.56)), (x + s * r * .8, z1), -s * .12), .115, (.45,), .07)
    elif t == 'F':
        T((a, y(.5)), (b, y(.5)), .12, -.02)
        for s in (1, -1): p, q = ((a, z0), (b, z1)) if s > 0 else ((b, z0), (a, z1)); carved(K, F, wave(p, q, -s * .1, 17), .125, (.2, .8), .08, -.016 if s > 0 else -.02)
        K.prism('timber', [(m, y(.5) - .2), (m + .17, y(.5)), (m, y(.5) + .2), (m - .17, y(.5))], D0, D1 - .004, F)
    elif t == 'K':
        T((m, z0), (m, z1), ST.post, .002); T((a, y(.54)), (b, y(.54)), .13, -.014); r = min(w * .48, h * .4)
        for s in (1, -1): carved(K, F, curve((m, y(.66)), (m + s * r, z0), s * .1, 9), .135, (.62,), .08); carved(K, F, curve((m, y(.62)), (m + s * r * .85, z1), -s * .13, 9), .115, (.6,), .065)
    elif t == 'o': K.open(F, rect(a + .2, z0 + .1, b - .22, z1 - .1))
    elif t == 'm': T((a, y(.5)), (b, y(.5))); C((a + .02, y(.4)), (a + w * .75, z0), -.12); C((b - .02, y(.4)), (b - w * .75, z0), .12); C((a + .02, y(.6)), (a + w * .45, z1), .1, .13); C((b - .02, y(.6)), (b - w * .45, z1), -.1, .13)
    elif t == 'M':  # long foot braces crossing short head braces on a centre post
        T((m, z0), (m, z1), ST.post, .002); T((a, y(.52)), (b, y(.52)), .13, -.012); r = min(w * .46, h * .4)
        for s in (1, -1): C((m, y(.7)), (m + s * r, z0), s * .09, .16); C((m, y(.58)), (m + s * r * .8, z1), -s * .1, .14)
    elif t == 'A':  # long straight braces lapped over the frame, head and foot
        T((a, y(.5)), (b, y(.5)), .13, -.014); r = w * .56
        for s, x in ((1, a), (-1, b)): C((x, z0 + min(h * .44, r * 1.25)), (x + s * r, z0 - .03), s * -.03, .17); C((x, z1 - min(h * .36, r)), (x + s * r * .85, z1 + .03), s * .03, .15)
    elif t == '|': T((m, z0), (m, z1), .15); T((a, y(.36)), (b, y(.36))); T((a, y(.72)), (b, y(.72)))
    else: T((a, y(.33)), (b, y(.33))); T((a, y(.76)), (b, y(.76)), .13)


def rosette(K, F, x, z, r):
    """Carved half-rosette on the foot of a post."""
    n = 9; t = np.linspace(0, math.pi, 19); K.prism('timber', [(x + r * math.cos(a), z + r * math.sin(a)) for a in t], D0, D1 + .02, F)
    for i in range(n):
        a = math.pi * (i + .5) / n; e = math.pi / n * .4; K.prism(('carved', 'carvedred')[i % 2], [(x + q * math.cos(a + s), z + .015 + q * math.sin(a + s)) for q, s in ((r * .3, -e * .7), (r * .8, -e), (r * .9, 0), (r * .8, e), (r * .3, e * .7))], .05, D1 + .036, F)
    K.prism('carved', [(x + r * .2 * math.cos(a), z + r * .2 * math.sin(a)) for a in t[::2]], .05, D1 + .042, F)


def carved_post(K, F, x, h):
    """Rope-like carving on a corner post."""
    K.path('timber', F, [(x, .1), (x, h - .1)], .33, D0, D1 + .03, wob=0); y = .5
    while y < h - .5: K.prism('carved' if int(y * 50) % 2 else 'carvedred', [(x - .06, y), (x + .06, y + .07), (x + .06, y + .125), (x - .06, y + .055)], .05, D1 + .052, F); y += .1


def bricks(K, F, w, h, clip=None):
    """Brick panels: a running bond over the whole wall, covered by the frame. clip(z) limits it in a gable."""
    holes = K.walls[id(F)]['holes'] if id(F) in K.walls else (); L, H, g = .25 if FINE[0] else .75, .078, .012; O = F(0, 0, 0); U = F(1, 0, 0) - O; Nn = F(0, 0, 1) - O; A = []
    for r in range(int(h / H)):
        z = r * H; lo, hi = clip(z + H) if clip else (0, w)
        if hi - lo < .1: continue
        iv = [(lo, hi)]
        for q in holes:
            (x0, y0), (x1, y1) = q.min(0), q.max(0)
            if z + H > y0 and z < y1: iv = [e for (p, s) in iv for e in ((p, min(s, x0)), (max(p, x1), s)) if e[1] - e[0] > .02]
        for lo, hi in iv: x = np.arange(math.floor(lo / L) * L - (r % 2) * L / 2, hi, L); a = np.maximum(x, lo) + g / 2; b = np.minimum(x + L, hi) - g / 2; k = b - a > .02; A.append(np.stack([a[k], b[k], np.full(k.sum(), z + g / 2), np.full(k.sum(), z + H - g / 2)], 1))
    A = np.concatenate(A); n = len(A); d = N.uniform(.002, .009, n); a, b, c, e = A.T; P = lambda x, z, y: O + x[:, None] * U + z[:, None] * Z + y[:, None] * Nn; o = np.full(n, -.006)
    V = np.stack([P(a, c, o), P(b, c, o), P(b, e, o), P(a, e, o), P(a, c, d), P(b, c, d), P(b, e, d), P(a, e, d)], 1).reshape(-1, 3); f = np.array([4, 5, 6, 7, 0, 1, 5, 4, 1, 2, 6, 5, 2, 3, 7, 6, 3, 0, 4, 7])
    f = f if FINE[0] else f[:4]  # from afar, their faces alone, three to one
    K.add('brickwork', V, (f[None] + 8 * np.arange(n)[:, None]).ravel(), [4] * (len(f) // 4) * n, rnd=np.repeat(N.random(n), 8), loc=V + np.repeat(N.uniform(0, 30, (n, 3)), 8, 0))


def storey(K, F, w, h, bays, opt):
    """One framed storey of a wall."""
    E = edges(bays, w); n = len(bays); hs, hl = .92, min(2.12, h - .3); T = lambda p, q, wd, o=0: K.path('timber', F, [p, q], wd, D0, D1 + o)
    if ST.brick: K.later.append((K.M.copy(), lambda: bricks(K, F, w, h)))
    T((0, .1), (w, .1), .21, .018); T((0, h - .1), (w, h - .1), .2, .015); sh = opt.get('shut')
    for i in range(n + 1):
        band = 0 < i < n and bays[i - 1] == bays[i] == 'b'; x = min(max(E[i], .12), w - .12)
        if i in (0, n) and ST.carved: carved_post(K, F, min(max(E[i], .165), w - .165), h)
        elif band: T((x, .12), (x, hs), ST.post, -.006); T((x, hl), (x, h - .12), ST.post, -.006)
        else: T((x, .12), (x, h - .12), opt.get('corner', .27) if i in (0, n) else ST.post, .004)
    if ST.foot_sun:
        for i in range(1, n):
            if 'd' not in bays[i - 1:i + 1]: rosette(K, F, E[i], .2, min(E[i] - E[i - 1], E[i + 1] - E[i], 1.3) / 2 - .025)
    for i, t in enumerate(bays):
        a, b = E[i], E[i + 1]
        if t in 'wb':
            T((a, hs - .02), (b, hs - .02), .15, -.004); T((a, hl + .08), (b, hl + .08), .14, -.004); under(K, F, a, b, .19, hs - .09, opt.get('under', ST.under))
            l, r = (.03 if t == 'b' and i and bays[i - 1] == 'b' else .13), (.03 if t == 'b' and i < n - 1 and bays[i + 1] == 'b' else .13)
            sides = [s for s, k in ((-1, i - 1), (1, i + 1)) if 0 <= k < n and bays[k] not in 'wbd']
            window(K, F, a + l, hs + .09, b - r, hl - .03, lit=R.random() < opt.get('lit', .12), box=opt.get('box') and R.random() < opt['box'] * (.6 if sh else 1), d=.01, shut=sh, sides=sides, proud=.03 if t == 'b' else 0)
        elif t != 'd': panel(K, F, t, a, b, .18, h - .18)


def gable(K, F, w, H, opt, cut=None):
    """Triangular gable framing; a in 0..w, b from 0. cut is the height where a half-hip starts. opt's `blind` leaves out the windows."""
    hw = lambda z: w / 2 * (1 - z / H); c = w / 2; T = lambda p, q, wd, o=0: K.path('timber', F, [p, q], wd, D0, D1 + o); C = lambda p, q, b, wd=.14: K.path('timber', F, curve(p, q, b), wd, D0, D1 - .016)
    if ST.brick: K.later.append((K.M.copy(), lambda: bricks(K, F, w, (cut or H) - .05, lambda z: (c - hw(z) + .03, c + hw(z) - .03))))
    T((0, .1), (w, .1), .22, .02); top = (c - hw(cut), cut) if cut else (c, H - .12); T((.1, .05), top, .2, .0); T((w - .1, .05), (w - top[0], top[1]), .2, .0); Ht = cut or H; lv = [0]
    while Ht - lv[-1] > 2.6: lv.append(lv[-1] + min(2.15, (Ht - lv[-1]) * .52))
    lv.append(Ht); board = opt.get('boards') and len(lv) > 2
    if cut: T((c - hw(cut), cut - .06), (c + hw(cut), cut - .06), .18, .012)
    for i in range(1, len(lv) - 1): T((c - hw(lv[i]), lv[i]), (c + hw(lv[i]), lv[i]), .2, .014)
    for i in range(len(lv) - 1):
        z0, z1 = lv[i], lv[i + 1]; last = i == len(lv) - 2 and not cut; W1 = hw(z1); hh = z1 - z0
        if board and i:  # vertical boarding
            x = c - hw(z0) + .06
            while x < c + hw(z0) - .1:
                b = R.uniform(.19, .27); m = x + b / 2; t = min(z1 - .05, H * (1 - abs(m - c) / (w / 2)) - .16)
                if t - z0 > .25: K.path('wood', F, [(m, z0 + .02), (m, t)], b - .012, 0, .07 + R.uniform(0, .012), wob=0)
                x += b
            continue
        if last:
            T((c, z0), (c, H - .2), .17)
            if hw(z0) > .9: C((c - hw(z0) * .55, z0 + .1), (c, z0 + hh * .55), .08); C((c + hw(z0) * .55, z0 + .1), (c, z0 + hh * .55), -.08)
            continue
        nb = max(1, int(round(2 * W1 / max(1.0, min(ST.bay, 1.2))))); nb -= (i == 0 and nb % 2 == 0); bw = 2 * W1 / nb * .94 if nb > 1 else 1.12; x0 = c - bw * nb / 2; band = ST.gable_band and nb >= 3 and hh > 1.4
        iswin = [not opt.get('blind') and hh > 1.4 and ((0 < j < nb - 1) if band else nb <= 2 or j % 2 == (nb // 2) % 2 or (abs(j - nb // 2) <= 1 and not opt.get('shut'))) for j in range(nb)]; s = z0 + min(.72, hh * .33)
        for j in range(nb + 1):
            x = x0 + j * bw
            if band and 0 < j < nb and iswin[j - 1] and iswin[j]: T((x, z0), (x, s), .17)
            else: T((x, z0), (x, z1), .17)
        if not ST.brick: C((x0 - .05, z1 - .12), (c - hw(z0 + .1) + .35, z0 + .15), -.06); C((x0 + nb * bw + .05, z1 - .12), (c + hw(z0 + .1) - .35, z0 + .15), .06)
        else: T((c - hw(s), s), (c + hw(s), s), .13, -.006)
        if ST.foot_sun and i == 0:
            for j in range(nb + 1): rosette(K, F, x0 + j * bw, z0 + .2, min(bw / 2 - .03, s - z0 - .3))
        for j in range(nb):
            a, b = x0 + j * bw, x0 + (j + 1) * bw
            if iswin[j]:
                T((a, s), (b, s), .13, -.004); under(K, F, a, b, z0 + .12, s - .05, 'x' if opt.get('under', ST.under) == 'r' else opt.get('under', ST.under))
                l, r = ((.03 if band and iswin[max(j - 1, 0)] and j else .13), (.03 if band and j < nb - 1 and iswin[j + 1] else .13))
                window(K, F, a + l, s + .1, b - r, min(z1 - .17, s + 1.2), lit=R.random() < opt.get('lit', .1), d=.01, rows=2 if hh < 1.9 else 3, box=(i == 0 and opt.get('box') and R.random() < opt['box']), shut=opt.get('shut'), sides=[q for q, k in ((-1, j - 1), (1, j + 1)) if 0 <= k < nb and not iswin[k]])
            else: panel(K, F, ST.fill if hh > 1.4 or ST.fill in '/x.G' else 'x', a, b, z0 + .1, z1 - .1)


def chimney(K,x,y,z0,z1,w=.62,d=.78):
    K.box('mortar',(x-w/2,y-d/2,z0),(x+w/2,y+d/2,z1))
    for o,u,n,l in(((x-w/2,y-d/2),(1,0,0),(0,-1,0),w),((x+w/2,y-d/2),(0,1,0),(1,0,0),d),((x+w/2,y+d/2),(-1,0,0),(0,1,0),w),((x-w/2,y+d/2),(0,-1,0),(-1,0,0),d)):
        stones(K,frame((*o,z0),u,n),l,z1-z0,row=.085,k='brick',ln=(.2,.26),d=.015)
    K.box('sand',(x-w/2-.08,y-d/2-.08,z1),(x+w/2+.08,y+d/2+.08,z1+.1),.006)
    for q in(-.18,.18):K.box('brick',(x-.11,y+q-.11,z1+.1),(x+.11,y+q+.11,z1+.42),.01)
