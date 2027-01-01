"""Whole buildings: the parametric house and the village church."""
import math
import numpy as np
from .rng import N, R
from .mesh import Kit, Z, frame
from .roofs import gable_roof, tiles
from .walls import BOXF, BOXS, D0, D1, arch_door, chimney, climber, curve, gable, leaves, stones, storey, window

def plank_door(K,F,dx,bw):
    """A boarded door with its steps, in the bay of width bw about dx."""
    K.prism('timber',[(dx-bw/2+.05,0),(dx+bw/2-.05,0),(dx+bw/2-.05,2.35),(dx-bw/2+.05,2.35)],.0,.066,F)
    for q in range(5):
        e=(bw-.36)/5;x=dx-(bw-.36)/2+e*(q+.5);K.path('door',F,[(x,.03),(x,2.0)],e-.008,.05,.09,wob=0)
    K.path('iron',F,[(dx+.3,.95),(dx+.3,1.12)],.035,.09,.14,wob=0);K.prism('sand',[(dx-.8,-.35),(dx+.8,-.35),(dx+.8,0),(dx-.8,0)],0,.55,F);K.prism('sand',[(dx-.95,-.6),(dx+.95,-.6),(dx+.95,-.17),(dx-.95,-.17)],0,.9,F)


def masonry_wall(K,F,w,hg,ground,wins,dx,opt,box=True,shut=None,dw=1.25,dh=2.3):
    """A ground floor of stone, or plastered with stone quoins, with dressed windows and an arched door at dx."""
    holes=[(a-.17,b-.17,c+.17,d+.2) for a,b,c,d in wins]+([(dx-dw/2-.24,0,dx+dw/2+.24,dh+.26)] if dx is not None else [])
    if ground=='stone':stones(K,F,w,hg,holes)
    else:
        for x in(0,w):
            y=0;q=0
            while y<hg-.05:
                t=min(.36,hg-y);e=.55 if q%2 else .34;a,b=(0,e) if x==0 else(w-e,w);K.prism('sand',[(a,y+.006),(b,y+.006),(b,y+t-.006),(a,y+t-.006)],-.05,.035,F);y+=t;q+=1
    for a,b,c,d in wins:
        for poly in([(a-.17,b-.17),(c+.17,b-.17),(c+.17,b-.02),(a-.17,b-.02)],[(a-.17,d+.02),(c+.17,d+.02),(c+.17,d+.2),(a-.17,d+.2)],[(a-.16,b),(a-.02,b),(a-.02,d),(a-.16,d)],[(c+.02,b),(c+.16,b),(c+.16,d),(c+.02,d)]):K.prism('sand',poly,-.05,.085,F)
        window(K,F,a,b,c,d,lit=R.random()<opt.get('lit',.12)*1.5,box=opt.get('box') and box and R.random()<opt['box'],shut=shut,d=.02)
    if dx is not None:arch_door(K,F,dx,dw,dh)


def dormer(K,x,y,zb,th):
    """A gabled dormer standing at (x, y, zb), its window facing -Y turned by th."""
    dW=1.5;M0=K.M.copy()
    c,s=math.cos(th),math.sin(th);M=np.eye(4);M[:2,:2]=[[c,-s],[s,c]];M[:3,3]=(x,y,zb);K.M=M0@M
    h1=1.15;q=math.radians(48);HH=math.tan(q)*dW/2;F=frame((-dW/2,0,0),(1,0,0),(0,-1,0));K.prism('plaster',[(0,-.2),(dW,-.2),(dW,h1),(dW/2,h1+HH),(0,h1)],-1.9,0,F)
    for a,b,wd in(((.08,0),(.08,h1),.17),((dW-.08,0),(dW-.08,h1),.17),((0,.05),(dW,.05),.14),((0,h1),(dW,h1),.15),((dW/2,h1),(dW/2,h1+HH-.1),.12)):K.path('timber',F,[a,b],wd,D0,D1)
    window(K,F,.24,.2,dW-.24,h1-.14,d=.01,rows=2,lit=R.random()<.2)
    gable_roof(K,dW,-.22,1.95,h1,q,over=.2,sag=0,kick=False);K.M=M0


def hanging_sign(K,F):
    """A wrought-iron bracket with a gilded star on a round board; F runs out from the wall."""
    K.path('iron',F,[(0,.3),(1.25,.3)],.035,-.018,.018,wob=0);K.path('iron',F,curve((0,-.25),(1.0,.3),.18,10),.026,-.013,.013,wob=0)
    t=np.linspace(0,2*math.pi,25);K.path('gold',F,[(.88+.3*math.cos(a),-.14+.3*math.sin(a)) for a in t],.045,-.025,.025,wob=0);K.prism('door',[(.88+.28*math.cos(a),-.14+.28*math.sin(a)) for a in t[:-1]],-.015,.015,F)
    K.prism('gold',[(.88+q*math.sin(i*math.pi/6),-.14+q*math.cos(i*math.pi/6)) for i in range(12) for q in[.2 if i%2==0 else .09]],-.03,.03,F)
    for x in(.7,1.06):K.path('iron',F,[(x,.1),(x,.3)],.014,-.007,.007,wob=0)


