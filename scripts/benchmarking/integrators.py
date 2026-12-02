"""The path tracer, the wavefront integrator and the GPU on the same scenes (was
scripts/benchmark-gpu.sh).

For each scene and integrator, at one size: the time at LOW and HIGH samples per pixel (their
difference is the cost of a sample without setup), rays per second, and the mean FLIP error at
both against a path tracer reference at REF samples (rendered once and kept in
target/benchmark/integrators/). A render that fell back to another integrator is marked so.
Rows are appended to demo/benchmarks/integrators.csv with who measured, and printed.

Scenes default to those the GPU renders, found by trying each at one sample.
"""
import glob
import os

from benchmarking import common

CSV = os.path.join(common.BENCH, "integrators.csv")
OUT = os.path.join(common.OUT, "integrators")
FIELDS = [*common.MACHINE_FIELDS, "scene", "scene_hash", "integrator", "fallback", "width",
          "height", "spp", "wall_s", "render_s", "rays", "mrays_per_s", "flip"]
FLAGS = {"trace": [], "wavefront": ["--wavefront"], "gpu": ["--gpu"]}


def gpu_scenes():
    found = []
    probe = os.path.join(OUT, "probe.png")
    for pattern in ["demo/*.json", "demo/scenes/*.json", "demo/benchmarks/*.json"]:
        for path in sorted(glob.glob(os.path.join(common.ROOT, pattern))):
            log = os.path.join(OUT, "probe.log")
            common.timed([common.RAYS, path, "--fresh", "--gpu", "--samples", "1", "--width", "64",
                          "--height", "64", "-o", probe], log, timeout=120)
            if "- GPU:" in common.read_text(log):
                found.append(path)
    return found


def fell_back(mode, log_text):
    """Whether a render asked of the GPU or the wavefront integrator went to another."""
    if mode == "gpu":
        return "- GPU:" not in log_text
    if mode == "wavefront":
        return "- Wavefront integrator:" not in log_text and "- Integrator: the wavefront" not in log_text
    return False


def compare(args):
    os.makedirs(OUT, exist_ok=True)
    if not args.no_build and not common.build(os.path.join(OUT, "build.log"), gpu=True):
        raise SystemExit(f"Build failed: see {common.relative(os.path.join(OUT, 'build.log'))}")
    paths = [common.find_scene(s) or s for s in args.scene] or gpu_scenes()
    run = common.now_utc()
    columns = common.machine_columns(run, common.git("rev-parse", "HEAD"), common.dirty_tree())
    size = ["--width", str(args.width), "--height", str(args.height)]
    print(f"{'scene':<22} {'integrator':<10} {'spp':>5} {'wall':>8} {'render':>8} {'Mrays/s':>8} {'FLIP':>8}")
    for path in paths:
        name = common.scene_name(path)
        ref = os.path.join(OUT, f"{name}-ref-{args.width}x{args.height}-{args.ref}.exr")
        if not os.path.exists(ref):
            common.timed([common.RAYS, path, "--fresh", *size, "--samples", str(args.ref), "-o", ref],
                         os.path.join(OUT, f"{name}-ref.log"))
        for mode in args.modes.split(","):
            for spp in [args.low, args.high]:
                log = os.path.join(OUT, f"{name}-{mode}-{spp}.log")
                status, wall = common.timed(
                    [common.RAYS, path, "--fresh", *FLAGS[mode], *size, "--samples", str(spp),
                     "-o", os.path.join(OUT, f"{name}-{mode}-{spp}.png"), "--compare", ref], log)
                text = common.read_text(log)
                figures = common.parse_log(text)
                row = {k: "" for k in FIELDS}
                row.update(columns)
                row.update({k: figures.get(k, "") for k in ["render_s", "rays", "mrays_per_s", "flip", "gpu"]})
                row.update({"scene": name, "scene_hash": common.file_hash(path), "integrator": mode,
                            "fallback": "1" if fell_back(mode, text) else "", "width": args.width,
                            "height": args.height, "spp": spp, "wall_s": f"{wall:.3f}"})
                if status != 0:
                    row["flip"] = "failed"
                common.append_row(CSV, row, FIELDS)
                flip = "fallback" if row["fallback"] else row["flip"]
                print(f"{name:<22} {mode:<10} {spp:>5} {wall:>8.2f} {row['render_s'] or '-':>8} "
                      f"{row['mrays_per_s'] or '-':>8} {flip or '-':>8}", flush=True)
