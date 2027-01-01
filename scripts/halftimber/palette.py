"""All colours and surface parameters, as data (linear RGB).

ramp   -> colour per piece, looked up with its random value and written to vertex colour
shader -> which surface shader the renderer should use; the other keys are its parameters
bevel  -> chamfer width in metres, applied to the mesh here
"""
import numpy as np


def wood(dark, light, rough=.8, grey=0., bevel=0.):
    return dict(shader='wood', dark=dark, light=light, rough=rough, grey=grey, bevel=bevel)


def plaster(c0, c1):
    return dict(shader='plaster', dark=c1, light=c0, rough=.92)


def masonry(ramp, scale=6, bump=.02, bevel=0., **k):
    return dict(shader='masonry', ramp=ramp, scale=scale, bump=bump, rough=.88, bevel=bevel, **k)


def tile(ramp, moss=(.13, .13, .05), moss_amount=.6, rough=.78, **k):
    return dict(shader='tile', ramp=ramp, moss=moss, moss_amount=moss_amount, rough=rough, **k)


def plain(c, rough=.5, metal=0., **k):
    return dict(shader='plain', color=c, rough=rough, metal=metal, **k)


def foliage(ramp, translucency=.35):
    return dict(shader='foliage', ramp=ramp, translucency=translucency, rough=.55)


MATERIALS = {
    'timber': wood((.028, .018, .012), (.15, .095, .06), grey=.55, bevel=.012),
    'wood': wood((.05, .033, .02), (.17, .115, .07), grey=.5, bevel=.005),
    'door': wood((.03, .05, .035), (.07, .11, .075), .6),
    'frame': wood((.42, .38, .31), (.7, .66, .57), .55, .1),
    'bark': wood((.05, .035, .025), (.16, .12, .085), .9),
    'shutgreen': wood((.04, .085, .06), (.08, .15, .105), .6),
    'shutred': wood((.13, .025, .018), (.24, .05, .035), .6),
    'plaster': plaster((.78, .7, .56), (.68, .58, .43)),
    'stone': masonry([(0, (.17, .145, .115)), (.35, (.3, .255, .195)), (.7, (.37, .31, .235)), (1, (.235, .215, .19))], bevel=.022),
    'sand': masonry([(0, (.4, .29, .2)), (.5, (.47, .36, .25)), (1, (.38, .31, .24))], 5, .01, .015),
    'brick': masonry([(0, (.2, .07, .045)), (.5, (.3, .115, .07)), (1, (.38, .17, .1))], 12, .006, .006),
    'mortar': masonry([(0, (.33, .29, .235)), (1, (.36, .315, .25))], 9, .012),
    'cobble': masonry([(0, (.1, .095, .09)), (.4, (.17, .155, .14)), (.75, (.235, .205, .175)), (1, (.15, .125, .11))], 9, .006, smooth=True),
    'tile': tile([(0, (.105, .045, .03)), (.12, (.17, .066, .04)), (.5, (.215, .082, .046)), (.88, (.265, .108, .06)), (1, (.15, .075, .052))], moss_amount=.8),
    'cap': tile([(0, (.18, .07, .042)), (1, (.24, .095, .055))], smooth=True),
    'slate': tile([(0, (.045, .05, .06)), (.6, (.085, .092, .105)), (1, (.13, .13, .135))], (.1, .105, .075), .35, .5),
    'slatecap': tile([(0, (.07, .07, .08)), (1, (.1, .1, .11))]),
    'glass': dict(shader='glass', color=(.025, .028, .028), rough=.06),
    'glasslit': dict(shader='glass', color=(.025, .028, .028), rough=.06, emission=(1, .5, .17), emission_strength=2.2),
    'iron': plain((.02, .02, .022), .5, .8),
    'gold': plain((.75, .5, .16), .32, 1.),
    'dark': plain((.012, .01, .009), .9),
    'dial': plain((.02, .032, .06), .5),
    'leaf': foliage([(0, (.02, .05, .012)), (.5, (.05, .105, .022)), (1, (.13, .17, .04))]),
    'flower': foliage([(0, (.5, .015, .02)), (.6, (.7, .04, .05)), (.8, (.75, .2, .28)), (1, (.8, .7, .66))], .25),
    'straw': foliage([(0, (.3, .2, .07)), (1, (.55, .4, .16))], .2),
    'apple': masonry([(0, (.4, .03, .02)), (.6, (.5, .12, .03)), (1, (.35, .4, .06))], 9, .002, smooth=True),
    'cabbage': masonry([(0, (.1, .2, .05)), (1, (.22, .34, .12))], 9, .01, smooth=True),
    'linen': plain((.72, .66, .54), .9), 'clothred': plain((.4, .045, .035), .9), 'clothblue': plain((.05, .1, .2), .9), 'clothgreen': plain((.06, .15, .07), .9),
    'water': dict(shader='water', color=(.02, .035, .028), rough=.04),
    'ground': dict(shader='ground', color=(.1, .13, .04), rough=.95, smooth=True),
}
# Per-building colours, stored on each placed instance so that one mesh can serve several houses.
PLASTERS = [(.78, .7, .56), (.82, .78, .68), (.72, .5, .25), (.66, .43, .32), (.55, .56, .42), (.8, .74, .6), (.7, .6, .42), (.82, .79, .72), (.62, .3, .2), (.74, .66, .5)]
# Of joined houses, stronger: cream, white, ochre, red earth, sage, oxblood, straw, blue-grey.
STREET = [(.74, .62, .42), (.8, .75, .64), (.6, .33, .1), (.5, .22, .13), (.33, .38, .23), (.36, .115, .08), (.7, .52, .25), (.33, .41, .47)]
ROOFS = [(1, 1, 1), (.78, .84, .9), (1.2, 1.25, 1.2), (.85, .72, .66), (.6, .68, .76), (1.25, 1.05, .85), (.95, 1.12, 1.2)]


def ramp(stops, f):
    p = [s[0] for s in stops]
    return np.stack([np.interp(f, p, [s[1][i] for s in stops]) for i in range(3)], -1)


def vertex_colour(name, rnd):
    """Colour for each vertex; also what a plain glTF viewer shows."""
    m = MATERIALS[name]
    if 'ramp' in m: return ramp(m['ramp'], rnd)
    c = np.array(m['color']) if 'color' in m else (np.array(m['dark']) + m['light']) / 2
    k = .7 + .3 * rnd if m['shader'] == 'wood' else np.ones(len(rnd))
    return c * k[:, None]
