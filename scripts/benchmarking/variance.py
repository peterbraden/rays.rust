"""The noise of fixed scenes, to compare sampling techniques (was scripts/variance.sh).

For each scene, the relative mean squared error of one render and the efficiency
1 / (relMSE x time), from several renders differing only in their seed (`rays --variance`).
Run before and after a change, at the same settings: ratios of efficiency are what matter.
Built without the GPU, as before, so that the integrators measured are the CPU's. Rows are
appended to demo/benchmarks/variance.csv with who measured, and printed.
"""
import os
import re

from benchmarking import common

CSV = os.path.join(common.BENCH, "variance.csv")
OUT = os.path.join(common.OUT, "variance")
FIELDS = [*common.MACHINE_FIELDS, "scene", "scene_hash", "width", "height", "samples", "renders",
          "seconds", "rel_mse", "median_rel_mse", "efficiency"]
# scene, width, height, samples per pixel
SCENES = [
    ("demo/reference/cornell-box.json", 256, 256, 64),
    ("demo/benchmarks/spheres.json", 320, 240, 64),
    ("demo/benchmarks/glossy-sun.json", 480, 240, 64),
    ("demo/benchmarks/lamps.json", 480, 270, 64),
    ("demo/scenes/forest.json", 400, 200, 8),
    ("demo/scenes/orbit.json", 160, 80, 4),
]


def parse(text):
    """`rays --variance`'s report: seconds a render, mean and median relMSE, efficiency."""
    out = {}
    if m := re.search(r"per pixel, ([0-9.]+) s each", text):
        out["seconds"] = m.group(1)
    if m := re.search(r"relMSE of one render: mean ([0-9.e+-]+), median ([0-9.e+-]+)", text):
        out["rel_mse"], out["median_rel_mse"] = m.groups()
    if m := re.search(r"Efficiency 1 / \(relMSE x time\): ([0-9.e+-]+)", text):
        out["efficiency"] = m.group(1)
    return out


def variance(args):
    os.makedirs(OUT, exist_ok=True)
    if not args.no_build and not common.build(os.path.join(OUT, "build.log"), gpu=False):
        raise SystemExit(f"Build failed: see {common.relative(os.path.join(OUT, 'build.log'))}")
    scenes = [s for s in SCENES if not args.scene or common.scene_name(s[0]) in args.scene]
    run = common.now_utc()
    columns = common.machine_columns(run, common.git("rev-parse", "HEAD"), common.dirty_tree())
    print(f"{'scene':<16} {'seconds':>10} {'relMSE':>10} {'median':>10} {'efficiency':>12}")
    for scene, width, height, samples in scenes:
        name = common.scene_name(scene)
        log = os.path.join(OUT, name + ".log")
        common.timed([common.RAYS, scene, "--width", str(width), "--height", str(height),
                      "--samples", str(samples), "--variance", str(args.renders),
                      "-o", os.path.join(OUT, name + ".png")], log)
        figures = parse(common.read_text(log))
        row = {k: "" for k in FIELDS}
        row.update(columns)
        row.update(figures)
        row.update({"scene": name, "scene_hash": common.file_hash(os.path.join(common.ROOT, scene)),
                    "width": width, "height": height, "samples": samples, "renders": args.renders})
        common.append_row(CSV, row, FIELDS)
        print(f"{name:<16} {row['seconds'] or '-':>10} {row['rel_mse'] or '-':>10} "
              f"{row['median_rel_mse'] or '-':>10} {row['efficiency'] or '-':>12}", flush=True)
