"""Whole buildings: the parametric house and the village church."""
import math
import numpy as np
from .rng import N, R
from .mesh import Kit, Z, frame
from .regions import ST
from .roofs import caps, flying_rafters, gable_roof, horse_heads, pent, tiles
from .walls import BOXF, BOXS, D0, D1, arch_door, bricks, edges, side_bays, chimney, curve, gable, rect, leaves, stones, storey, window

def house(W,L,ground='stone',hg=2.9,floors=1,hu=2.6,jet=.35,pitch=54,front=None,gfront=None,sidebays=None,door=0,opt={},dorm=0,chim=(1.2,.6),sign=False,shut=None,base=.35,eaves=False,hip=0.,found=1.,barnpart=0.,gate=0.,farm=False,band=False,plain=False,timber=None,pents=True,stallbrick=False,oriel=False,cross=()):
    """Gable faces -Y, centred on x=0, body runs to y=L.

    eaves=True turns the long side (x=+W/2) to the street, with the door there. hip half-hips the gables;
    oriel puts a turret on the corner +x of the front; cross lists (position, width) of gables on the long side.
    plain=True plasters the upper floors; barnpart metres at the far end are stable and barn."""
    K=Kit({**ST.alias(),**({'timber':timber} if timber else {})});opt=dict(opt,shut=shut or ST.shut if ST.shut else None);p=math.radians(pitch);z=base;h=hg;bp=barnpart
    walls=lambda y0,z0:[(frame((-W/2,y0,z0),(1,0,0),(0,-1,0)),W),(frame((W/2,y0,z0),(0,1,0),(1,0,0)),L-y0-bp*(z0>=base)),(frame((W/2,L,z0),(-1,0,0),(0,1,0)),W),(frame((-W/2,L-bp*(z0>=base),z0),(0,-1,0),(-1,0,0)),L-y0-bp*(z0>=base))]
    K.box('mortar',(-W/2-.03,-.03,-found),(W/2+.03,L+.03,base))
    for F,w in walls(0,-found):stones(K,F,w,base+found,d=.1,row=.33,ln=(.4,.9))
    if bp:K.box('mortar',(-W/2,L-bp,base),(W/2,L,base+hg+hu*floors))
    ti=lambda i,t:(t,0. if bp else t) if i==1 else (0. if bp else t,t) if i==3 else (0.,0.)  # side walls butt against the gable walls
    rooms(K,W,0,L-bp,base,hg,.35 if ground!='timber' else .18);di=1 if eaves else 0;dx=(L if eaves else W)/2+door;dw=1.25;dh=2.3
    for i,(F,w) in enumerate(walls(0,base)):
        if bp and i==2:continue  # the barn closes this end
        n=int(round(w/2.3));wins=[];t=.35 if ground!='timber' else .18;e,f=ti(i,t)
        K.wall('mortar' if ground=='stone' else 'plaster',F,rect(e,0,w-f,hg),t)
        for j in range(n):
            c=w*(j+.5)/n
            if i==di and abs(c-dx)<1.45 or band and w-dx>3.7 and i==di and c>dx:continue
            wins.append((c-.5,.95,c+.5,2.15))
        if ground=='timber':
            bs=gfront if i==di and gfront else side_bays(w)
            if i==di:
                E=edges(bs,w)
                if 'd' in bs:q=bs.index('d');bw=E[q+1]-E[q];dx=(E[q]+E[q+1])/2
                storey(K,F,w,hg,bs,opt)
                if gate:great_door(K,F,w/2,gate,hg)
                if 'd' in bs:
                    K.prism('timber',[(dx-bw/2+.05,0),(dx+bw/2-.05,0),(dx+bw/2-.05,2.35),(dx-bw/2+.05,2.35)],.0,.066,F)
                    for q in range(5):
                        e=(bw-.36)/5;x=dx-(bw-.36)/2+e*(q+.5);K.path('door',F,[(x,.03),(x,2.0)],e-.008,.05,.09,wob=0)
                    K.path('iron',F,[(dx+.3,.95),(dx+.3,1.12)],.035,.09,.14,wob=0);K.prism('sand',[(dx-.8,-.35),(dx+.8,-.35),(dx+.8,0),(dx-.8,0)],0,.55,F);K.prism('sand',[(dx-.95,-.6),(dx+.95,-.6),(dx+.95,-.17),(dx-.95,-.17)],0,.9,F)
            else:storey(K,F,w,hg,bs,opt)
        else:
            holes=[(a-.17,b-.17,c+.17,d+.2) for a,b,c,d in wins]+([(dx-dw/2-.24,0,dx+dw/2+.24,dh+.26)] if i==di else [])
            if ground=='stone':stones(K,F,w,hg,holes)
            else:
                for x in(0,w):
                    y=0;q=0
                    while y<hg-.05:
                        t=min(.36,hg-y);e=.55 if q%2 else .34;a,b=(0,e) if x==0 else(w-e,w);K.prism('sand',[(a,y+.006),(b,y+.006),(b,y+t-.006),(a,y+t-.006)],-.05,.035,F);y+=t;q+=1
            if band and w-dx>3.7 and i==di:window_band(K,F,dx+1.35,w-.5,opt,shut)
            for a,b,c,d in wins:
                stone_frame(K,F,a,b,c,d)
                window(K,F,a,b,c,d,lit=R.random()<opt.get('lit',.12)*1.5,box=opt.get('box') and i in(0,1,3) and R.random()<opt['box'],shut=shut,deep=True)
            if i==di:arch_door(K,F,dx,dw,dh)
    z=base+hg;y0=0
    for f in range(floors):
        yo=y0;y0-=jet;rooms(K,W,y0,L-bp,z,hu,.18)
        if jet:
            for x in np.linspace(-W/2+.14,W/2-.14,int(W/ST.joists)):K.box('timber',(x-.09,y0-.02,z-.2),(x+.09,yo+.3,z),.006)
            Fj=frame((-W/2,y0,z-.0),(1,0,0),(0,-1,0));K.box('timber',(-W/2,yo-.06,z-.34),(W/2,yo+.12,z-.19),.004)
            # brackets stand under posts, clear of the windows and door below
            pat=front[(f-1)%len(front)] if f else gfront;below=list(edges(pat,W)) if pat else [W*q/int(round(W/2.3)) for q in range(int(round(W/2.3))+1)];step=1 if ST.every_post or below[1]-below[0]>1.5 else 2
            xs=[min(max(-W/2+q,-W/2+.14),W/2-.14) for q in sorted({*below[::step],below[-1]})]
            for x in [q for q in xs if f or abs(q+W/2-dx)>(.5 if gfront else 1.05)]:
                Fk=frame((x,yo,z),(0,-1,0),(1,0,0));K.path('timber',Fk,curve((-.02,-.85),(jet-.04,-.2),-.14),.14,-.085,.085,wob=0)
        for i,(F,w) in enumerate(walls(y0,z)):
            if bp and i==2:continue
            t=.35 if plain else .18;e,g=ti(i,t)
            K.wall('plaster',F,rect(e,0,w-g,hu),t)
            if plain:
                n=max(2,int(round(w/2.4)))
                for j in range(n):a=w*(j+.5)/n-.48;stone_frame(K,F,a,.75,a+.96,1.95);window(K,F,a,.75,a+.96,1.95,lit=R.random()<opt.get('lit',.1),deep=True,shut=shut or ST.shut)
                continue
            bs=front[f%len(front)] if i==di and front else side_bays(w)
            if oriel and i==(1-di):bs='o'+bs[1:] if i==1 else bs[:-1]+'o'
            storey(K,F,w,hu,bs,opt)
        z+=hu
    H=math.tan(p)*W/2;yg=y0-(.12 if jet else 0)
    F=frame((-W/2,yg,z),(1,0,0),(0,-1,0));cut=H-hip-.12 if hip else None;a=cut/math.tan(p) if hip else 0
    tri=[(0,0),(W,0),(W-a,cut),(a,cut)] if hip else [(0,0),(W,0),(W/2,H)];K.wall('plaster',F,tri,.18);K.box('wood',(-W/2+.18,yg+.16,z+.005),(W/2-.18,L-.18,z+.14))
    eaves_boards(K,W,yg-ST.verge,L+max(.35,ST.verge*.6),yg+.1,L-.05,z,p,opt.get('sag',.11))
    if farm or ST.boarded and hip:opt['boards']=True
    Fb=frame((W/2,L,z),(-1,0,0),(0,1,0));K.wall('plaster',Fb,tri,.18);(plain_gable if plain else gable)(K,F,W,H,opt,cut)
    if not bp:(plain_gable if plain else gable)(K,Fb,W,H,dict(boards=opt.get('boards')),cut)
    if pents=='first':pent(K,frame((-W/2,yg,0),(1,0,0),(0,-1,0)),W,base+hg+.3,out=.5,drop=.38)
    if oriel or cross:
        from . import rhine
        if oriel:rhine.turret(K,W/2-.5,y0+.5,base+hg,[hu]*floors,opt)
        for q,(y,w) in enumerate(cross):rhine.cross_gable(K,W/2,y,z,w,p+math.radians(1.5*(q%2)),opt)
    if ST.pents and pents and not plain and (floors or not eaves):
        for q in range(floors+(ground!='timber' and floors>0)):pent(K,frame((-W/2,yg,0),(1,0,0),(0,-1,0)),W,base+hg+hu*(q+(ground=='timber'))+.28)
    if ST.flying and not hip:flying_rafters(K,W,yg,-1,z,p,ST.verge)
    if bp:barn_end(K,W,L,bp,base,z,H,p,stallbrick)
    zr=gable_roof(K,W,yg-ST.verge,L+max(.35,ST.verge*.6),z,p,sag=opt.get('sag',.11),hip=hip)
    if chim:chimney(K,chim[0],L*chim[1],zr-abs(chim[0])*math.tan(p)-.8,zr+.75)
    if dorm:
        M0=K.M.copy()
        for sg in(1,-1):
            for i in range(dorm):
                y=L*(i+.5)/dorm*.86+L*.05;dW=1.5;dx_=W/2*.74;zb=z+math.tan(p)*(W/2-dx_)+.12
                th=sg*math.pi/2;c,s=math.cos(th),math.sin(th);M=np.eye(4);M[:2,:2]=[[c,-s],[s,c]];M[:3,3]=(sg*dx_,y,zb);K.M=M0@M
                h1=1.15;q=math.radians(48);HH=math.tan(q)*dW/2;F=frame((-dW/2,0,0),(1,0,0),(0,-1,0));K.wall('plaster',F,[(0,-.2),(dW,-.2),(dW,h1),(dW/2,h1+HH),(0,h1)],1.9)
                for a,b,wd in(((.08,0),(.08,h1),.17),((dW-.08,0),(dW-.08,h1),.17),((0,.05),(dW,.05),.14),((0,h1),(dW,h1),.15),((dW/2,h1),(dW/2,h1+HH-.1),.12)):K.path('timber',F,[a,b],wd,D0,D1)
                window(K,F,.24,.2,dW-.24,h1-.14,d=.01,rows=2,lit=R.random()<.2)
                gable_roof(K,dW,-.22,1.95,h1,q,over=.2,sag=0,kick=False);K.M=M0
    if sign:
        F=frame((W/2-1.0,-.0,base+2.55),(0,-1,0),(1,0,0));K.path('iron',F,[(0,.3),(1.25,.3)],.035,-.018,.018,wob=0);K.path('iron',F,curve((0,-.25),(1.0,.3),.18,10),.026,-.013,.013,wob=0)
        t=np.linspace(0,2*math.pi,25);K.path('gold',F,[(.88+.3*math.cos(a),-.14+.3*math.sin(a)) for a in t],.045,-.025,.025,wob=0);K.prism('door',[(.88+.28*math.cos(a),-.14+.28*math.sin(a)) for a in t[:-1]],-.015,.015,F)
        K.prism('gold',[(.88+q*math.sin(i*math.pi/6),-.14+q*math.cos(i*math.pi/6)) for i in range(12) for q in[.2 if i%2==0 else .09]],-.03,.03,F)
        for x in(.7,1.06):K.path('iron',F,[(x,.1),(x,.3)],.014,-.007,.007,wob=0)
    if farm and ST.horses:
        top=hip/math.tan(math.radians(62)) if hip else 0
        for y,s in((yg-ST.verge+top,-1),(L+max(.35,ST.verge*.6)-top,1)):horse_heads(K,y,s,zr)
    K.levels=[base+hg*(i>0)+hu*max(0,i-1) for i in range(floors+2)];K.zr=zr;K.size=(W,L);K.eaves=eaves;K.jut=.42 if eaves else jet*floors+.5;K.finish()
    return K