def house(W,L,ground='stone',hg=2.9,floors=1,hu=2.6,jet=.35,pitch=54,front=None,gfront=None,sidebays=None,door=0,opt={},dorm=0,chim=(1.2,.6),ivy=None,sign=False,shut=None,base=.35,eaves=False,hip=0.,found=1.):
    """Gable faces -Y, centred on x=0, body runs to y=L.

    eaves=True turns the long side (x=+W/2) to the street, with the door there. hip half-hips the gables."""
    K=Kit();opt=dict(opt);p=math.radians(pitch);z=base;h=hg
    walls=lambda y0,z0:[(frame((-W/2,y0,z0),(1,0,0),(0,-1,0)),W),(frame((W/2,y0,z0),(0,1,0),(1,0,0)),L-y0),(frame((W/2,L,z0),(-1,0,0),(0,1,0)),W),(frame((-W/2,L,z0),(0,-1,0),(-1,0,0)),L-y0)]
    K.box('mortar',(-W/2-.03,-.03,-found),(W/2+.03,L+.03,base))
    for F,w in walls(0,-found):stones(K,F,w,base+found,d=.1,row=.33,ln=(.4,.9))
    K.box('plaster' if ground!='stone' else 'mortar',(-W/2,0,base),(W/2,L,base+hg));di=1 if eaves else 0;dx=(L if eaves else W)/2+door;dw=1.25;dh=2.3
    for i,(F,w) in enumerate(walls(0,base)):
        n=int(round(w/2.3));wins=[]
        for j in range(n):
            c=w*(j+.5)/n
            if i==di and abs(c-dx)<1.45:continue
            wins.append((c-.5,.95,c+.5,2.15))
        if ground=='timber':
            nb=max(3,int(round(w/1.2)));bs=(gfront if i==di and gfront else ''.join('w' if (j%3==1) else R.choice('./.') for j in range(nb)))
            if i==di:
                bw=w/len(bs)
                if 'd' in bs:
                    dx=(bs.index('d')+.5)*bw
                storey(K,F,w,hg,bs.replace('d','.'),opt)
                if 'd' in bs:
                    plank_door(K,F,dx,bw)
            else:storey(K,F,w,hg,bs,opt)
        else:
            masonry_wall(K,F,w,hg,ground,wins,dx if i==di else None,opt,box=i in(0,1,3),shut=shut)
        if ivy and i==ivy[0]:climber(K,F,ivy[1],ivy[2],ivy[3],9,[(a,b,c,d) for a,b,c,d in wins])
    z=base+hg;y0=0
    for f in range(floors):
        yo=y0;y0-=jet;K.box('plaster',(-W/2,y0,z),(W/2,L,z+hu))
        if jet:
            for x in np.linspace(-W/2+.14,W/2-.14,int(W/.72)):K.box('timber',(x-.09,y0-.02,z-.2),(x+.09,yo+.3,z),.006)
            Fj=frame((-W/2,y0,z-.0),(1,0,0),(0,-1,0));K.box('timber',(-W/2,yo-.06,z-.34),(W/2,yo+.12,z-.19),.004)
            # brackets stand under posts, clear of the windows and door below
            below=len(front[(f-1)%len(front)]) if f else (len(gfront) if gfront else int(round(W/2.3)));step=1 if W/below>1.5 else 2
            xs=[min(max(-W/2+W*q/below,-W/2+.14),W/2-.14) for q in sorted({*range(0,below+1,step),below})]
            for x in [q for q in xs if f or abs(q+W/2-dx)>1.05]:
                Fk=frame((x,yo,z),(0,-1,0),(1,0,0));K.path('timber',Fk,curve((-.02,-.85),(jet-.04,-.2),-.14),.14,-.085,.085,wob=0)
        for i,(F,w) in enumerate(walls(y0,z)):
            nb=int(round(w/1.18))
            if i==di and front:bs=front[f%len(front)]
            else:
                nb=nb if nb%2 else nb+1;bs=['w' if j%2==1 else '.' for j in range(nb)];bs[0]='/';bs[-1]='\\'
                if i==2:bs=['x' if q=='w' and R.random()<.5 else q for q in bs]
                bs=''.join(bs)
            storey(K,F,w,hu,bs,opt)
        z+=hu
    H=math.tan(p)*W/2;yg=y0-(.12 if jet else 0)
    F=frame((-W/2,yg,z),(1,0,0),(0,-1,0));cut=H-hip-.12 if hip else None;a=cut/math.tan(p) if hip else 0
    K.prism('plaster',[(0,0),(W,0),(W-a,cut),(a,cut)] if hip else [(0,0),(W,0),(W/2,H)],-(L-yg),0,F)
    gable(K,F,W,H,opt,cut);gable(K,frame((W/2,L,z),(-1,0,0),(0,1,0)),W,H,{},cut)
    zr=gable_roof(K,W,yg-.42,L+.35,z,p,sag=opt.get('sag',.11),hip=hip)
    if chim:chimney(K,chim[0],L*chim[1],zr-abs(chim[0])*math.tan(p)-.8,zr+.75)
    if dorm:
        for sg in(1,-1):
            for i in range(dorm):
                y=L*(i+.5)/dorm*.86+L*.05;dx_=W/2*.74;zb=z+math.tan(p)*(W/2-dx_)+.12
                dormer(K,sg*dx_,y,zb,sg*math.pi/2)
    if sign:
        hanging_sign(K,frame((W/2-1.0,-.0,base+2.55),(0,-1,0),(1,0,0)))
    K.zr=zr;K.size=(W,L);K.eaves=eaves;K.jut=.42 if eaves else jet*floors+.5
    return K


