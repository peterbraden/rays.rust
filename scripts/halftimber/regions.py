"""Regional building styles, as data.

Bay letters used in fronts and walls:
  w window   b window in a continuous band (no posts between neighbours)   d door   . rails only   | extra stud
  / \\ single brace   x straight cross   c curved cross   q diamond over curved cross   M "man" figure on a centre post
  A long lapped head and foot braces   m curved braces from both posts
  G carved S-braces from both posts   F carved and crossed S-braces with a lozenge   K man figure with carved horns   o open to an oriel
"""
from dataclasses import dataclass, field

B = dict(lit=.12, box=.6)


@dataclass
class Style:
    name: str
    timber: str = 'timber'          # palette material of the frame
    brick: bool = False             # brick panels instead of plaster
    side: str = '/w.w\\'            # pattern repeated along side walls: first, middle..., last
    bay: float = 1.18               # typical distance between posts
    under: str = 'x'                # below windows: x curved cross, r diamond, v, f foot braces, n nothing
    fill: str = 'x'                 # gable panels without a window
    gable_band: bool = False        # continuous windows in the gable
    post: float = .185
    foot_sun: bool = False          # carved half-rosettes at the foot of the posts
    carved: bool = False            # carved corner posts
    joists: float = .72             # spacing of joist ends under a jetty
    every_post: bool = False        # a bracket under every post
    roof: str = 'tile'              # tile (plain), pantile, slate
    verge: float = .42              # roof overhang at the gables
    flying: bool = False            # flying rafters with struts at the gables
    pents: bool = False             # small pent roofs across the gable
    boarded: bool = False           # vertical boards in the gable top
    horses: bool = False            # crossed horse heads on farmhouses
    shut: str = None                # shutters on framed windows
    plasters: list = field(default_factory=list)
    roofs: list = field(default_factory=list)
    hall: tuple = ('xwwmwwx', 'mwwwwwm')
    gate: str = 'xwmwx'
    relief: float = 1.              # height of the surrounding hills
    over: float = .5                # roof overhang at the eaves
    leaded: bool = False            # hexagonal panes in lead
    scales: bool = False            # slates cut to a curve, smaller towards the ridge
    finials: bool = False           # ball and spike on the gables
    rubble: str = None              # material for walls of rough stone
    site: str = 'town'              # see terrain.SITES
    town: dict = field(default_factory=dict)
    cottages: dict = field(default_factory=dict)
    farms: dict = field(default_factory=dict)

    def alias(s): return {'timber': s.timber, **({'stone': s.rubble} if s.rubble else {})}


