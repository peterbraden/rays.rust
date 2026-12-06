#!/usr/bin/env python3
"""Render displaced terrain's test scenes (demo/benchmarks/displacement/) diced each way and
compare each with full dicing: time, peak memory, the vertices its levels come to (if
every cell is seen), and how the picture
differs (block RMS, which noise barely moves; brightness; and how much fine detail is left,
the high-pass energy against full's).

The ways (`--variants`, default all):
  full      as written: each cell diced to its pixels (max_level 8), flattened into the
            kernels' triangles if few enough (`FLATTEN_TRIANGLES`)
  lazy      as full, but diced only as rays meet cells (`RAYS_DISPLACED_LAZY=1`), as a
            bumped terrain always is: the fair comparison for the bumped ways' memory and time
  coarse    diced no finer than level 3, nothing more
  bump      diced no finer than level 3, the rest shaded as bumps
  parallax  diced as finely as outlines, parallax and shadows need, the rest as bumps

    uv run --with pillow --with numpy scripts/displacement-suite.py [--scenes cliff,skyline]
        [--samples 16] [--width 480 --height 270] [--out target/displacement-suite]

Writes <out>/<scene>/<variant>.png, <out>/results.csv and <out>/sheet.png (a row a scene, a
column a way, and under each row the part of the picture where the ways differ most from
full, enlarged three times).
"""
import argparse
import csv
import json
import os
import re
import subprocess
import sys
import time

import numpy as np
from PIL import Image

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SCENES = os.path.join(ROOT, "demo", "benchmarks", "displacement")
VARIANTS = {
    "full": {},
    "lazy": {},
    "coarse": {"max_level": 3},
    "bump": {"max_level": 3, "bump": True},
    "parallax": {"parallax": 0.5},
}


def variant(scene, changes):
    """The scene with every displaced terrain's `displacement_detail` changed."""
    s = json.loads(json.dumps(scene))
    for group in ("geometries", "objects"):
        items = s.get(group, {})
        for item in (items.values() if isinstance(items, dict) else items):
            if isinstance(item, dict) and "displacement" in item:
                item.setdefault("displacement_detail", {}).update(changes)
    return s


def render(binary, scene_path, out, args, env=None):
    cmd = [binary, scene_path, "-o", out, "--fresh", "--samples", str(args.samples)]
    if args.width:
        cmd += ["--width", str(args.width), "--height", str(args.height)]
    t0 = time.time()
    log = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, env={**os.environ, **(env or {})})
    wall = time.time() - t0
    if log.returncode != 0:
        sys.exit(f"{scene_path} failed:\n{log.stdout[-2000:]}{log.stderr[-2000:]}")
    report = json.loads(subprocess.run([binary, "report", out + ".accum", "--json"], cwd=ROOT,
                                       capture_output=True, text=True, check=True).stdout)
    run = report["runs"][-1]
    peak = max((m["peak"] for m in run.get("memory", {}).get("samples", [])), default=0)
    # Path vertices the host shaded on the terrain (its material, or the terrain as a host
    # shape), and the vertices its cells' levels come to, from the build's report.
    shaded = sum(o.get("vertices", 0) for o in run.get("objects", []) if "Displaced" in o.get("name", ""))
    diced = sum(float(m.group(1)) for m in re.finditer(r"up to ([0-9.]+) million vertices", log.stdout))
    build = sum(p["seconds"] for p in run.get("phases", []) if p["name"] == "build")
    # What the cells rays met came to (printed after the render): tiles and bump maps.
    met = [m.groups() for m in re.finditer(r"([0-9.]+) million vertices, ([0-9.]+) MB \(([0-9.]+) MB of it bump maps\), in ([0-9.]+) s", log.stdout)]
    tiles_mb = sum(float(m[1]) for m in met)
    maps_mb = sum(float(m[2]) for m in met)
    met_m = sum(float(m[0]) for m in met)
    dicing_s = sum(float(m[3]) for m in met)
    return {"seconds": wall, "build_s": build, "peak_mb": peak / 1e6, "diced_m": diced, "host_shaded": shaded,
            "met_m": met_m, "tiles_mb": tiles_mb, "maps_mb": maps_mb, "dicing_s": dicing_s,
            "integrator": run.get("decision", {}).get("integrator", "")}


def load(path):
    return np.asarray(Image.open(path).convert("RGB"), dtype=float)


