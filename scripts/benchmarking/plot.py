"""Every scene's time by the renderer's version on one chart: a colour a scene, a marker and
line style a machine, error bars of one standard deviation where a row is several renders.
Lines join versions of the same scene file; those of files the suite no longer renders as they
were are faded. A marker's fill is the integrator that rendered it
(hollow the path tracer, half the wavefront on the CPU, solid the GPU), and a dotted line marks
each version where scenes moved from one to another. Needs matplotlib:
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


INTEGRATORS = {"path-tracer": ("path tracer", "none"), "wavefront": ("wavefront", "bottom"),
               "gpu": ("GPU", "full")}


def integrator(r):
    # Rows from before rays named its integrator are the path tracer's.
    return r["integrator"] if r["integrator"] in INTEGRATORS else "path-tracer"


def series(rows, keys, xi, value, spread):
    """{(scene, machine, scene hash): [(x, y, error, integrator)...]}: a line per scene file as
    rendered (its overrides included). A version a machine measured more than once is shown by its
    newest measurement."""
    out = {}
    for r in sorted(rows, key=lambda r: r["run"]):
        y = value(r)
        if y is not None:
            x = xi[analysis.renderer(r, keys)]
            out.setdefault((r["scene"], machine_key(r), r["scene_hash"]), {})[x] = (x, y, spread(r), integrator(r))
    return {k: sorted(v.values()) for k, v in out.items()}


def current(rows):
    """{scene: the hash of its newest measurement}: the file as the suite renders it now."""
    return {r["scene"]: r["scene_hash"] for r in sorted(rows, key=lambda r: r["run"])}


def moves(lines):
    """{x: {(from, to): scenes}}: where a line's integrator changes, at the first version
    rendered by the new one."""
    out = {}
    for line in lines.values():
        for (_, _, _, a), (x, _, _, b) in zip(line, line[1:]):
            if a != b:
                out.setdefault(x, {}).setdefault((a, b), 0)
                out[x][(a, b)] += 1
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

    # Versions with something to show: none for a commit whose every render failed.
    labels = versions([r for r in rows if value(r) is not None], keys, dates)
    xi = {v: i for i, v in enumerate(labels)}
    fig, ax = plt.subplots(figsize=(max(10, 0.9 * len(labels) + 6), 9))
    lines = series(rows, keys, xi, value, spread)
    now = current(rows)
    for (scene, machine, scene_hash), line in lines.items():
        m = machines.index(machine)
        # Versions of a scene file the suite no longer renders, faded.
        alpha = 1.0 if now[scene] == scene_hash else 0.3
        xs, ys, es, ins = zip(*line)
        ax.errorbar(xs, ys, yerr=es if any(es) else None, linestyle=LINESTYLES[m % len(LINESTYLES)],
                    color=colour[scene], linewidth=1.2, capsize=3, elinewidth=1, alpha=alpha)
        for name, (_, fill) in INTEGRATORS.items():
            pts = [(x, y) for x, y, i in zip(xs, ys, ins) if i == name]
            if pts:
                ax.plot(*zip(*pts), linestyle="none", marker=MARKERS[m % len(MARKERS)], markersize=6,
                        color=colour[scene], fillstyle=fill, markerfacecoloralt="white", alpha=alpha,
                        **({"markerfacecolor": "white"} if fill == "none" else {}))
    ax.set_yscale("log")
    for x, changes in sorted(moves(lines).items()):
        ax.axvline(x - 0.5, color="grey", linestyle=":", linewidth=1)
        text = ", ".join(f"{n} to {INTEGRATORS[b][0]}" + ("" if a == "path-tracer" else f" from {INTEGRATORS[a][0]}")
                         for (a, b), n in sorted(changes.items(), key=lambda c: -c[1]))
        ax.text(x - 0.45, 0.99, text, transform=ax.get_xaxis_transform(), rotation=90, va="top",
                ha="left", fontsize=7, color="dimgrey")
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
        loc="lower left", bbox_to_anchor=(1.01, 0.12), title="machine", frameon=False)
    ax.add_artist(legend)
    kinds = ax.legend([Line2D([], [], color="black", linestyle="none", marker="o", markersize=7, fillstyle=f,
                              markerfacecoloralt="white", **({"markerfacecolor": "white"} if f == "none" else {}))
                       for _, f in INTEGRATORS.values()],
                      [label for label, _ in INTEGRATORS.values()], loc="lower left", bbox_to_anchor=(1.01, -0.02),
                      title="integrator", frameon=False)
    ax.add_artist(kinds)
    ax.legend([Line2D([], [], color=colour[s], linewidth=3) for s in scenes], scenes,
              loc="upper left", bbox_to_anchor=(1.01, 1), fontsize=8 if len(scenes) < 30 else 7,
              title="scene", ncol=max(1, (len(scenes) + 44) // 45), frameon=False)
    fig.tight_layout()
    target = args.output or os.path.join(common.OUT, "history.png")
    os.makedirs(os.path.dirname(os.path.abspath(target)), exist_ok=True)
    # Legends added as artists are left out of the tight box unless named.
    fig.savefig(target, dpi=130, bbox_inches="tight", bbox_extra_artists=[legend, kinds])
    print(f"Wrote {common.relative(target)}")