def lancet(w,h,n=8,cx=0,b=0):
    """Pointed-arch outline, counter-clockwise from bottom left."""
    r=w;hs=h-r*math.sin(math.pi/3);P=[(cx-w/2,b),(cx+w/2,b)]
    P+=[(cx-w/2+r*math.cos(a),b+hs+r*math.sin(a)) for a in np.linspace(0,math.pi/3,n)];P+=[(cx+w/2-r*math.cos(a),b+hs+r*math.sin(a)) for a in np.linspace(math.pi/3,0,n)[1:]];return P


def lancet_win(K,F,cx,b,w,h,louvre=False):
    K.path('sand',F,lancet(w+.2,h+.14,cx=cx,b=b-.05)[1:]+[(cx-w/2-.1,b-.05)],.24,-.05,.09,wob=0)
    K.prism('sand',[(cx-w/2-.3,b-.22),(cx+w/2+.3,b-.22),(cx+w/2+.3,b-.02),(cx-w/2-.3,b-.02)],-.05,.16,F)
    K.prism('dark' if louvre else 'glass',lancet(w,h,cx=cx,b=b),-.02,.015,F)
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
    y0=tw-.2;y1=y0+nl;K.box('plaster',(-nw/2,y0,-1.5),(nw/2,y1,nh));p=math.radians(55);H=math.tan(p)*nw/2
    K.prism('plaster',[(0,0),(nw,0),(nw/2,H)],-nl,0,frame((-nw/2,y0,nh),(1,0,0),(0,-1,0)))
    for F,w in((frame((nw/2,y0,0),(0,1,0),(1,0,0)),nl),(frame((-nw/2,y1,0),(0,-1,0),(-1,0,0)),nl)):
        stones(K,F,w,.8,d=.1,row=.4,ln=(.5,.9),b0=-1.2);n=4;K.prism('sand',[(0,nh-.25),(w,nh-.25),(w,nh-.02),(0,nh-.02)],-.05,.14,F)
        for i in range(n):lancet_win(K,F,w*(i+.5)/n,1.6,1.05,2.7)
        for i in range(n+1):
            x=min(max(w*i/n,.35),w-.35);Fb=frame(F(x,0,0),F(0,0,1)-F(0,0,0),F(1,0,0)-F(0,0,0));K.prism('mortar',[(0,-.4),(.78,-.4),(.78,2.0),(.5,2.5),(.5,3.7),(0,4.4)],-.27,.27,Fb)
            for q,(e,h0,h1_) in enumerate(((.8,-.3,2.0),(.52,2.45,3.7))):stones(K,frame(F(x-.29,0,e-.02),F(1,0,0)-F(0,0,0),F(0,0,1)-F(0,0,0)),.58,h1_,row=.36,ln=(.25,.6),d=.04,b0=h0)
    for sg in(1,-1):
        F=frame((sg*a,y0,0),(sg,0,0),(0,-1,0));stones(K,F,nw/2-a,.8,d=.1,row=.4,b0=-1.2)
    gable_roof(K,nw,y0-.12,y1+.3,nh,p,over=.45,sag=.06)
    K.size=(nw,y1);K.eaves=False;K.jut=1.2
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


