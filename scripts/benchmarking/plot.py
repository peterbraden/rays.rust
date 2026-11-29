"""Every scene's time by the renderer's version on one chart: a colour a scene, a marker and
line style a machine, error bars of one standard deviation where a row is several renders.
Lines join versions of the same scene file. Needs matplotlib:
  uv run --with matplotlib scripts/benchmark.py plot
"""
import os
import sys

from benchmarking import analysis, common, results
from benchmarking.common import machine_key, num

LINESTYLES = ["-", "--", ":", "-."]
MARKERS = ["o", "s", "^", "D", "v", "P"]


def versions(rows, keys, dates):
    """The renderer's versions in order of their first commit, each labelled by it."""
    labels = {}
    for r in sorted(rows, key=lambda r: (dates.get(r["commit"], ""), r["run"])):
        labels.setdefault(analysis.renderer(r, keys), r["commit"][:7] + ("*" if r["dirty"] == "1" else ""))
    return labels


def series(rows, keys, xi, value, spread):
    """{(scene, machine): [[(x, y, error)...] a line per unchanged scene file]}. A version a
    machine measured more than once is shown by its newest measurement."""
    out = {}
    groups = {}
    for r in sorted(rows, key=lambda r: r["run"]):
        y = value(r)
        if y is not None:
            x = xi[analysis.renderer(r, keys)]
            groups.setdefault((r["scene"], machine_key(r)), {})[(x, r["scene_hash"])] = (x, y, spread(r), r["scene_hash"])
    for key, newest in groups.items():
        pts = sorted(newest.values(), key=lambda p: p[0])
        lines, line = [], []
        for p in pts:
            if line and p[3] != line[-1][3]:
                lines.append(line)
                line = []
            line.append(p)
        lines.append(line)
        out[key] = [[p[:3] for p in l] for l in lines]
    return out


def plot(args):
    try:
        import matplotlib
        matplotlib.use("Agg")
        import matplotlib.pyplot as plt
        from matplotlib.lines import Line2D
    except ImportError:
        sys.exit("plot needs matplotlib: uv run --with matplotlib scripts/benchmark.py plot")
    rows = [r for r in results.read(args.preview)
            if (args.kind == "any" or r["kind"] == args.kind) and (not args.scene or r["scene"] in args.scene)]
    if not rows:
        sys.exit(f"No {args.kind} rows to plot")
    commits = {r["commit"] for r in rows}
    keys = analysis.renderer_keys(commits)
    dates = {c: common.git("log", "-1", "--format=%cI", c) for c in commits}
    labels = versions(rows, keys, dates)
    xi = {v: i for i, v in enumerate(labels)}
    machines = sorted({machine_key(r) for r in rows},
                      key=lambda m: min(r["run"] for r in rows if machine_key(r) == m))
    factors, ref = analysis.machine_factors(rows, keys, args.metric, args.reference, args.min_seconds)
    scenes = sorted({r["scene"] for r in rows})
    palette = [*plt.get_cmap("tab10").colors, *plt.get_cmap("tab20b").colors, *plt.get_cmap("tab20c").colors]
    colour = {s: palette[i % len(palette)] for i, s in enumerate(scenes)}
    std = args.metric.replace("_s", "_std_s")

    def scale(r):
        if not args.normalise:
            return 1.0
        f = factors.get((machine_key(r), analysis.device(r)))
        return None if f is None else f[0]

    def value(r):
        v, s = analysis.metric(r, args.metric), scale(r)
        return None if r["status"] != "ok" or not v or v <= 0 or s is None else v * s

    def spread(r):
        e, s = analysis.metric(r, std), scale(r)
        return (e or 0) * (s or 0)

    fig, ax = plt.subplots(figsize=(max(10, 0.9 * len(labels) + 6), 9))
    lines = series(rows, keys, xi, value, spread)
    for (scene, machine), parts in lines.items():
        m = machines.index(machine)
        for part in parts:
            xs, ys, es = zip(*part)
            ax.errorbar(xs, ys, yerr=es if any(es) else None, linestyle=LINESTYLES[m % len(LINESTYLES)],
                        marker=MARKERS[m % len(MARKERS)], color=colour[scene], linewidth=1.2,
                        markersize=5, capsize=3, elinewidth=1)
    ax.set_yscale("log")
    ax.set_xticks(range(len(labels)), list(labels.values()), rotation=45, ha="right")
    ax.set_xlim(-0.5, len(labels) - 0.5)
    ax.set_xlabel("renderer version (first commit; commits changing only scripts or statistics share one; * dirty)")
    what = {"trace_s": "render time less the GPU's setup", "render_s": "render time",
            "device_s": "time in the GPU's stages", "setup_s": "GPU setup", "shader_s": "shader compilation",
            "wall_s": "wall time", "build_s": "build time"}[args.metric]
    ax.set_ylabel(f"{what}, s" + (f" (on {ref}'s scale)" if args.normalise else "") + "; bars: ±1 s.d. of the runs")
    ax.grid(True, which="major", alpha=0.3)
    ax.set_title(f"{args.kind if args.kind != 'any' else 'all'} measurements: {what} by commit, "
                 f"{len(scenes)} scenes on {len(machines)} machines")
    legend = ax.legend(
        [Line2D([], [], color="black", linestyle=LINESTYLES[i % len(LINESTYLES)], marker=MARKERS[i % len(MARKERS)])
         for i in range(len(machines))],
        [m + (" (reference)" if args.normalise and m == ref else "") for m in machines],
        loc="upper left", title="machine")
    ax.add_artist(legend)
    ax.legend([Line2D([], [], color=colour[s], linewidth=3) for s in scenes], scenes,
              loc="upper left", bbox_to_anchor=(1.01, 1), fontsize=8 if len(scenes) < 30 else 7,
              title="scene", ncol=max(1, (len(scenes) + 44) // 45), frameon=False)
    fig.tight_layout()
    target = args.output or os.path.join(common.OUT, "history.png")
    os.makedirs(os.path.dirname(os.path.abspath(target)), exist_ok=True)
    fig.savefig(target, dpi=130, bbox_inches="tight")
    print(f"Wrote {common.relative(target)}")
