#!/usr/bin/env python3
"""Grow a village's plan from a seed on land that is already there, and draw it as a map.

    uv run --with numpy --with scipy --with pillow scripts/grow-village.py OUT.png [--land valley|lake|hill] [--seed 1 2 ...] [--houses 90]

The plans are laid side by side, a row for each land. See `settlement/`.
"""
import argparse, time
from PIL import Image

from settlement import chart, grow, land


def main():
    a = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    a.add_argument('out')
    a.add_argument('--land', nargs='+', default=list(land.LANDS), choices=list(land.LANDS))
    a.add_argument('--land-seed', type=int, default=1, help='the same land for every village')
    a.add_argument('--seed', nargs='+', type=int, default=[1, 2, 3])
    a.add_argument('--houses', type=int, default=90)
    a.add_argument('--span', type=float, default=440, help='metres across each map')
    a.add_argument('--scale', type=float, default=2, help='pixels to a metre')
    a = a.parse_args()
    rows = []
    for name in a.land:
        ground = land.LANDS[name](a.land_seed)
        for seed in a.seed:
            t = time.time()
            plan = grow.grow(ground, seed, a.houses)
            print(f'{name} {seed}: {len(plan.plots)} plots, {sum(p.joined for p in plan.plots)} joined, {len(plan.ways)} ways, {time.time() - t:.1f} s', flush=True)
            rows.append(chart.draw(plan, a.span, a.scale))
    w, h, k = *rows[0].size, len(a.seed)
    sheet = Image.new('RGB', (w * k + 8 * (k - 1), h * len(a.land) + 8 * (len(a.land) - 1)), 'white')
    for i, im in enumerate(rows): sheet.paste(im, ((w + 8) * (i % k), (h + 8) * (i // k)))
    sheet.save(a.out)


if __name__ == '__main__':
    main()