def blocks(a, n=8):
    h, w = a.shape[0] // n * n, a.shape[1] // n * n
    return a[:h, :w].reshape(h // n, n, w // n, n, 3).mean((1, 3))


def detail(a):
    """RMS of what an 8-pixel box blur takes away: the picture's fine detail (and its noise)."""
    b = blocks(a).repeat(8, 0).repeat(8, 1)
    return float(np.sqrt(((a[:b.shape[0], :b.shape[1]] - b) ** 2).mean()))


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--scenes", help="comma-separated names (default: every scene there)")
    p.add_argument("--variants", default=",".join(VARIANTS))
    p.add_argument("--samples", type=int, default=16)
    p.add_argument("--width", type=int)
    p.add_argument("--height", type=int)
    p.add_argument("--out", default=os.path.join(ROOT, "target", "displacement-suite"))
    p.add_argument("--binary", default=os.path.join(ROOT, "target", "release", "rays"))
    args = p.parse_args()
    if args.width and not args.height:
        p.error("--width needs --height")
    names = args.scenes.split(",") if args.scenes else sorted(f[:-5] for f in os.listdir(SCENES) if f.endswith(".json"))
    variants = args.variants.split(",")
    if "full" not in variants:
        variants = ["full"] + variants
    rows = []
    sheet = []
    for name in names:
        scene = json.load(open(os.path.join(SCENES, name + ".json")))
        os.makedirs(os.path.join(args.out, name), exist_ok=True)
        images = {}
        for v in variants:
            path = os.path.join(args.out, name, v + ".json")
            with open(path, "w") as f:
                json.dump(variant(scene, VARIANTS[v]), f)
            png = os.path.join(args.out, name, v + ".png")
            stats = render(args.binary, path, png, args, {"RAYS_DISPLACED_LAZY": "1"} if v == "lazy" else None)
            images[v] = load(png)
            full = images["full"]
            stats.update(scene=name, variant=v,
                         block_rms=float(np.sqrt(((blocks(images[v]) - blocks(full)) ** 2).mean())),
                         bias=float(images[v].mean() - full.mean()),
                         detail=detail(images[v]) / max(detail(full), 1e-9))
            rows.append(stats)
            print(f"{name:20} {v:9} {stats['seconds']:7.1f} s (build {stats['build_s']:5.1f})"
                  f" {stats['peak_mb']:7.0f} MB {stats['diced_m']:6.1f} M diced"
                  f" (met {stats['met_m']:5.2f} M, {stats['tiles_mb']:6.1f} MB, maps {stats['maps_mb']:5.1f} MB, dicing {stats['dicing_s']:5.1f} s)"
                  f"  block RMS {stats['block_rms']:5.2f}  bias {stats['bias']:+5.2f}"
                  f"  detail {stats['detail']:4.2f}  ({stats['integrator']})", flush=True)
        sheet.append([images[v] for v in variants])
    fields = ["scene", "variant", "seconds", "build_s", "peak_mb", "diced_m", "met_m", "tiles_mb", "maps_mb", "dicing_s", "host_shaded", "block_rms", "bias", "detail", "integrator"]
    with open(os.path.join(args.out, "results.csv"), "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=fields)
        w.writeheader()
        w.writerows({k: r[k] for k in fields} for r in rows)
    # Each scene's row of pictures, and under it the same crop of each: the part a sixth of
    # the picture's width where the ways differ most from full, enlarged to the picture's size.
    h, w = sheet[0][0].shape[:2]
    cw, ch = w // 3, h // 3
    parts = []
    for row in sheet:
        full = row[0]
        diff = sum(np.abs(blocks(im, 16) - blocks(full, 16)).sum(2) for im in row[1:])
        by, bx = np.unravel_index(np.argmax(diff), diff.shape)
        y0 = int(min(max(by * 16 + 8 - ch // 2, 0), h - ch))
        x0 = int(min(max(bx * 16 + 8 - cw // 2, 0), w - cw))
        parts.append(np.concatenate([im[:h, :w] for im in row], 1))
        parts.append(np.concatenate([np.kron(im[y0:y0 + ch, x0:x0 + cw], np.ones((3, 3, 1))) for im in row], 1))
    Image.fromarray(np.concatenate(parts, 0).clip(0, 255).astype(np.uint8)).save(os.path.join(args.out, "sheet.png"))
    print("Wrote", os.path.join(args.out, "results.csv"), "and sheet.png; columns:", ", ".join(variants))


if __name__ == "__main__":
    main()
