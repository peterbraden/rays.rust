"""Wall details: timber framing, windows, stonework, doors, gables, planting."""
import math
import numpy as np
from .rng import N, R
from .mesh import Z, frame

D0, D1 = -.05, .05  # beam depth behind and in front of the plaster face
BOXF = [0,3,2,1,4,5,6,7,0,1,5,4,1,2,6,5,2,3,7,6,3,0,4,7]; BOXS = [4]*6


def leaves(K,k,C,size,nrm=None,sp=1.):
    C=np.asarray(C).reshape(-1,3);m=len(C);a=N.normal(0,1,(m,3));
    if nrm is not None:a=a*sp+np.asarray(nrm)*1.6
    a/=np.linalg.norm(a,axis=1)[:,None];b=np.cross(a,N.normal(0,1,(m,3)));b/=np.linalg.norm(b,axis=1)[:,None];c=np.cross(a,b);z=(size*N.uniform(.6,1.25,m))[:,None]
    V=np.stack([C-b*z,C+c*z*.55+a*z*.18,C+b*z,C-c*z*.55+a*z*.18],1).reshape(-1,3)
    i=4*np.arange(m)[:,None];K.add(k,V,(i+np.array([0,1,2,0,2,3])).ravel(),[3]*(2*m),rnd=np.repeat(N.random(m),4))


def window(K,F,a0,b0,a1,b1,lit=False,box=False,shut=None,d=0,cols=2,rows=3):
    fr=.07;K.prism('glasslit' if lit else 'glass',[(a0,b0),(a1,b0),(a1,b1),(a0,b1)],d-.02,d+.015,F)
    B=lambda p,q,w,o,k='frame':K.path(k,F,[p,q],w,d,d+o,wob=0)
    B((a0,b0),(a0,b1),fr*1.3,.075);B((a1,b0),(a1,b1),fr*1.3,.075);B((a0-.05,b1),(a1+.05,b1),fr*1.3,.08);B((a0-.07,b0),(a1+.07,b0),fr*1.2,.12)
    for c in range(1,cols):x=a0+(a1-a0)*c/cols;B((x,b0),(x,b1),.075,.06)
    for r in range(1,rows):y=b0+(b1-b0)*r/rows;B((a0,y),(a1,y),.028,.04)
    for c in range(cols):x=a0+(a1-a0)*(c+.5)/cols;B((x,b0),(x,b1),.024,.038)
    if shut:
        w=(a1-a0)*.5
        for sg,x in((-1,a0-.07),(1,a1+.07)):
            for i in range(4):
                p=x+sg*w*(i+.5)/4;K.path(shut,F,[(p,b0-.02),(p,b1+.03)],w/4-.006,d+.07,d+.1,wob=0)
            for y in(b0+.18,b1-.16):K.path(shut,F,[(x+sg*.02,y),(x+sg*(w-.02),y)],.07,d+.1,d+.122,wob=0)
    if box:
        K.prism('timber',[(a0-.04,b0-.24),(a1+.04,b0-.24),(a1+.04,b0-.05),(a0-.04,b0-.05)],d+.1,d+.33,F)
        n=int(230*(a1-a0));aa=N.uniform(a0-.06,a1+.06,n);h=np.abs(N.normal(0,.12,n));dd=d+.22+N.normal(0,.08,n)
        hang=N.random(n)<.3;bb=b0-.04+np.where(hang,-h*1.3,h);dd=np.where(hang,d+.34+N.uniform(0,.06,n),dd)
        P=np.array([F(*q) for q in zip(aa,bb,dd)]);f=N.random(n)<.42;leaves(K,'leaf',P[~f],.055);leaves(K,'flower',P[f]+[0,0,.03],.04)


def stones(K,F,w,h,holes=(),row=.27,k='stone',ln=(.3,.7),d=.05,b0=0):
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


def storey(K,F,w,h,bays,opt):
    n=len(bays);bw=w/n;hs,hl=.92,min(2.12,h-.3);T=lambda p,q,wd,o=0:K.path('timber',F,[p,q],wd,D0,D1+o)
    T((0,.1),(w,.1),.21,.018);T((0,h-.1),(w,h-.1),.2,.015)
    for i in range(n+1):
        x=min(max(i*bw,.12),w-.12);T((x,.12),(x,h-.12),.25 if i in(0,n) else .185,.004)
    C=lambda p,q,b,wd=.155:K.path('timber',F,curve(p,q,b),wd,D0,D1-.016)
    for i,t in enumerate(bays):
        a,b=i*bw,(i+1)*bw
        if t=='w':
            T((a,hs-.02),(b,hs-.02),.15,-.004);T((a,hl+.08),(b,hl+.08),.14,-.004)
            s=opt.get('under','x')
            if s=='x':C((a+.05,.18),(b-.05,hs-.08),.1,.11);C((b-.05,.18),(a+.05,hs-.08),-.1,.11)
            elif s=='v':C((a+.08,hs-.08),((a+b)/2,.18),-.08,.11);C((b-.08,hs-.08),((a+b)/2,.18),.08,.11)
            m=.13;window(K,F,a+m,hs+.09,b-m,hl-.03,lit=R.random()<opt.get('lit',.12),box=opt.get('box') and R.random()<opt['box'],d=.01,shut=None)
        elif t=='x':C((a,.18),(b,h-.18),.0);C((b,.18),(a,h-.18),.0)
        elif t=='/':T((a,h*.55),(b,h*.55),.14,-.008);C((a,.18),(b,h-.18),-.07)
        elif t=='\\':T((a,h*.55),(b,h*.55),.14,-.008);C((b,.18),(a,h-.18),.07)
        elif t=='m':
            T((a,h*.5),(b,h*.5),.14,-.008);C((a+.02,h*.42),(a+bw*.75,.18),-.12);C((b-.02,h*.42),(b-bw*.75,.18),.12);C((a+.02,h*.6),(a+bw*.45,h-.18),.1,.13);C((b-.02,h*.6),(b-bw*.45,h-.18),-.1,.13)
        else:T((a,hs),(b,hs),.14,-.006);T((a,hl-.1),(b,hl-.1),.13,-.006)