def eaves_boards(K, W, r0, r1, y0, y1, z, p, sag):
    """Boarding from the wall top to the underside of the roof, following its flare and sag. r0 and r1 are the ends of the roof."""
    x = W / 2 - np.array([.02, .16]); under = (math.tan(p) * (W / 2 - x) + .07 / math.cos(p) + .32 * np.maximum(0, x - W / 2 * .72) ** 2).min(); n = max(6, int((y1 - y0) / .8)); e = np.linspace(y0, y1, n + 1)
    for a, b in zip(e, e[1:]):
        h = under - sag * math.sin(math.pi * ((a + b) / 2 - r0) / (r1 - r0)) + .025
        for s in (-1, 1): K.box('wood', (min(s * x[0], s * x[1]), a, z - .01), (max(s * x[0], s * x[1]), b - .004, z + h))


def rooms(K, W, y0, y1, z, h, t):
    """Floor and two partitions of one storey, so that the windows look into rooms."""
    a = W / 2 - t; K.box('wood', (-a, y0 + t, z + .005), (a, y1 - .05, z + .15)); m = (y0 + y1) / 2 + .4; K.box('lime', (.2, y0 + t, z + .15), (.32, y1 - .05, z + h)); K.box('lime', (-a, m, z + .15), (a, m + .12, z + h))