O_ = lambda **k: dict(B, **k)
REGIONS = {
    'franken': Style('Franconian', timber='timber', side='cw.w/', under='r', fill='c', hall=('cwwMwwc', 'qwwcwwq'), gate='cwqwc', bay=1.1,
        plasters=[(.8, .68, .46), (.82, .77, .64), (.74, .52, .27), (.8, .72, .56), (.7, .47, .36), (.84, .8, .7)], roofs=[(1, 1, 1), (.85, .8, .78), (1.2, 1.2, 1.1), (.75, .75, .8), (1.15, 1., .85)],
        town={
            'Gasthof': dict(W=8.8, L=11, ground='stone', hg=3.0, floors=1, hu=2.65, front=['qwwMwwq'], opt=O_(), sign=True, dorm=2, chim=(-1.4, .45)),
            'Baeckerei': dict(W=7.4, L=10, ground='timber', hg=2.75, floors=1, hu=2.5, pitch=56, front=['cwqqwc'], gfront='cwdwwc', opt=O_(), sign=True),
            'Weinhaendler': dict(W=7.6, L=10, ground='plaster', hg=2.9, floors=2, hu=2.45, jet=.24, pitch=56, front=['cwwwwc', 'qwMwq'], opt=O_(), door=1.3, shut='shutgreen'),
            'Rotgerber': dict(W=9, L=10, ground='stone', hg=2.9, floors=2, hu=2.45, jet=.24, pitch=54, front=['Mwqwwqw M'.replace(' ', ''), 'cwwqqwwc'], opt=O_(), door=-2.0, hip=2.1, chim=(1.5, .6)),
            'Amtshaus': dict(W=7.8, L=12, ground='plaster', hg=3.0, floors=1, hu=2.6, jet=0, front=['cwqwcMcwqwc'], opt=O_(), eaves=True, dorm=2, shut='shutred', chim=(-.8, .3)),
        }, cottages={
            'Schmiede': dict(W=7.6, L=9, ground='timber', hg=2.7, floors=1, hu=2.5, jet=.2, pitch=56, front=['cw.w.c'], gfront='.wd.w.', opt=O_()),
            'Haecker': dict(W=6.8, L=8.5, ground='timber', hg=2.7, floors=0, pitch=57, gfront='cwdwc', opt=O_(), hip=1.6),
            'Hofstelle': dict(W=8, L=12, ground='stone', hg=2.6, floors=0, jet=0, pitch=53, opt=O_(), eaves=True, dorm=2, chim=(-1, .6), door=1.5),
        }),
    'schwaben': Style('Alemannic / Swabian', timber='timber.brown', side='Aw.wA', under='f', fill='A', gable_band=True, post=.24, bay=1.55, joists=1.1, hall=('AbbbMbbbA', 'MbbbAbbbM'), gate='AbbbA',
        plasters=[(.84, .8, .7), (.8, .73, .58), (.83, .78, .66), (.78, .68, .5), (.85, .82, .74)], roofs=[(.95, .95, .95), (.8, .76, .74), (1.1, 1.05, .95), (.7, .72, .76)],
        town={
            'Weingaertner': dict(W=9, L=11, ground='stone', hg=3.0, floors=1, hu=2.7, jet=.45, pitch=58, front=['AbbbMbbA'], opt=O_(), sign=True, hip=2.0, dorm=1),
            'Kelter': dict(W=8.6, L=12, ground='stone', hg=3.0, floors=2, hu=2.5, jet=.4, pitch=58, front=['MbbbbM', 'AbbAbbA'], opt=O_(), hip=2.4, door=-1.8),
            'Gerber': dict(W=7.6, L=10, ground='timber', hg=2.8, floors=1, hu=2.6, jet=.45, pitch=59, front=['AbbbA'], gfront='AbbdA', opt=O_(), chim=(1.3, .5)),
            'Spital': dict(W=8.4, L=14, ground='plaster', hg=3.0, floors=2, hu=2.5, jet=0, pitch=57, front=['AbbbAMAbbbA', 'MbbbAAbbbM'], opt=O_(), eaves=True, hip=2.4, dorm=3),
            'Backhaus': dict(W=7.2, L=9.5, ground='stone', hg=2.9, floors=1, hu=2.6, jet=.4, pitch=59, front=['MbbbM'], opt=O_(), door=1.1),
        }, cottages={
            'Bauer': dict(W=8.6, L=13, ground='stone', hg=2.6, floors=1, hu=2.4, jet=0, pitch=57, front=['AbbbAMA'], opt=O_(), eaves=True, hip=2.6, barnpart=4.6, door=-3.2),
            'Taglohner': dict(W=7, L=8.5, ground='timber', hg=2.7, floors=0, pitch=58, gfront='AbbdA', opt=O_(), hip=2.0),
            'Kaeser': dict(W=7.6, L=9, ground='stone', hg=2.6, floors=1, hu=2.5, jet=.35, pitch=58, front=['AbbbA'], opt=O_(), hip=2.0, door=1.2),
        }),
    'mittelrhein': Style('Middle Rhine', timber='timber.red', side='Kw.wK', under='k', fill='G', roof='slate', leaded=True, scales=True, finials=True, rubble='schist', hall=('GwwFwwG', 'KwwwwwK'), gate='GwFwG', bay=1.18, post=.2, verge=.34, over=.55, relief=1.5,
        plasters=[(.86, .84, .78), (.85, .82, .74), (.84, .8, .7), (.82, .74, .55), (.86, .83, .76)], roofs=[(.72, .72, .74), (.85, .85, .9), (.65, .68, .74), (.92, .9, .85)],
        town={
            'Erkerhaus': dict(W=8.6, L=11.5, ground='plaster', hg=3.0, floors=2, hu=2.55, jet=.24, pitch=61, front=['GwwwGo', 'KwFwKo'], opt=O_(box=.8), oriel=True, sign=True, door=-1.6, chim=(-1.2, .7)),
            'Zwillingsgiebel': dict(W=8.2, L=12.6, ground='plaster', hg=3.0, floors=1, hu=2.7, jet=0, pitch=60, front=['owwKwwGwwK'], opt=O_(box=.8), eaves=True, oriel=True, cross=((4.55, 5.0), (9.9, 4.4)), door=1.6, chim=(-1.4, .5)),
            'Winzerhaus': dict(W=6.8, L=10, ground='stone', hg=2.9, floors=2, hu=2.45, jet=.2, pitch=60, front=['KwwK', 'GwwG'], opt=O_(), timber='timber.black', hip=1.8, door=1.0, chim=(1.1, .6)),
            'Weinstube': dict(W=8.8, L=11, ground='timber', hg=2.85, floors=2, hu=2.5, jet=.26, pitch=60, front=['FwwwwF', 'GwwwwG'], gfront='KwwdwK', opt=O_(box=.9), timber='timber.brown', sign=True, pents='first', chim=(1.5, .45)),
            'Posthof': dict(W=8.6, L=14.5, ground='stone', hg=3.1, floors=2, hu=2.5, jet=0, pitch=58, front=['owwGFwwFGwwK', 'owwKGwwGKwwK'], opt=O_(), eaves=True, oriel=True, cross=((10.2, 5.0),), dorm=1, door=1.4, timber='timber.black', chim=(-1.5, .35)),
        }, cottages={
            'Fischer': dict(W=6.2, L=8.5, ground='timber', hg=2.7, floors=1, hu=2.4, jet=.22, pitch=61, front=['GwwG'], gfront='KwdwK', opt=O_(box=.8), chim=(1., .5)),
            'Fassbinder': dict(W=7.2, L=10.5, ground='stone', hg=2.7, floors=1, hu=2.4, jet=0, pitch=57, front=['KwwGwwK'], opt=O_(), eaves=True, cross=((6.9, 4.2),), timber='timber.brown', door=-2.2, chim=(-1., .3)),
            'Schiffer': dict(W=6.6, L=9, ground='stone', hg=2.8, floors=1, hu=2.45, jet=.2, pitch=60, front=['KwwwK'], opt=O_(), hip=1.9, timber='timber.black', door=-1.0, chim=(.9, .6)),
        }),
    'hessen': Style('Hessian', timber='timber.black', side='/wMw\\', under='v', fill='M', carved=True, roof='slate', post=.22, hall=('MwwwwwM', 'MwwMwwM'), gate='MwwM', bay=1.2,
        plasters=[(.85, .82, .75), (.83, .79, .7), (.84, .8, .72), (.8, .72, .56), (.75, .62, .45)], roofs=[(1, 1, 1), (1.2, 1.2, 1.25), (.85, .9, 1.), (1.1, 1.05, 1.)],
        town={
            'Weinhaus': dict(W=8.8, L=11, ground='stone', hg=3.0, floors=2, hu=2.55, jet=.3, pitch=57, front=['MwwwwM', 'MwwwwM'], opt=O_(), sign=True, chim=(1.4, .6)),
            'Tuchmacher': dict(W=7.6, L=10, ground='timber', hg=2.8, floors=2, hu=2.45, jet=.3, pitch=58, front=['MwwwM', '/wMw\\'], gfront='MwdwM', opt=O_()),
            'Hochzeitshaus': dict(W=9.2, L=12, ground='stone', hg=3.1, floors=1, hu=2.7, jet=.35, pitch=57, front=['MwwMwwM'], opt=O_(), dorm=2, door=0, chim=(-1.5, .4)),
            'Apotheke': dict(W=7.2, L=10, ground='plaster', hg=2.9, floors=2, hu=2.45, jet=.28, pitch=58, front=['MwwwM', 'MwwwM'], opt=O_(), door=1.1),
            'Zunfthaus': dict(W=7.8, L=11, ground='stone', hg=2.9, floors=1, hu=2.6, jet=0, pitch=55, front=['MwwMMwwM'], opt=O_(), eaves=True, dorm=2, door=1.2),
        }, cottages={
            'Schaefer': dict(W=7.4, L=9, ground='timber', hg=2.7, floors=1, hu=2.45, jet=.22, pitch=56, front=['MwwM'], gfront='Mwd.M', opt=O_()),
            'Koehler': dict(W=6.8, L=8.5, ground='timber', hg=2.7, floors=0, pitch=57, gfront='MwdwM', opt=O_()),
            'Einhaus': dict(W=8, L=13, ground='timber', hg=2.7, floors=1, hu=2.3, jet=0, pitch=52, front=['MwwM'], gfront='Mwd.M', opt=O_(), eaves=True, barnpart=5),
        }),
    'niedersachsen': Style('Lower Saxon', timber='timber.grey', brick=True, side='.w.w.', under='n', fill='.', foot_sun=True, joists=.95, every_post=True, roof='pantile', boarded=True, horses=True, post=.2, bay=1.0, relief=.12,
        hall=('.wwwwwwww.', '.wwwwwwww.'), gate='.wwwwww.', plasters=[(1, 1, 1), (.86, .84, .84), (1.1, 1.05, 1.), (.95, .86, .82)], roofs=[(1, 1, 1), (.85, .8, .8), (1.15, 1.1, 1.), (.9, 1., 1.05)],
        town={
            'Brauhaus': dict(W=8.6, L=12, ground='timber', hg=2.9, floors=2, hu=2.4, jet=.5, pitch=54, front=['.wwwwww.', '.wwwwww.'], gfront='.ww.d.ww', opt=O_(), sign=True),
            'Knochenhauer': dict(W=7.6, L=11, ground='timber', hg=2.9, floors=2, hu=2.4, jet=.5, pitch=57, front=['.wwwww.', '.wwwww.'], gfront='.wwdww.', opt=O_()),
            'Kaufmann': dict(W=8, L=13, ground='timber', hg=2.9, floors=1, hu=2.5, jet=0, pitch=52, front=['.ww.wwwww.ww.'], gfront='.ww.w.d.w.ww.', opt=O_(), eaves=True, dorm=2),
            'Stift': dict(W=9.4, L=12, ground='timber', hg=3.0, floors=1, hu=2.6, jet=.55, pitch=54, front=['.wwwwwww.'], gfront='.www.d.ww', opt=O_(), hip=1.8),
        }, cottages={
            'Hallenhaus': dict(W=12, L=17, ground='timber', hg=2.7, floors=0, jet=0, pitch=49, gfront='.w......w.', opt=O_(box=.1), hip=2.4, gate=3.4, farm=True, chim=None),
            'Kotten': dict(W=8.6, L=11, ground='timber', hg=2.6, floors=0, jet=0, pitch=50, gfront='.w.wd.w.', opt=O_(), hip=2.0, farm=True),
            'Altenteil': dict(W=7.6, L=11, ground='timber', hg=2.6, floors=0, jet=0, pitch=50, gfront='.w.wd.w.w.', opt=O_(), eaves=True, hip=1.8),
        }),
    'zuerich': Style('Zürich Weinland', timber='timber.red', side='/w.w\\', under='x', fill='/', verge=1.0, flying=True, pents=True, over=.85, site='weinland', shut='shutgreen', bay=1.25, relief=.55, hall=('/w.w.w\\', '/w.w.w\\'), gate='/w.w\\', post=.18,
        plasters=[(.86, .84, .78), (.85, .82, .74), (.87, .85, .8), (.84, .8, .7)], roofs=[(.8, .74, .7), (.95, .88, .82), (.7, .68, .68), (1.05, .95, .85), (.88, .78, .7)],
        town={
            'Weinbauer': dict(W=9, L=17, ground='plaster', hg=2.8, floors=1, hu=2.5, jet=0, pitch=50, front=['/w.w.w.w\\'], opt=O_(under='r'), eaves=True, barnpart=6.2, door=-4.2, band=True),
            'Untervogt': dict(W=9.4, L=13, ground='plaster', hg=2.9, floors=2, hu=2.4, jet=0, pitch=50, front=['/w.w\\/w.w\\', '/w.wq qw.w\\'.replace(' ', '')], opt=O_(under='r'), eaves=True, shut='shutred', band=True, chim=(1.4, .4)),
            'Gasthaus': dict(W=9.8, L=13, ground='plaster', hg=3.0, floors=2, hu=2.4, jet=0, pitch=51, front=['/w.w.w\\', 'cw.w.wc'], opt=O_(under='r'), band=True, sign=True),
            'Trotte': dict(W=8.8, L=12, ground='plaster', hg=2.8, floors=1, hu=2.5, jet=0, pitch=51, front=['/w.w.w\\'], opt=O_(), shut='shutred', band=True, door=1.8, timber='timber.brown'),
            'Weisses Haus': dict(W=8.6, L=12, ground='plaster', hg=2.8, floors=1, hu=2.5, jet=0, pitch=50, opt=O_(), eaves=True, plain=True, chim=(1.2, .35)),
        }, cottages={
            'Taunerhaus': dict(W=7.4, L=10, ground='timber', hg=2.6, floors=1, hu=2.3, jet=0, pitch=49, front=['/w.w.w\\'], gfront='/w.dw\\', opt=O_(under='n'), eaves=True, shut='shutred', pents=False),
            'Kuefer': dict(W=7.6, L=9.5, ground='plaster', hg=2.6, floors=1, hu=2.35, jet=0, pitch=50, front=['/w.w\\'], opt=O_(), band=True, door=1.4),
            'Altes Haus': dict(W=8.4, L=11, ground='plaster', hg=2.5, floors=1, hu=2.3, jet=0, pitch=52, front=['.w..w.'], opt=O_(under='n', boards=True), hip=2.0, pents=False, timber='timber.grey', shut='shutgreen'),
            'Rebknecht': dict(W=6.8, L=9, ground='plaster', hg=2.5, floors=1, hu=2.25, jet=0, pitch=49, front=['/w.w\\'], opt=O_(under='n', boards=True), eaves=True, plain=False, chim=(-.8, .5), pents=False),
        }, farms={
            'Bauernhaus': dict(W=9.6, L=21, ground='plaster', hg=2.7, floors=1, hu=2.4, jet=0, pitch=49, front=['/w.w.w.w\\'], opt=O_(), eaves=True, barnpart=9.5, door=-5.4, band=True),
            'Brickhof': dict(W=9.4, L=19, ground='plaster', hg=2.7, floors=1, hu=2.4, jet=0, pitch=49, front=['/w.w.w\\'], opt=O_(under='n'), eaves=True, barnpart=9, door=-4.8, shut='shutred', band=True, stallbrick=True),
            'Blaues Haus': dict(W=10, L=20, ground='plaster', hg=2.8, floors=1, hu=2.5, jet=0, pitch=49, front=['/w.wqw.w\\'], opt=O_(under='r'), eaves=True, barnpart=8, door=-4.6, timber='timber.blue', band=True),
        }),
}


class _Now:
    """The style currently being built with. Set with use()."""
    s = REGIONS['franken']
    def __getattr__(self, k): return getattr(_Now.s, k)


ST = _Now()


def use(key): _Now.s = REGIONS[key]; return _Now.s