def gable(K,F,w,H,opt,cut=None):
    """Triangular gable framing; a in 0..w, b from 0. opt's `blind` leaves out the windows."""
    hw=lambda z:w/2*(1-z/H);c=w/2;T=lambda p,q,wd,o=0:K.path('timber',F,[p,q],wd,D0,D1+o);C=lambda p,q,b,wd=.14:K.path('timber',F,curve(p,q,b),wd,D0,D1-.016)
    T((0,.1),(w,.1),.22,.02);top=(c-hw(cut),cut) if cut else (c,H-.12);T((.1,.05),top,.2,.0);T((w-.1,.05),(w-top[0],top[1]),.2,.0);Ht=cut or H
    lv=[0];
    while Ht-lv[-1]>2.6:lv.append(lv[-1]+min(2.15,(Ht-lv[-1])*.52))
    lv.append(Ht)
    if cut:T((c-hw(cut),cut-.06),(c+hw(cut),cut-.06),.18,.012)
    for i in range(1,len(lv)-1):T((c-hw(lv[i]),lv[i]),(c+hw(lv[i]),lv[i]),.2,.014)
    for i in range(len(lv)-1):
        z0,z1=lv[i],lv[i+1];last=i==len(lv)-2 and not cut;W1=hw(z1);nb=max(1,int(round(2*W1/1.12)));
        if last:
            T((c,z0),(c,H-.2),.17)
            if hw(z0)>.9:C((c-hw(z0)*.55,z0+.1),(c,z0+(z1-z0)*.55),.08);C((c+hw(z0)*.55,z0+.1),(c,z0+(z1-z0)*.55),-.08)
            continue
        if i==0 and nb%2==0:nb-=1
        bw=2*W1/nb*.94 if nb>1 else 1.12;x0=c-bw*nb/2;hh=z1-z0
        for j in range(nb+1):T((x0+j*bw,z0),(x0+j*bw,z1),.17)
        C((x0-.05,z1-.12),(c-hw(z0+.1)+.25+.1,z0+.15),-.06);C((x0+nb*bw+.05,z1-.12),(c+hw(z0+.1)-.35,z0+.15),.06)
        for j in range(nb):
            a,b=x0+j*bw,x0+(j+1)*bw;win=not opt.get('blind') and (nb<=2 or j%2==(nb//2)%2 or abs(j-nb//2)<=1)
            s=z0+min(.72,hh*.33)
            if win and hh>1.4:
                T((a,s),(b,s),.13,-.004);C((a+.05,z0+.12),(b-.05,s-.05),0,.09);C((b-.05,z0+.12),(a+.05,s-.05),0,.09)
                window(K,F,a+.13,s+.1,b-.13,min(z1-.17,s+1.2),lit=R.random()<opt.get('lit',.1),d=.01,rows=2 if hh<1.9 else 3,box=(i==0 and opt.get('box') and R.random()<opt['box']))
            else:C((a,z0+.1),(b,z1-.1),0);C((b,z0+.1),(a,z1-.1),0)


def climber(K,F,a,h,spread,n,avoid=()):
    P=[]
    for v in range(9):
        p=np.array([a+R.uniform(-.2,.2),0.]);dr=R.uniform(-.5,.5)*spread/h;pts=[tuple(p)]
        for q in range(int(h/.16)):
            p=p+[dr*.16+R.uniform(-.07,.07),R.uniform(.08,.2)]
            if p[1]>h*R.uniform(.75,1.1):break
            pts.append(tuple(p));
            for _ in range(n):P.append((p[0]+R.gauss(0,.17),p[1]+R.gauss(0,.13),.09+abs(R.gauss(0,.05))))
        if len(pts)>2:K.path('bark',F,pts,.035,.02,.055,wob=0,taper=-1.2)
    P=[q for q in P if q[1]>.02 and not any(x0<q[0]<x1 and y0<q[1]<y1 for x0,y0,x1,y1 in avoid)]
    leaves(K,'leaf',[F(*q) for q in P],.075,nrm=F(0,0,1)-F(0,0,0),sp=.7)


def chimney(K,x,y,z0,z1,w=.62,d=.78):
    K.box('mortar',(x-w/2,y-d/2,z0),(x+w/2,y+d/2,z1))
    for o,u,n,l in(((x-w/2,y-d/2),(1,0,0),(0,-1,0),w),((x+w/2,y-d/2),(0,1,0),(1,0,0),d),((x+w/2,y+d/2),(-1,0,0),(0,1,0),w),((x-w/2,y+d/2),(0,-1,0),(-1,0,0),d)):
        stones(K,frame((*o,z0),u,n),l,z1-z0,row=.085,k='brick',ln=(.2,.26),d=.015)
    K.box('sand',(x-w/2-.08,y-d/2-.08,z1),(x+w/2+.08,y+d/2+.08,z1+.1),.006)
    for q in(-.18,.18):K.box('brick',(x-.11,y+q-.11,z1+.1),(x+.11,y+q+.11,z1+.42),.01)