def window_band(K, F, a, b, opt, shut):
    """Coupled windows in a stone frame, with one sill and one lintel."""
    n = max(2, int(round((b - a) / .95))); n = min(n, 5); w = min((b - a) / n, 1.0); z0, z1 = .95, 2.12
    K.prism('sand', [(a - .16, z0 - .17), (a + n * w + .16, z0 - .17), (a + n * w + .16, z0 - .02), (a - .16, z0 - .02)], -.05, .11, F); K.prism('sand', [(a - .16, z1 + .02), (a + n * w + .16, z1 + .02), (a + n * w + .16, z1 + .2), (a - .16, z1 + .2)], -.05, .09, F)
    for i in range(n + 1): x = a + i * w; K.prism('sand', [(x - .08, z0 - .02), (x + .08, z0 - .02), (x + .08, z1 + .02), (x - .08, z1 + .02)], -.05, .085, F)
    for i in range(n): window(K, F, a + i * w + .08, z0, a + (i + 1) * w - .08, z1, lit=R.random() < opt.get('lit', .1) * 1.5, deep=True, box=opt.get('box') and R.random() < .5, shut=shut, sides=[s for s, k in ((-1, 0), (1, n - 1)) if i == k])


def great_door(K, F, c, w, hg):
    """Wide wagon door with a segmental timber lintel."""
    h = min(hg - .15, 2.9); a = w / 2; K.prism('timber', [(c - a - .24, -.3), (c + a + .24, -.3), (c + a + .24, hg - .02), (c - a - .24, hg - .02)], -.02, .085, F); t = lambda x: h - .32 * (abs(x) / a) ** 2; n = 14; e = w / n
    for i in range(n): x = -a + e * (i + .5); K.path('door', F, [(c + x, -.28), (c + x, t(x))], e - .012, .06, .11, wob=0)
    for s in (-1, 1):
        for y in (.15, 1.9): K.path('iron', F, [(c + s * a, y), (c + s * .3, y)], .06, .105, .128, wob=0)


def stone_frame(K, F, a, b, c, d):
    """Stone surround for a window from (a, b) to (c, d)."""
    for poly in ([(a - .17, b - .17), (c + .17, b - .17), (c + .17, b - .02), (a - .17, b - .02)], [(a - .17, d + .02), (c + .17, d + .02), (c + .17, d + .2), (a - .17, d + .2)], [(a - .16, b), (a - .02, b), (a - .02, d), (a - .16, d)], [(c + .02, b), (c + .16, b), (c + .16, d), (c + .02, d)]): K.prism('sand', poly, -.05, .085, F)


def plain_gable(K, F, w, H, opt, cut=None):
    for x, z, s in ((w / 2 - 1.25, .7, 1.), (w / 2 + 1.25, .7, 1.), (w / 2, 3.1, .8)):
        if z + 1.3 * s < (cut or H) - .6: stone_frame(K, F, x - .42 * s, z, x + .42 * s, z + 1.15 * s); window(K, F, x - .42 * s, z, x + .42 * s, z + 1.15 * s, deep=True, rows=2, lit=R.random() < .15)


def barn_end(K, W, L, bp, base, z, H, p, brick=False):
    """Stable and threshing floor under the same roof as the dwelling."""
    y0 = L - bp
    for o, u, n, w, face in (((W / 2, y0), (0, 1, 0), (1, 0, 0), bp, 1), ((-W / 2, L), (0, -1, 0), (-1, 0, 0), bp, 1), ((W / 2, L), (-1, 0, 0), (0, 1, 0), W, 0)):
        F = frame((*o, base), u, n); h = z - base; gw = min(3.2, w - 1.4) if face else 0; g0 = 1.9; x = .0
        K.path('timber', F, [(0, h - .1), (w, h - .1)], .2, D0, .1); K.path('timber', F, [(.11, 0), (.11, h)], .22, D0, .1); K.path('timber', F, [(w - .11, 0), (w - .11, h)], .22, D0, .1); c = w / 2
        hole = [(c - gw / 2 - .2, -1, c + gw / 2 + .2, 3.2)] if gw else []
        if brick and face: bricks(K, F, w, g0 + .1)
        else: stones(K, F, w, g0, hole, d=.05)
        x = .22
        while x < w - .25:
            b = min(R.uniform(.2, .28), w - .22 - x); m = x + b / 2; lo = 3.15 if gw and abs(m - c) < gw / 2 + .15 else g0; K.path('wood', F, [(m, lo), (m, h - .15)], b - .012, 0, .065 + R.uniform(0, .012), wob=0) if b > .05 else None; x += b
        if gw: K.M = K.M; great_door(K, F, c, gw, 3.2)
        else:
            x = .1
            while x < W - .1:
                b = R.uniform(.2, .28); m = x + b / 2; t = min(m, W - m) * math.tan(p) - .12; K.path('wood', F, [(m, h - .05), (m, h + t)], b - .012, 0, .065 + R.uniform(0, .012), wob=0) if t > .15 and x + b < W else None; x += b


def lancet(w,h,n=8,cx=0,b=0):
    """Pointed-arch outline, counter-clockwise from bottom left."""
    r=w;hs=h-r*math.sin(math.pi/3);P=[(cx-w/2,b),(cx+w/2,b)]
    P+=[(cx-w/2+r*math.cos(a),b+hs+r*math.sin(a)) for a in np.linspace(0,math.pi/3,n)];P+=[(cx+w/2-r*math.cos(a),b+hs+r*math.sin(a)) for a in np.linspace(math.pi/3,0,n)[1:]];return P


def leaded_glass(K, F, cx, b, w, h, y=-.2):
    """Small panes in lead, set back in the wall; a stone mullion and two bars."""
    P = lancet(w + .03, h + .015, cx=cx, b=b); hs = h - w * .866; half = lambda z: w / 2 if z < hs else max(0., math.sqrt(max(w * w - (z - hs) ** 2, 0)) - w / 2); e = .17; n = int(h / .21)
    K.path('sand', F, [(cx, b), (cx, b + h - .02)], .09, y - .05, y + .07, wob=0)
    for j in range(n):
        z0, z1 = h * j / n, h * (j + 1) / n; r = half(z0); m = max(1, int(round(r / e)))
        for s in (-1, 1):
            for i in range(m): x0, x1 = r * i / m, r * (i + 1) / m; q = half(z1); X = [cx + s * x0, cx + s * x1, cx + s * min(x1, q), cx + s * min(x0, q)]; t = N.normal(0, .0016, 4); K.add('glass', [F(X[0], b + z0, y + t[0]), F(X[1], b + z0, y + t[1]), F(X[2], b + z1, y + t[2]), F(X[3], b + z1, y + t[3])], [0, 1, 2, 3], [4])
            for i in range(1, m + 1): x = r * i / m; K.path('iron', F, [(cx + s * x, b + z0), (cx + s * min(x, half(z1)), b + z1)], .011, y - .004, y + .007, wob=0)
        if j: K.path('iron', F, [(cx - r, b + z0), (cx + r, b + z0)], .03 if j % 5 == 0 else .011, y - .006, y + (.03 if j % 5 == 0 else .007), wob=0)


