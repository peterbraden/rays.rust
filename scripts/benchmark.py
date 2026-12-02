#!/usr/bin/env python3
"""Benchmarks of the renderer: speed by commit and machine, integrators, noise.

  # The key scenes (demo/benchmarks/suite.json), each rendered 3 times, on the working tree
  scripts/benchmark.py suite [--runs N] [--scene NAME ...]
  # ... at commits, built in a scratch worktree; or backfill master's history, oldest first
  scripts/benchmark.py suite <commit>...
  scripts/benchmark.py suite --history 20 --every 5
  # Every demo scene at full settings, refreshing their images (hours: run it with nohup)
  scripts/benchmark.py all [--samples N] [--commit] [--resume] [--cpu] [--missing] [scene...]
  # Summarise the latest measurement against the previous one of its kind on this machine
  scripts/benchmark.py report [--kind suite|all]
  # How fast each machine is against the reference, from work both measured
  scripts/benchmark.py machines
  # Every scene's time by commit, a colour a scene and a marker a machine, with error bars
  uv run --with matplotlib scripts/benchmark.py plot [--kind suite|all|any] [--normalise] [scene...]
  # The path tracer, the wavefront integrator and the GPU: time and FLIP against a reference
  scripts/benchmark.py compare 640 360 8 64 256 [--modes trace,wavefront,gpu] [scene...]
  # Noise efficiency of sampling techniques (rays --variance)
  scripts/benchmark.py variance [--renders 4] [scene...]

Speed goes to demo/benchmarks/results.csv (see scripts/benchmarking/results.py for its
columns), comparisons to integrators.csv and noise to variance.csv beside it, each row saying
who measured: the commit, whether its sources were dirty, and the machine (known by its CPU,
or by RAYS_BENCH_MACHINE). Machines compare through work both measured: the same scene,
rendered by the same renderer (the trees of src/, shaders/, Cargo.toml and build.rs) with the
same integrator. On a Mac the machine is kept awake while a benchmark runs.
"""
import argparse
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from benchmarking import allscenes, analysis, common, integrators, plot, suite, variance  # noqa: E402


def comparison_options(p):
    p.add_argument("--preview", action="store_true", help="previews (all --samples)")
    p.add_argument("--metric", default="trace_s",
                   choices=["trace_s", "render_s", "device_s", "setup_s", "shader_s", "wall_s", "build_s"],
                   help="trace_s: the render less the GPU's set-up (default); device_s: the GPU's "
                        "stages; setup_s and shader_s: setting up the GPU and compiling its shader")
    p.add_argument("--reference", help="the machine others are scaled to (default: the one with the most rows)")
    p.add_argument("--min-seconds", type=float, default=1.0,
                   help="times shorter than this don't count towards machines' factors (timer noise)")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0], epilog=__doc__.split("\n", 2)[2],
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="command", required=True)

    p = sub.add_parser("suite", help="render the key scenes several times, at the working tree or at commits")
    p.add_argument("revs", nargs="*", help="commits to build and measure (default: the working tree)")
    p.add_argument("--history", type=int, metavar="N", help="N commits of master's first-parent history")
    p.add_argument("--every", type=int, default=1, metavar="K", help="with --history, every Kth commit")
    p.add_argument("--runs", type=int, help="renders a scene (default: the suite's)")
    p.add_argument("--scene", action="append", help="only this scene of the suite (repeatable)")
    p.add_argument("--suite", default=suite.SUITE, help="the suite file")
    p.add_argument("--force", action="store_true", help="measure commits this machine has measured")
    p.add_argument("--cpu", action="store_true", help="build without the GPU (the working tree or the commits)")
    p.add_argument("--timeout", type=float, default=1800, help="seconds a render may take")

    p = sub.add_parser("all", help="render every demo scene at full settings")
    p.add_argument("scene", nargs="*", help="only these scenes")
    p.add_argument("--missing", action="store_true", help="only scenes that have no image yet")
    p.add_argument("--samples", type=int, help="a preview at N samples, to target/benchmark/all/")
    p.add_argument("--commit", action="store_true", help="commit each image, and the results at the end")
    p.add_argument("--resume", action="store_true", help="carry on from each scene's saved render state")
    p.add_argument("--cpu", action="store_true", help="build without the GPU")
    p.add_argument("--runs", type=int, default=1, help="renders a scene")
    p.add_argument("--list", action="store_true", help="list the scenes and stop")

    p = sub.add_parser("report", help="summarise a measurement against the previous one")
    p.add_argument("--run", help="the measurement (default: the latest)")
    p.add_argument("--against", help="the measurement to compare with")
    p.add_argument("--kind", choices=["suite", "all"], help="only measurements of this kind")
    p.add_argument("--preview", action="store_true", help="previews")
    p.add_argument("--top", type=int, default=10)
    p.add_argument("--threshold", type=float, default=0.1, help="the change in render time worth listing")
    p.add_argument("--min-seconds", type=float,
                   help="ignore scenes quicker than this (default: 0.5 for suite, 5 for all)")
    p.add_argument("--diff", type=float, default=2, help="RMS difference of block averages, in levels, worth listing")

    p = sub.add_parser("machines", help="each machine's speed against the reference")
    comparison_options(p)

    p = sub.add_parser("plot", help="chart every scene's time by commit")
    comparison_options(p)
    p.add_argument("scene", nargs="*", help="only these scenes")
    p.add_argument("--kind", default="any", choices=["suite", "all", "any"])
    p.add_argument("--normalise", action="store_true", help="each machine's times on the reference's scale")
    p.add_argument("--relative", action="store_true",
                   help="each line's times as fractions of its first measurement's, rather than seconds")
    p.add_argument("--scale", default="log", choices=["log", "sqrt", "cbrt", "linear"],
                   help="the time axis: log (default), a square or cube root (between log and linear), or linear")
    p.add_argument("-o", "--output", help="the image (.png, .svg, .pdf; default target/benchmark/history.png)")

    p = sub.add_parser("compare", help="the integrators' time and FLIP against a reference")
    for name in ["width", "height", "low", "high", "ref"]:
        p.add_argument(name, type=int)
    p.add_argument("scene", nargs="*", help="scenes (default: those the GPU renders)")
    p.add_argument("--modes", default="trace,wavefront,gpu")
    p.add_argument("--no-build", action="store_true")

    p = sub.add_parser("variance", help="noise efficiency of fixed scenes")
    p.add_argument("scene", nargs="*", help="only these scenes")
    p.add_argument("--renders", type=int, default=4, help="renders a scene, differing in seed")
    p.add_argument("--no-build", action="store_true")

    args = ap.parse_args()
    if args.command in ["suite", "all"] and not getattr(args, "list", False):
        missing = common.can_diff_images()
        if missing:
            raise SystemExit(f"Can't compare images: {missing}")
    if args.command in ["suite", "all", "compare", "variance"] and not getattr(args, "list", False):
        common.keep_awake()
        common.stop_with_children()
    {"suite": suite.suite, "all": allscenes.run_all, "report": analysis.report,
     "machines": analysis.machines, "plot": plot.plot, "compare": integrators.compare,
     "variance": variance.variance}[args.command](args)


if __name__ == "__main__":
    main()