def town_hall():
    """Large half-hipped house with a clock turret on the ridge."""
    K = house(W=10.4, L=14, ground='stone', hg=3.5, floors=2, hu=2.75, jet=.4, pitch=56, front=['xwwmwwx', 'mwwwwwm'], opt=dict(lit=.25, box=.9), chim=(2.0, .75), dorm=3, hip=2.3)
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
    K = Kit(); F0 = frame((-W / 2, 0, 0), (1, 0, 0), (0, -1, 0)); c = W / 2
    arc = [(c - r * math.cos(t), hs + r * math.sin(t)) for t in np.linspace(0, math.pi, 21)]
    K.prism('mortar', [(0, -1.5), (c - r, -1.5)] + arc + [(c + r, -1.5), (W, -1.5), (W, h), (0, h)], -L, 0, F0)
    for F, w, ends in ((F0, W, 1), (frame((W / 2, 0, 0), (0, 1, 0), (1, 0, 0)), L, 0), (frame((W / 2, L, 0), (-1, 0, 0), (0, 1, 0)), W, 1), (frame((-W / 2, L, 0), (0, -1, 0), (-1, 0, 0)), L, 0)):
        stones(K, F, w, h, arch_holes(c, hs, r + .4) if ends else [], row=.34, ln=(.4, .85), b0=-1.2, d=.07)
        if ends:
            voussoirs(K, F, c, hs, r, 15)
            for x in (1.0, W - 1.0): K.prism('dark', [(x - .09, 4.2), (x + .09, 4.2), (x + .09, 5.3), (x - .09, 5.3)], .0, .1, F)
            K.prism('sand', [(c - .5, 5.0), (c + .5, 5.0), (c + .5, 5.7), (c, 6.3), (c - .5, 5.7)][::1], .0, .13, F); K.prism('shutred', [(c - .38, 5.1), (c + .38, 5.1), (c + .38, 5.65), (c, 6.1), (c - .38, 5.65)], .1, .15, F)
    j = .4; a, l = W / 2 + j, L + j; K.box('plaster', (-a, -j, h), (a, l, h + 2.6))
    for x in np.linspace(-a + .14, a - .14, 11): K.box('timber', (x - .09, -j - .02, h - .2), (x + .09, l + .02, h), .006)
    for F, w in ((frame((-a, -j, h), (1, 0, 0), (0, -1, 0)), 2 * a), (frame((a, -j, h), (0, 1, 0), (1, 0, 0)), l + j), (frame((a, l, h), (-1, 0, 0), (0, 1, 0)), 2 * a), (frame((-a, l, h), (0, -1, 0), (-1, 0, 0)), l + j)):
        storey(K, F, w, 2.6, 'xwmwx' if w > 7.5 else '/w.w\\', dict(lit=.3, box=.8))
    p = math.radians(55); H = math.tan(p) * a; hip = H * .62; z = h + 2.6; cut = H - hip - .12; q = cut / math.tan(p); F = frame((-a, -j, z), (1, 0, 0), (0, -1, 0))
    K.prism('plaster', [(0, 0), (2 * a, 0), (2 * a - q, cut), (q, cut)], -(l + j), 0, F); gable(K, F, 2 * a, H, dict(lit=.3), cut); gable(K, frame((a, l, z), (-1, 0, 0), (0, 1, 0)), 2 * a, H, {}, cut)
    K.zr = gable_roof(K, 2 * a, -j - .4, l + .4, z, p, sag=.03, hip=hip, hip_pitch=66); K.size = (W, L); K.eaves = False; K.jut = .9; return K


def barn(W=8.5, L=12, hg=3.7, pitch=50, hip=0.):
    K = Kit(); p = math.radians(pitch); K.box('mortar', (-W / 2, 0, -1), (W / 2, L, .5)); K.box('plaster', (-W / 2, 0, .5), (W / 2, L, .5 + hg)); H = math.tan(p) * W / 2; z = .5 + hg
    for i, (o, u, n, w) in enumerate((((-W / 2, 0), (1, 0, 0), (0, -1, 0), W), ((W / 2, 0), (0, 1, 0), (1, 0, 0), L), ((W / 2, L), (-1, 0, 0), (0, 1, 0), W), ((-W / 2, L), (0, -1, 0), (-1, 0, 0), L))):
        stones(K, frame((*o, -1), u, n), w, 1.5, d=.1, row=.33, ln=(.4, .9)); F = frame((*o, .5), u, n); nb = max(4, int(round(w / 1.5))); storey(K, F, w, hg, '/' + '.' * (nb - 2) + '\\', {})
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
    K.zr = gable_roof(K, W, -.4, L + .4, z, p, sag=.16); K.size = (W, L); K.eaves = False; K.jut = .5; return K


def bridge(half=10., span=3.5, w=5.4, crown=1.15):
    """Hump-backed stone bridge along Y, centred at the origin; water passes along X."""
    K = Kit(); top = lambda y: bridge_deck(y, half, crown) - .07; hs, r = -1.55, span; ry = .52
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