def lancet_win(K,F,cx,b,w,h,louvre=False):
    K.path('sand',F,lancet(w+.2,h+.14,cx=cx,b=b-.05)[1:]+[(cx-w/2-.1,b-.05)],.24,-.05,.09,wob=0)
    K.prism('sand',[(cx-w/2-.3,b-.22),(cx+w/2+.3,b-.22),(cx+w/2+.3,b-.02),(cx-w/2-.3,b-.02)],-.05,.16,F)
    cut=not louvre and K.open(F,lancet(w,h,cx=cx,b=b))
    if cut:leaded_glass(K,F,cx,b,w,h);return
    K.prism('dark' if louvre else 'leaded',lancet(w,h,cx=cx,b=b),-.02,.015,F)
    if louvre:
        y=b+.12
        while y<b+h-.12:
            hs=h-w*.866;t=max(0,y-b-hs);a=math.sqrt(max(w*w-t*t,0))-w/2 if t>0 else w/2
            if a>.07:
                V=[F(cx-a,y,.0),F(cx+a,y,.0),F(cx+a,y-.12,.1),F(cx-a,y-.12,.1)];V+= [v+Z*.025 for v in V];K.add('wood',V,BOXF,BOXS,closed=True)
            y+=.17
    else:
        K.path('iron',F,[(cx,b),(cx,b+h-.05)],.05,.0,.04,wob=0)
        for y in np.arange(b+.35,b+h-w*.6,.35):K.path('iron',F,[(cx-w/2,y),(cx+w/2,y)],.02,.0,.03,wob=0)


def church(tw=4.6,th=11.5,sh=13,nw=8,nl=14,nh=5.2):
    """Tower front at y=0 facing -Y, nave behind."""
    K=Kit();a=tw/2
    K.box('plaster',(-a,0,-1.5),(a,tw,th))
    T=[(frame((-a,0,0),(1,0,0),(0,-1,0)),0),(frame((a,0,0),(0,1,0),(1,0,0)),1),(frame((a,tw,0),(-1,0,0),(0,1,0)),2),(frame((-a,tw,0),(0,-1,0),(-1,0,0)),3)]
    for F,i in T:
        stones(K,F,tw,.9,d=.12,row=.4,ln=(.5,.9),holes=[(a-1.1,0,a+1.1,3)] if i==0 else [],b0=-1.2)
        for s in(0,1):
            y=.9;q=0
            while y<th-.3:
                t=.42;e=.72 if (q+i)%2 else .42;x0,x1=(0,e) if s==0 else(tw-e,tw);K.prism('sand',[(x0,y+.006),(x1,y+.006),(x1,y+t-.006),(x0,y+t-.006)],-.05,.04+R.uniform(0,.012),F);y+=t;q+=1
        for y,d in((5.0,.12),(th-.12,.2)):K.prism('sand',[(-d,y),(tw+d,y),(tw+d,y+.2),(-d,y+.2)],-.05,d,F)
        for x in(a-.62,a+.62):lancet_win(K,F,x,th-3.1,.78,2.2,True)
        if i!=2:
            c=(a,5.95+.55);ring=[(c[0]+.74*math.cos(t),c[1]+.74*math.sin(t)) for t in np.linspace(0,2*math.pi,41)]
            K.prism('dial',ring[:-1],-.02,.05,F);K.path('gold',F,ring,.06,.0,.085,wob=0)
            for h in range(12):t=h*math.pi/6;K.path('gold',F,[(c[0]+r*math.sin(t),c[1]+r*math.cos(t)) for r in(.52,.66)],.045 if h%3 else .07,.05,.062,wob=0)
            for t,l,w in((math.radians(145),.36,.06),(math.radians(300),.58,.04)):K.path('gold',F,[(c[0],c[1]),(c[0]+l*math.sin(t),c[1]+l*math.cos(t))],w,.065,.078,wob=0)
    F=T[0][0];K.prism('sand',lancet(2.2,3.25,cx=a),-.05,.14,F);K.prism('door',lancet(1.5,2.75,cx=a),-.02,.16,F);
    for i in range(1,6):x=a-.75+1.5*i/6;K.path('iron',F,[(x,.02),(x,2.0)],.012,.15,.165,wob=0)
    for y in(.5,1.6):K.path('iron',F,[(a-.68,y),(a+.68,y)],.06,.15,.175,wob=0)
    K.prism('sand',[(a-1.5,-.4),(a+1.5,-.4),(a+1.5,.0),(a-1.5,.0)],0,.7,F);K.prism('sand',[(a-1.8,-.5),(a+1.8,-.5),(a+1.8,-.17),(a-1.8,-.17)],0,1.15,F)
    spire(K,0,a,th+.08,a,sh)
    # nave
    y0=tw-.2;y1=y0+nl;K.wall('plaster',frame((-nw/2,y0,0),(1,0,0),(0,-1,0)),rect(0,-1.5,nw,nh),.5);K.wall('plaster',frame((nw/2,y1,0),(-1,0,0),(0,1,0)),rect(0,-1.5,nw,nh),.5);K.box('stone',(-nw/2+.3,y0+.3,-1.5),(nw/2-.3,y1-.3,.1));p=math.radians(55);H=math.tan(p)*nw/2
    K.prism('plaster',[(0,0),(nw,0),(nw/2,H)],-nl,0,frame((-nw/2,y0,nh),(1,0,0),(0,-1,0)))
    for F,w in((frame((nw/2,y0,0),(0,1,0),(1,0,0)),nl),(frame((-nw/2,y1,0),(0,-1,0),(-1,0,0)),nl)):
        K.wall('plaster',F,rect(.5,-1.5,w-.5,nh),.5);stones(K,F,w,.8,d=.1,row=.4,ln=(.5,.9),b0=-1.2);n=4;K.prism('sand',[(0,nh-.25),(w,nh-.25),(w,nh-.02),(0,nh-.02)],-.05,.14,F)
        for i in range(n):lancet_win(K,F,w*(i+.5)/n,1.6,1.05,2.7)
        for i in range(n+1):
            x=min(max(w*i/n,.35),w-.35);Fb=frame(F(x,0,0),F(0,0,1)-F(0,0,0),F(1,0,0)-F(0,0,0));K.prism('mortar',[(0,-.4),(.78,-.4),(.78,2.0),(.5,2.5),(.5,3.7),(0,4.4)],-.27,.27,Fb)
            for q,(e,h0,h1_) in enumerate(((.8,-.3,2.0),(.52,2.45,3.7))):stones(K,frame(F(x-.29,0,e-.02),F(1,0,0)-F(0,0,0),F(0,0,1)-F(0,0,0)),.58,h1_,row=.36,ln=(.25,.6),d=.04,b0=h0)
    for sg in(1,-1):
        F=frame((sg*a,y0,0),(sg,0,0),(0,-1,0));stones(K,F,nw/2-a,.8,d=.1,row=.4,b0=-1.2)
    gable_roof(K,nw,y0-.12,y1+.3,nh,p,over=.45,sag=.06)
    K.size=(nw,y1);K.eaves=False;K.jut=1.2;K.finish()
    return K


