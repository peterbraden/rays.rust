"""All colours and surface parameters, as data (linear RGB).

ramp or color  -> colour per piece, looked up with its random value, written as vertex colour
tex            -> what it is made of (shader() below); the textures are the renderer's
tint           -> the colour is given per placed building instead (plaster) or also (roofs, brick)
bevel          -> chamfer width in metres; smooth -> shared normals
"""
import numpy as np



def wood(c, rough=.85, bevel=0., tex='wood'): return dict(color=c, vary=.45, rough=rough, bevel=bevel, tex=tex)
def masonry(ramp, bevel=0., tex='stone', **k): return dict(ramp=ramp, rough=.95, bevel=bevel, tex=tex, **k)
def tile(ramp, moss=.6, rough=.9, **k): return dict(ramp=ramp, moss=moss, rough=rough, tex='clay', tint=True, **k)
def plain(c, rough=.5, metal=0., **k): return dict(color=c, rough=rough, metal=metal, **k)
def scatter(ramp): return dict(ramp=ramp, rough=.9)


MATERIALS = {
    'timber': wood((0.2, 0.128, 0.08), .9, 0.012),
    'timber.brown': wood((0.23, 0.12, 0.068), .9, 0.012),
    'timber.black': wood((0.075, 0.058, 0.048), .9, 0.012),
    'timber.grey': wood((0.27, 0.225, 0.175), .9, 0.012),
    'timber.red': wood((.235, .041, .024), .85, .012),
    'timber.blue': wood((0.42, 0.49, 0.5), .9, 0.012),
    'dung': scatter([(0, (.06, .04, .02)), (.7, (.14, .09, .04)), (1, (.3, .21, .08))]),
    'carved': wood((0.58, 0.32, 0.1), .9, 0.004),
    'carvedred': wood((0.34, 0.07, 0.04), .9, 0.004),
    'wood': wood((0.24, 0.165, 0.1), .9, 0.005),
    'door': wood((0.07, 0.115, 0.078), .7, 0., 'paint'),
    'frame': wood((0.72, 0.68, 0.59), .7, 0., 'paint'),
    'bark': wood((.2, .15, .105), .95),
    'shutgreen': wood((0.058, 0.115, 0.08), .7, 0., 'paint'),
    'shutred': wood((0.17, 0.032, 0.021), .7, 0., 'paint'),
    'plaster': dict(color=(1, 1, 1), rough=.95, tex='plaster', tint=True),
    'stone': masonry([(0, (.17, .145, .115)), (.35, (.3, .255, .195)), (.7, (.37, .31, .235)), (1, (.235, .215, .19))], bevel=.022),
    'sand': masonry([(0, (.4, .29, .2)), (.5, (.47, .36, .25)), (1, (.38, .31, .24))], .015),
    'brick': masonry([(0, (.2, .07, .045)), (.5, (.3, .115, .07)), (1, (.38, .17, .1))], .006, 'clay'),
    'brickwork': masonry([(0, (.17, .06, .04)), (.3, (.27, .098, .06)), (.75, (.34, .135, .08)), (1, (.24, .1, .075))], 0., 'clay', tint=True),
    'pantile': tile([(0, (.2, .068, .035)), (.5, (.29, .1, .05)), (1, (.24, .08, .045))], moss=.55, smooth=True),
    # lake towns
    'stucco': dict(color=(1, 1, 1), rough=.9, tex='plaster', tint=True, bevel=.006),
    'bugnato': dict(color=(1, 1, 1), rough=.93, tex='plaster', tint=True, bevel=.018),
    'persiana': dict(color=(1, 1, 1), vary=.3, rough=.7, tex='paint', tint=True),
    'serramento': wood((.13, .075, .045), .7, 0., 'paint'),
    'granite': masonry([(0, (.36, .35, .335)), (.5, (.43, .42, .4)), (1, (.5, .485, .455))], .008),
    'paving': masonry([(0, (.15, .147, .14)), (.5, (.2, .195, .185)), (1, (.25, .24, .22))], .008),
    'carvedstone': masonry([(0, (.36, .345, .32)), (1, (.46, .44, .405))]),
    'turned': masonry([(0, (.4, .39, .37)), (1, (.47, .46, .435))], smooth=True),
    'schist': masonry([(0, (.085, .078, .07)), (.3, (.17, .145, .115)), (.55, (.13, .128, .125)), (.8, (.23, .19, .14)), (1, (.2, .14, .095))], 0.),
    'gneiss': masonry([(0, (.12, .11, .1)), (.3, (.23, .21, .18)), (.6, (.18, .172, .16)), (.85, (.3, .26, .21)), (1, (.26, .195, .14))], .014),
    'piode': dict(ramp=[(0, (.16, .158, .15)), (.5, (.24, .235, .225)), (1, (.33, .315, .29))], moss=.7, rough=.92, tex='stone'),
    'coppo': tile([(0, (.2, .088, .05)), (.25, (.31, .125, .065)), (.6, (.4, .175, .09)), (.85, (.47, .25, .14)), (1, (.27, .135, .085))], .35, smooth=True),
    'lake': dict(color=(.012, .04, .045), rough=.06, smooth=True),
    'zinc': plain((.27, .29, .3), .5, .6),
    'majolica': dict(ramp=[(0, (.03, .13, .13)), (.35, (.05, .2, .17)), (.6, (.1, .27, .22)), (.85, (.36, .27, .08)), (1, (.05, .11, .2))], rough=.22),
    'awning': plain((.6, .33, .08), .92), 'opal': plain((.85, .82, .74), .2),
    'bronze': plain((.16, .13, .07), .45, .9),
    'copper': plain((.22, .13, .08), .5, .8),
    'lime': dict(color=(.62, .58, .5), rough=.95, tex='plaster'),
    'soil': plain((.035, .024, .016), .98),
    'leaded': plain((.025, .03, .032), .08),
    'mortar': masonry([(0, (.33, .29, .235)), (1, (.36, .315, .25))]),
    'cobble': masonry([(0, (.1, .095, .09)), (.4, (.17, .155, .14)), (.75, (.235, .205, .175)), (1, (.15, .125, .11))], smooth=True),
    'tile': tile([(0, (.105, .045, .03)), (.12, (.17, .066, .04)), (.5, (.215, .082, .046)), (.88, (.265, .108, .06)), (1, (.15, .075, .052))], moss=.8),
    'cap': tile([(0, (.18, .07, .042)), (1, (.24, .095, .055))], smooth=True),
    'slate': tile([(0, (.045, .045, .048)), (.6, (.08, .08, .083)), (1, (.125, .12, .115))], .4, .8),
    'slatecap': tile([(0, (.07, .07, .08)), (1, (.1, .1, .11))]),
    'glass': dict(color=(1, 1, 1), rough=.03, transmission=1.),
    'glow': dict(color=(1, .75, .45), rough=1., emission=(1, .55, .22)),
    'lead': plain((.09, .092, .095), .55, .6),
    'iron': plain((.02, .02, .022), .5, .8),
    'gold': plain((.75, .5, .16), .32, 1.),
    'dark': plain((.012, .01, .009), .9),
    'dial': plain((.02, .032, .06), .5),
    'straw': scatter([(0, (.3, .2, .07)), (1, (.55, .4, .16))]),
    'linen': plain((.72, .66, .54), .9), 'clothred': plain((.4, .045, .035), .9), 'clothblue': plain((.05, .1, .2), .9), 'clothgreen': plain((.06, .15, .07), .9),
    'water': dict(color=(.02, .035, .028), rough=.05),
    'ground': dict(color=(.1, .13, .04), rough=.95, smooth=True, tex='ground'),
    # what planting.py grows
    'leaf': dict(ramp=[(0, (.02, .05, .012)), (.5, (.05, .105, .022)), (1, (.13, .17, .04))], rough=.55, translucency=.35),
    'flower': dict(ramp=[(0, (.5, .015, .02)), (.6, (.7, .04, .05)), (.8, (.75, .2, .28)), (1, (.8, .7, .66))], rough=.55, translucency=.25),
    'cabbage': scatter([(0, (.1, .2, .05)), (1, (.22, .34, .12))]),
}
# Plaster of joined houses, stronger than single ones': cream, white, ochre, red earth, sage, oxblood, straw, blue-grey.
STREET = [(.74, .62, .42), (.8, .75, .64), (.6, .33, .1), (.5, .22, .13), (.33, .38, .23), (.36, .115, .08), (.7, .52, .25), (.33, .41, .47)]
# What a texture leaves of the colours here, which are brighter to make up for it; textures themselves are the renderer's.
SHADE = {'wood': .56, 'paint': .89, 'plaster': .92}


def shader(name):
    """Which family of the renderer's materials a material belongs to."""
    m = MATERIALS[name]; t = m.get('tex')
    if name in ('water', 'lake'): return 'water'
    if name in ('glass', 'glow', 'ground'): return name
    if name in ('leaf', 'flower', 'cabbage', 'straw', 'dung'): return 'foliage'
    if 'moss' in m: return 'tile'
    return {'wood': 'wood', 'paint': 'paint', 'plaster': 'plaster', 'stone': 'masonry', 'clay': 'masonry'}.get(t, 'masonry' if 'ramp' in m else 'plain')


def ramp(stops, f):
    p = [s[0] for s in stops]
    return np.stack([np.interp(f, p, [s[1][i] for s in stops]) for i in range(3)], -1)


def vertex_colour(name, rnd):
    """Colour for each vertex, by its piece's random value."""
    m = MATERIALS[name]; c = ramp(m['ramp'], rnd) if 'ramp' in m else np.array(m['color']) * (1 - m.get('vary', 0) * (1 - rnd))[:, None]
    return c * SHADE.get(m.get('tex'), 1.)