def spire(K, cx, cy, zb, a, sh, cross=True):
    """Broach spire on a square tower of half-width a: square at the eaves, octagonal above."""
    k = min(1., a / 2.3 * 1.25); h1 = 2.6 * k; t8 = math.tan(math.pi / 8); tw, ex = (.19, .155) if k > .8 else (.13, .11)
    ap = lambda z: np.interp(z, [0, .45 * k, 1.1 * k, h1, sh], [a + .38 * k, a + .06 * k, a - .32 * k, a * .62, .05]); hw = lambda z: ap(z) * np.interp(z, [0, h1], [1, t8]); o = np.array([cx, cy, zb])
    face = lambda n, u, d: (lambda x, s: o + n * d(s)[:, None] + u * x[:, None] + Z * s[:, None])
    d2 = lambda s: (ap(s) + hw(s)) / math.sqrt(2); w2 = lambda s: (ap(s) - hw(s)) / math.sqrt(2)
    for i in range(8):
        an = i * math.pi / 4; n = np.array([math.sin(an), -math.cos(an), 0]); u = np.array([math.cos(an), math.sin(an), 0])
        if i % 2 == 0: tiles(K, 'slate', face(n, u, ap), lambda s: (-hw(s), hw(s)), sh - .15, w=tw, ex=ex, ln=ex * 2.06, flat=True)
        else: tiles(K, 'slate', face(n, u, d2), lambda s: (-w2(s) - .005, w2(s) + .005), sh - .15, w=tw, ex=ex, ln=ex * 2.06, flat=True)
    V = []
    for z in np.linspace(0, sh, 30):
        A, H = float(ap(z)) - .015, float(hw(z)) - .01; V += [(cx + x, cy + y, zb + z) for x, y in ((H, -A), (A, -H), (A, H), (H, A), (-H, A), (-A, H), (-A, -H), (-H, -A))]
    F = list(range(8)); S = [8]
    for r in range(29):
        for j in range(8): F += [8 * r + j, 8 * r + (j + 1) % 8, 8 * r + 8 + (j + 1) % 8, 8 * r + 8 + j]; S.append(4)
    K.add('wood', V, F, S); top = zb + sh; c = frame((cx, cy, top), (1, 0, 0), (0, -1, 0)); q = max(k, .55)
    K.path('iron', c, [(0, -.2), (0, 1.7 * q)], .05 * q, -.025 * q, .025 * q, wob=0)
    if cross: K.path('iron', c, [(-.33 * q, 1.15 * q), (.33 * q, 1.15 * q)], .05 * q, -.025 * q, .025 * q, wob=0)
    else: K.prism('gold', [(0, 1.3 * q), (.75 * q, 1.45 * q), (.75 * q, 1.75 * q), (0, 1.6 * q)], -.012, .012, c)
    ball(K, 'gold', (cx, cy, top + .18 * q), .17 * q)


def ball(K, mat, c, r, squash=1., n=14, m=9):
    V = [(c[0] + r * math.cos(p) * math.cos(t), c[1] + r * math.cos(p) * math.sin(t), c[2] + squash * r * math.sin(p)) for p in np.linspace(-1.5, 1.5, m) for t in np.linspace(0, 2 * math.pi, n, endpoint=False)]; F = []
    for i in range(m - 1):
        for j in range(n): F += [i * n + j, i * n + (j + 1) % n, (i + 1) * n + (j + 1) % n, (i + 1) * n + j]
    K.add(mat, V, F, [4] * n * (m - 1))


def mill(found=1.):
    return house(found=found, W=8.2, L=11, ground='stone', hg=3.2, floors=1, hu=2.5, jet=0, pitch=52, front=[side_bays(11)], opt=dict(lit=.15, box=.6), eaves=True, hip=0. if ST.flying else 2., dorm=2, chim=(-1, .3))


def town_hall():
    """Large half-hipped house with a clock turret on the ridge."""
    K = house(W=10.4, L=14, ground='stone', hg=3.5, floors=2, hu=2.75, jet=0. if ST.pents else .4, pitch=56 - 5 * ST.pents, front=list(ST.hall), opt=dict(lit=.25, box=.9), chim=(2.0, .75), dorm=3, hip=0. if ST.flying else 2.3)
    zr, y, a = K.zr, 4.2, .95; z0, z1 = zr - 1.3, zr + 2.1; K.box('plaster', (-a, y - a, z0), (a, y + a, z1))
    for o, u, n in (((-a, y - a), (1, 0, 0), (0, -1, 0)), ((a, y - a), (0, 1, 0), (1, 0, 0)), ((a, y + a), (-1, 0, 0), (0, 1, 0)), ((-a, y + a), (0, -1, 0), (-1, 0, 0))):
        F = frame((*o, z0), u, n); h = z1 - z0
        for p, q, w in (((.08, 0), (.08, h), .17), ((2 * a - .08, 0), (2 * a - .08, h), .17), ((0, h - .08), (2 * a, h - .08), .17), ((0, h - 1.0), (2 * a, h - 1.0), .13)): K.path('timber', F, [p, q], w, D0, D1)
        dial(K, F, a, h - .55, .36); lancet_win(K, F, a, h - 2.05, .6, .85, True)
    spire(K, 0, y, z1, a, 4.6, cross=False); return K


def dial(K, F, x, y, r):
    ring = [(x + r * math.cos(t), y + r * math.sin(t)) for t in np.linspace(0, 2 * math.pi, 41)]; K.prism('dial', ring[:-1], -.02, .06, F); K.path('gold', F, ring, .08 * r, .0, .085, wob=0)
    for h in range(12): t = h * math.pi / 6; K.path('gold', F, [(x + r * q * math.sin(t), y + r * q * math.cos(t)) for q in (.7, .89)], .07 * r, .06, .072, wob=0)
    for t, l, w in ((math.radians(145), .49, .08), (math.radians(300), .78, .055)): K.path('gold', F, [(x, y), (x + l * r * math.sin(t), y + l * r * math.cos(t))], w * r, .075, .088, wob=0)


def arch_holes(cx, hs, r, step=.24, b0=-3.):
    """An arched opening as stacked rectangles, for laying stones around it."""
    H = [(cx - r, b0, cx + r, hs)]; y = hs
    while y < hs + r: w = math.sqrt(max(r * r - (y + step * .4 - hs) ** 2, 0)); H.append((cx - w, y, cx + w, y + step)) if w > .1 else None; y += step
    return H


def voussoirs(K, F, cx, hs, r, n, d=.12, wd=.42):
    for i in range(n):
        a, b = math.pi * (i + .02) / n, math.pi * (i + .98) / n; q = r + (wd * 1.25 if i == n // 2 else wd)
        K.prism('sand', [(cx + x * math.cos(t), hs + x * math.sin(t)) for x, t in ((r, a), (q, a), (q, b), (r, b))], -.1, d + (.04 if i == n // 2 else 0), F)


def gate_tower(W=7.6, L=6.4, h=6.6, r=2.0, hs=2.3):
    """Stone gate with a real passage along Y and a jettied timber storey on top."""
    K = Kit(ST.alias()); F0 = frame((-W / 2, 0, 0), (1, 0, 0), (0, -1, 0)); c = W / 2
    arc = [(c - r * math.cos(t), hs + r * math.sin(t)) for t in np.linspace(0, math.pi, 21)]
    K.prism('mortar', [(0, -1.5), (c - r, -1.5)] + arc + [(c + r, -1.5), (W, -1.5), (W, h), (0, h)], -L, 0, F0)
    for F, w, ends in ((F0, W, 1), (frame((W / 2, 0, 0), (0, 1, 0), (1, 0, 0)), L, 0), (frame((W / 2, L, 0), (-1, 0, 0), (0, 1, 0)), W, 1), (frame((-W / 2, L, 0), (0, -1, 0), (-1, 0, 0)), L, 0)):
        stones(K, F, w, h, arch_holes(c, hs, r + .4) if ends else [], row=.34, ln=(.4, .85), b0=-1.2, d=.07)
        if ends:
            voussoirs(K, F, c, hs, r, 15)
            for x in (1.0, W - 1.0): K.prism('dark', [(x - .09, 4.2), (x + .09, 4.2), (x + .09, 5.3), (x - .09, 5.3)], .0, .1, F)
            K.prism('sand', [(c - .5, 5.0), (c + .5, 5.0), (c + .5, 5.7), (c, 6.3), (c - .5, 5.7)][::1], .0, .13, F); K.prism('shutred', [(c - .38, 5.1), (c + .38, 5.1), (c + .38, 5.65), (c, 6.1), (c - .38, 5.65)], .1, .15, F)
    j = .4; a, l = W / 2 + j, L + j; K.box('wood', (-a + .1, -j + .1, h + .005), (a - .1, l - .1, h + .15)); K.box('wood', (-a + .1, -j + .1, h + 2.5), (a - .1, l - .1, h + 2.62))
    for x in np.linspace(-a + .14, a - .14, 11): K.box('timber', (x - .09, -j - .02, h - .2), (x + .09, l + .02, h), .006)
    for F, w in ((frame((-a, -j, h), (1, 0, 0), (0, -1, 0)), 2 * a), (frame((a, -j, h), (0, 1, 0), (1, 0, 0)), l + j), (frame((a, l, h), (-1, 0, 0), (0, 1, 0)), 2 * a), (frame((-a, l, h), (0, -1, 0), (-1, 0, 0)), l + j)):
        e = 0 if w > 7.5 else .18; K.wall('plaster', F, rect(e, 0, w - e, 2.6), .18); storey(K, F, w, 2.6, ST.gate, dict(lit=.3, box=.8))
    p = math.radians(55); H = math.tan(p) * a; hip = H * .62; z = h + 2.6; cut = H - hip - .12; q = cut / math.tan(p); F = frame((-a, -j, z), (1, 0, 0), (0, -1, 0))
    for Fg, o_ in ((F, dict(lit=.3)), (frame((a, l, z), (-1, 0, 0), (0, 1, 0)), {})): K.wall('plaster', Fg, [(0, 0), (2 * a, 0), (2 * a - q, cut), (q, cut)], .18); gable(K, Fg, 2 * a, H, o_, cut)
    K.zr = gable_roof(K, 2 * a, -j - .4, l + .4, z, p, sag=.03, hip=hip, hip_pitch=66); K.size = (W, L); K.eaves = False; K.jut = .9; K.finish(); return K


def barn(W=8.5, L=12, hg=3.7, pitch=50, hip=0.):
    K = Kit(ST.alias()); p = math.radians(pitch); K.box('mortar', (-W / 2, 0, -1), (W / 2, L, .5)); K.box('plaster', (-W / 2, 0, .5), (W / 2, L, .5 + hg)); H = math.tan(p) * W / 2; z = .5 + hg
    for i, (o, u, n, w) in enumerate((((-W / 2, 0), (1, 0, 0), (0, -1, 0), W), ((W / 2, 0), (0, 1, 0), (1, 0, 0), L), ((W / 2, L), (-1, 0, 0), (0, 1, 0), W), ((-W / 2, L), (0, -1, 0), (-1, 0, 0), L))):
        stones(K, frame((*o, -1), u, n), w, 1.5, d=.1, row=.33, ln=(.4, .9)); F = frame((*o, .5), u, n); nb = max(4, int(round(w / 1.5))); storey(K, F, w, hg, ST.side[0] + '.' * (nb - 2) + ST.side[-1], {})
        if i % 2 == 0:
            G = frame((*o, z), u, n); K.prism('plaster', [(0, 0), (W, 0), (W / 2, H)], -.3, 0, G); x = .12
            while x < W - .1: b = min(R.uniform(.2, .3), W - .1 - x); t = min(x, W - x - b) * math.tan(p); (K.path('wood', G, [(x + b / 2, -.05), (x + b / 2, max(t, .1))], b - .012, .0, .05 + R.uniform(0, .012), wob=0) if t > .15 else None); x += b
            K.prism('dark', [(W / 2 - .5, 1.0), (W / 2 + .5, 1.0), (W / 2 + .5, 2.1), (W / 2 - .5, 2.1)], 0, .075, G)
        if i == 0:
            c = W / 2; dw = 1.65; K.prism('timber', [(c - dw - .2, -.4), (c + dw + .2, -.4), (c + dw + .2, 3.35), (c - dw - .2, 3.35)], 0, .08, F)
            for q in range(14): e = 2 * dw / 14; K.path('wood', F, [(c - dw + e * (q + .5), -.38), (c - dw + e * (q + .5), 3.15)], e - .012, .08, .115, wob=0)
            for sg in (-1, 1):
                for y in (.1, 2.7): K.path('iron', F, [(c + sg * dw, y), (c + sg * .3, y)], .07, .11, .135, wob=0)
                K.path('timber', F, [(c + sg * (dw - .1), .15), (c + sg * .1, 2.65)], .12, .11, .14, wob=0)
    eaves_boards(K, W, -.4, L + .4, .05, L - .05, z, p, .16); K.zr = gable_roof(K, W, -.4, L + .4, z, p, sag=.16); K.size = (W, L); K.eaves = False; K.jut = .5; K.finish(); return K


def bridge(half=10., span=3.5, w=5.4, crown=1.15, ry=.52):
    """Hump-backed stone bridge along Y, centred at the origin; water passes along X."""
    K = Kit(); top = lambda y: bridge_deck(y, half, crown) - .07; hs, r = -1.55, span
    arc = [(-r * math.cos(t), hs + r * ry * math.sin(t)) for t in np.linspace(0, math.pi, 21)]; ys = np.linspace(half, -half, 25)
    F = frame((w / 2, 0, 0), (0, 1, 0), (1, 0, 0)); K.prism('mortar', [(-half, -2.6), (-r, -2.6)] + arc + [(r, -2.6), (half, -2.6)] + [(y, top(y)) for y in ys], -w, 0, F)
    for sg in (1, -1):
        F = frame((sg * w / 2, 0, 0), (0, sg, 0), (sg, 0, 0)); H = [(-r - .1, -3, r + .1, hs)]; y = hs
        while y < hs + (r + .4) * ry + .2: q = 1 - ((y + .1 - hs) / ((r + .45) * ry + .1)) ** 2; H.append((-(r + .4) * math.sqrt(q), y, (r + .4) * math.sqrt(q), y + .22)) if q > 0 else None; y += .22
        for y0 in np.arange(-half, half, 1.): stones(K, frame((sg * w / 2, sg * y0, 0), (0, sg, 0), (sg, 0, 0)), 1., top(y0 + .5), [(a - y0, b, c - y0, d) for a, b, c, d in H], row=.3, ln=(.35, .7), b0=-2.4, d=.05)
        n = 17
        for i in range(n):
            P = [(x * math.cos(t), hs + (x * math.sin(t)) * (ry if x == r else (r * ry + .42) / (r + .42))) for x, t in ((r, math.pi * (i + .02) / n), (r + .42, math.pi * (i + .02) / n), (r + .42, math.pi * (i + .98) / n), (r, math.pi * (i + .98) / n))]; K.prism('sand', P, -.1, .12, F)
        for y in np.arange(-half, half - .01, .8):  # parapet
            a, b = top(y), top(y + .8); K.prism('stone', [(y + .01, a - .1), (y + .79, b - .1), (y + .79, b + .72), (y + .01, a + .72)] if sg > 0 else [(-y - .01, a - .1), (-y - .79, b - .1), (-y - .79, b + .72), (-y - .01, a + .72)], -.36, .03, F)
            K.prism('sand', [(y, a + .73), (y + .79, b + .73), (y + .79, b + .87), (y, a + .87)] if sg > 0 else [(-y, a + .73), (-y - .79, b + .73), (-y - .79, b + .87), (-y, a + .87)], -.42, .09, F)
    return K


def bridge_deck(y, half=10., crown=1.15): return crown * np.cos(np.pi * np.clip(y / half, -1, 1) / 2) ** 2


# ---------- Weinland church ----------
def roof_face(K, A, B, C, D, tile='tile', t=.09):
    """Tile a planar roof face with level eave A-B and level top D-C (D may equal C)."""
    A, B, C, D = (np.array(p, float) for p in (A, B, C, D)); u = (B - A) / np.linalg.norm(B - A); up = D - A; up -= u * (up @ u); S = np.linalg.norm(up); v = up / S; d0, c1 = (D - A) @ u, (C - A) @ u; L = np.linalg.norm(B - A)
    tiles(K, tile, lambda x, s: A + x[:, None] * u + s[:, None] * v, lambda s: (d0 * min(s / S, 1), L + (c1 - L) * min(s / S, 1)), S - .05, flat=tile == 'slate')
    n = np.cross(u, v); n = n if n[2] > 0 else -n; P = [A, B, C, D] if np.linalg.norm(C - D) > .05 else [A, B, C]; m = len(P); V = [p - n * .01 for p in P] + [p - n * t for p in P]
    F = list(range(m)) + list(range(2 * m - 1, m - 1, -1)); Z_ = [m, m]
    for i in range(m): j = (i + 1) % m; F += [i, i + m, j + m, j]; Z_.append(4)
    K.add('wood', V, F, Z_, closed=True)


def quoins(K, F, w, h, b0=0.):
    for s in (0, 1):
        y, q = b0, s
        while y < h - .1: t = min(.44, h - y); e = .7 if q % 2 else .42; a, b = (0, e) if s == 0 else (w - e, w); K.prism('sand', [(a, y + .006), (b, y + .006), (b, y + t - .006), (a, y + t - .006)], -.05, .03 + R.uniform(0, .01), F); y += t; q += 1


def weinland_church(W=9.2, L=16.5, h=6.4, tw=4.9, th=18.6):
    """White hall church: entrance at y=0, narrower polygonal choir at the far end, flank tower with a cross-set gable roof ("Kaesbissen")."""
    K = Kit(); p = math.radians(52); H = math.tan(p) * W / 2; a = W / 2; sides = ((frame((a, 0, 0), (0, 1, 0), (1, 0, 0)), L, 1), (frame((-a, L, 0), (0, -1, 0), (-1, 0, 0)), L, 0))
    K.box('mortar', (-a, 0, -1.5), (a, L, .02)); G = frame((-a, 0, h), (1, 0, 0), (0, -1, 0)); K.prism('plaster', [(0, 0), (W, 0), (a, H)], -L, 0, G); front = frame((-a, 0, 0), (1, 0, 0), (0, -1, 0))
    K.wall('plaster', frame((a, L, 0), (-1, 0, 0), (0, 1, 0)), rect(0, 0, W, h), .7)
    for F, w, s in sides + ((front, W, 2),):
        K.wall('plaster', F, rect(0, 0, w, h) if s == 2 else rect(.7, 0, w - .7, h), .7)
        K.prism('mortar', [(0, -1.2), (w, -1.2), (w, .75), (0, .75)], -.02, .05, F); quoins(K, F, w, h - .1, .75)
        if s < 2:
            K.prism('sand', [(0, h - .24), (w, h - .24), (w, h - .02), (0, h - .02)], -.05, .13, F)
            for i in range(4): lancet_win(K, F, w * (i + .5) / 4, 1.9, 1.15, 3.4)
    arch_door(K, front, a, 1.7, 2.9)
    for s in (-1, 1): K.box('timber', (s * 1.7 - .09, -2.2, -.4), (s * 1.7 + .09, -2.02, 2.75), .006)  # porch
    K.path('timber', frame((-2, -2.1, 0), (1, 0, 0), (0, -1, 0)), [(0, 2.8), (4, 2.8)], .18, -.09, .09); roof_face(K, (-2.2, -2.5, 2.85), (2.2, -2.5, 2.85), (2.2, 0, 4.0), (-2.2, 0, 4.0))
    c = (a, 5.15); ring = lambda r, n=33: [(c[0] + r * math.cos(t), c[1] + r * math.sin(t)) for t in np.linspace(0, 2 * math.pi, n)]
    K.path('sand', front, ring(.86), .26, -.05, .1, wob=0); K.open(front, ring(.74)[:-1]); K.prism('glass', ring(.78)[:-1], -.21, -.2, front)
    for i in range(6): t = i * math.pi / 3 + math.pi / 6; K.path('sand', front, [c, (c[0] + .78 * math.cos(t), c[1] + .78 * math.sin(t))], .08, -.24, -.12, wob=0)
    for x in (-1.3, 1.3): lancet_win(K, G, a + x, 1.1, .55, 1.3)
    gable_roof(K, W, -.35, L + .3, h, p, over=.55, sag=.06, tile='tile')
    # choir
    b, y0, hc = 3.3, L, h - .25; plan = [(b, y0), (b, y0 + 3.2), (1.5, y0 + 6.1), (-1.5, y0 + 6.1), (-b, y0 + 3.2), (-b, y0)]; [K.prism(m_, plan, lo, hi, lambda q, r, d: np.array([q, r, d])) for m_, lo, hi in (('mortar', -1.5, .02), ('lime', hc - .25, hc))]; ap = (0, y0 + 3.4, hc + 4.9)
    e = [(b + .45, y0), (b + .45, y0 + 3.4), (1.72, y0 + 6.55), (-1.72, y0 + 6.55), (-b - .45, y0 + 3.4), (-b - .45, y0)]; ze = hc - .1
    for i in range(5):
        P, Q = np.array(plan[i]), np.array(plan[i + 1]); w = np.linalg.norm(Q - P); u = (Q - P) / w; F = frame((*P, 0), (*u, 0), (u[1], -u[0], 0)); K.wall('plaster', F, rect(0, 0, w, hc), .5); K.prism('mortar', [(0, -1.2), (w, -1.2), (w, .75), (0, .75)], -.02, .05, F); lancet_win(K, F, w / 2 if 0 < i < 4 else w * .5, 1.9, 1.0, 3.2) if i != 0 else None
        A, B = (*e[i], ze), (*e[i + 1], ze); top = (0, y0, ap[2]); roof_face(K, A, B, *((ap, top) if i == 0 else (top, ap) if i == 4 else (ap, ap)))
        if i: caps(K, 'cap', (*e[i], ze + .05), ap, r=.11)
    caps(K, 'cap', (0, y0, ap[2]), ap)
    # tower on the flank of the choir
    x0, ty = b - .1, y0 + .2; r = tw / 2; K.box('plaster', (x0, ty, -1.5), (x0 + tw, ty + tw, th)); T = [frame(o, u, n) for o, u, n in (((x0, ty, 0), (1, 0, 0), (0, -1, 0)), ((x0 + tw, ty, 0), (0, 1, 0), (1, 0, 0)), ((x0 + tw, ty + tw, 0), (-1, 0, 0), (0, 1, 0)), ((x0, ty + tw, 0), (0, -1, 0), (-1, 0, 0)))]
    for i, F in enumerate(T):
        K.prism('mortar', [(0, -1.2), (tw, -1.2), (tw, .75), (0, .75)], -.02, .05, F); quoins(K, F, tw, th - .1, .75)
        for y in (6.9, 12.6): K.prism('sand', [(-.08, y), (tw + .08, y), (tw + .08, y + .18), (-.08, y + .18)], -.05, .1, F)
        for x in (r - .75, r + .75): lancet_win(K, F, x, th - 3.7, .85, 2.7, True)
        if i < 3: dial(K, F, r, 11.1, 1.15)
        for y in (3.2, 8.2): K.prism('dark', [(r - .14, y), (r + .14, y), (r + .14, y + .9), (r - .14, y + .9)], -.01, .02, F)
    M0 = K.M.copy(); M = np.eye(4); M[:2, :2] = [[0, 1], [-1, 0]]; M[:3, 3] = (x0 + r, ty + r, 0); K.M = M0 @ M; q = math.radians(56); Ht = math.tan(q) * r  # ridge across the nave
    K.prism('plaster', [(0, 0), (tw, 0), (r, Ht)], -tw, 0, frame((-r, -r, th), (1, 0, 0), (0, -1, 0)))
    for y, s in ((-r, -1), (r, 1)): F = frame((-s * -r if s > 0 else -r, y, th), (-s if s > 0 else 1, 0, 0), (0, s, 0)); K.prism('dark', [(r + .2 * math.cos(t), 1.5 + .2 * math.sin(t)) for t in np.linspace(0, 6.283, 14, endpoint=False)], -.01, .03, F)
    zr = gable_roof(K, tw, -r - .35, r + .35, th, q, over=.4, sag=0, tile='tile'); K.M = M0; c = frame((x0 + r, ty + r, zr), (1, 0, 0), (0, -1, 0))
    K.path('iron', c, [(0, -.2), (0, 1.9)], .05, -.025, .025, wob=0); K.path('iron', c, [(-.35, 1.0), (.35, 1.0)], .045, -.02, .02, wob=0); K.prism('gold', [(-.42, 1.62), (-.1, 1.5), (.2, 1.55), (.5, 1.75), (.3, 1.82), (.05, 1.75), (-.2, 1.95), (-.3, 1.8)], -.012, .012, c); ball(K, 'gold', (x0 + r, ty + r, zr + .16), .15)
    K.size = (W, L + 6); K.eaves = False; K.jut = 1; K.zr = zr; K.finish(); return K


def parsonage(): return house(W=9.4, L=12, ground='plaster', hg=3.0, floors=1, hu=2.7, jet=0, pitch=50, opt=dict(lit=.15, box=.5), eaves=True, plain=True, hip=2.2, dorm=1, shut='shutgreen', chim=(1.4, .3))


def village_hall():
    """Long framed house with its gable and main door on the square."""
    return house(W=9.4, L=19, ground='plaster', hg=3.1, floors=1, hu=2.7, jet=0, pitch=51, front=['cw.w.wc'], opt=dict(lit=.25, box=.9, under='r'), band=False, shut='shutgreen', chim=(1.6, .7), sign=False)


def vine_hut():
    K = Kit(ST.alias()); w, l, h = 3.4, 3.8, 2.3; K.box('plaster', (-w / 2, 0, -.8), (w / 2, l, h)); p = math.radians(47); F = frame((-w / 2, 0, 0), (1, 0, 0), (0, -1, 0))
    for o, u, n, s in (((-w / 2, 0, 0), (1, 0, 0), (0, -1, 0), w), ((w / 2, 0, 0), (0, 1, 0), (1, 0, 0), l), ((w / 2, l, 0), (-1, 0, 0), (0, 1, 0), w), ((-w / 2, l, 0), (0, -1, 0), (-1, 0, 0), l)):
        G = frame(o, u, n); stones(K, G, s, .5, d=.06, b0=-.7); quoins(K, G, s, h, .5)
    for a, b, wd, m in ((.45, 2.0, .16, 'door'), (.62, 2.0, .16, 'door'), (.79, 2.0, .16, 'door'), (.96, 2.0, .16, 'door'), (1.13, 2.0, .16, 'door')): K.path(m, F, [(a + .2, -.1), (a + .2, b)], wd, -.02, .06, wob=0)
    stone_frame(K, F, 2.1, 1.0, 2.75, 1.75); window(K, F, 2.1, 1.0, 2.75, 1.75, d=.02, rows=2, shut='shutred', sides=(1,)); H = math.tan(p) * w / 2; K.prism('plaster', [(0, 0), (w, 0), (w / 2, H)], -l, 0, frame((-w / 2, 0, h), (1, 0, 0), (0, -1, 0)))
    K.zr = gable_roof(K, w, -.45, l + .3, h, p, over=.4, sag=.04); K.size = (w, l); K.eaves = False; K.jut = .4; return K
