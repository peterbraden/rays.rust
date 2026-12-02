"""Comparing measurements: between runs on a machine, and between machines.

A machine is known by the `machine` column (RAYS_BENCH_MACHINE), or by its CPU. Two rows
measure the same work when they render the same scene (scene_hash) with the same renderer:
the trees of src/, shaders/, Cargo.toml and build.rs at the row's commit, so commits that
change only scripts, images or statistics count as one. A dirty row is a renderer of its own.
Rows that measure the same work on two machines give the ratio of their speeds; the median
over many scenes is the machines' factor, kept apart for the GPU and the CPU, which differ
between machines by different amounts. A new machine is linked by measuring a commit another
has measured: `suite <commit>` builds it.
"""
import hashlib
import os
import subprocess

from benchmarking import common
from benchmarking.common import hours, machine_key, num

RENDERER_PATHS = ["src", "shaders", "Cargo.toml", "build.rs"]


def device(row):
    return "gpu" if row["integrator"] == "gpu" else "cpu"


_renderer_cache = {}


def renderer_key(commit):
    """A hash of the trees the commit's renderer is built from; the commit if unknown."""
    if commit not in _renderer_cache:
        out = subprocess.run(["git", "ls-tree", commit, "--", *RENDERER_PATHS], cwd=common.ROOT,
                             capture_output=True, text=True)
        _renderer_cache[commit] = (hashlib.sha256(out.stdout.encode()).hexdigest()[:12]
                                   if out.returncode == 0 and out.stdout else commit[:12])
    return _renderer_cache[commit]


def renderer_keys(commits):
    return {c: renderer_key(c) for c in commits}


def renderer(row, keys):
    key = keys.get(row["commit"], row["commit"][:12])
    return f"{key}+dirty@{row['run']}" if row["dirty"] == "1" else key


def median(values):
    v = sorted(values)
    n = len(v)
    return None if not n else v[n // 2] if n % 2 else (v[n // 2 - 1] + v[n // 2]) / 2


def work(row, keys):
    """What a row measured, so that rows with equal keys can be compared."""
    return (renderer(row, keys), row["scene"], row["scene_hash"], row["integrator"])


def metric(row, name):
    """A row's figure; trace_s, the render less the GPU's set-up, is render_s for rows measured
    before it was recorded whose logs are gone."""
    v = num(row, name)
    if v is None and name in ("trace_s", "trace_std_s"):
        v = num(row, name.replace("trace", "render"))
    return v


def timings(rows, keys, metric_name, min_seconds):
    """{work: {machine: median metric}} over the rows that rendered."""
    out = {}
    for r in rows:
        v = metric(r, metric_name)
        if r["status"] != "ok" or v is None or v < min_seconds:
            continue
        out.setdefault(work(r, keys), {}).setdefault(machine_key(r), []).append(v)
    return {w: {m: median(vs) for m, vs in ms.items()} for w, ms in out.items()}


def machine_factors(rows, keys, metric="trace_s", reference=None, min_seconds=1.0):
    """Each (machine, device)'s factor onto the reference machine's times.

    A time on machine M times its factor is the time the reference would take. Factors are
    medians of the ratios over the work both machines measured, chained through other
    machines where two never measured the same work (the link with the most pairs first).
    Returns ({(machine, device): (factor, pairs, via)}, reference).
    """
    machines = sorted({machine_key(r) for r in rows})
    if not machines:
        return {}, reference
    if reference is None:
        # The machine with the most rows: the most work for others to have in common with it.
        counts = {m: sum(1 for r in rows if machine_key(r) == m) for m in machines}
        reference = max(machines, key=lambda m: (counts[m], m))
    ratios = {}
    for w, ms in timings(rows, keys, metric, min_seconds).items():
        dev = "gpu" if w[3] == "gpu" else "cpu"
        for a in ms:
            for b in ms:
                if a != b:
                    ratios.setdefault((a, b, dev), []).append(ms[a] / ms[b])
    factors = {}
    for dev in ["cpu", "gpu"]:
        known = {reference: 1.0}
        factors[(reference, dev)] = (1.0, None, None)
        while True:
            links = [(len(ratios[(a, b, dev)]), a, b) for (a, b, d) in ratios
                     if d == dev and a in known and b not in known]
            if not links:
                break
            n, a, b = max(links)
            # t_a = t_b * r, so the reference's time is t_b * r * factor_a.
            known[b] = known[a] * median(ratios[(a, b, dev)])
            factors[(b, dev)] = (known[b], n, None if a == reference else a)
    return factors, reference


def machines(args):
    from benchmarking import results
    rows = results.read(args.preview)
    keys = renderer_keys({r["commit"] for r in rows})
    factors, ref = machine_factors(rows, keys, args.metric, args.reference, args.min_seconds)
    print(f"Machines, against {ref} ({args.metric}; a factor above 1: slower than it):")
    for m in sorted({machine_key(r) for r in rows}):
        mine = [r for r in rows if machine_key(r) == m]
        gpu = next((r["gpu"] for r in mine if r["gpu"]), "")
        ram = next((r["ram_gib"] for r in mine if r["ram_gib"]), "")
        print(f"\n  {m}: {len({r['run'] for r in mine})} measurements, {mine[0]['threads']} threads"
              f"{', ' + ram + ' GiB' if ram else ''}{', GPU ' + gpu if gpu else ''}")
        for dev in ["cpu", "gpu"]:
            f = factors.get((m, dev))
            if f is None:
                print(f"    {dev}: no work in common with {ref}")
            elif f[1] is None:
                print(f"    {dev}: the reference")
            else:
                print(f"    {dev}: x{1 / f[0]:.2f} the time, over {f[1]} scenes{' via ' + f[2] if f[2] else ''}")


def report(args):
    """Summarise a measurement and compare it with the previous one of its kind on its machine."""
    from benchmarking import results
    rows = results.read(args.preview)
    if args.kind:
        rows = [r for r in rows if r["kind"] == args.kind]
    if not rows:
        print("No measurements recorded")
        return
    run = args.run or rows[-1]["run"]
    this = [r for r in rows if r["run"] == run]
    if not this:
        print(f"No measurement {run}")
        return
    machine, kind = machine_key(this[0]), this[0]["kind"]
    earlier = sorted({r["run"] for r in rows if r["run"] < run and machine_key(r) == machine
                      and r["kind"] == kind and r["preview_samples"] == this[0]["preview_samples"]})
    prev_run = args.against or (earlier[-1] if earlier else None)
    prev = {r["scene"]: r for r in rows if r["run"] == prev_run}

    ok = [r for r in this if r["status"] == "ok"]
    print(f"{kind} {run} at {this[0]['commit'][:9]}{' (dirty)' if this[0]['dirty'] == '1' else ''} on {machine}: "
          f"{len(ok)} of {len(this)} scenes rendered, {hours(sum((num(r, 'wall_s') or 0) * (num(r, 'runs') or 1) for r in this))} in all")
    print(f"\n  {'integrator':<12} {'scenes':>6} {'wall':>9} {'build':>9} {'render':>9} {'Mrays/s':>8}")
    for integrator in ["gpu", "wavefront", "path-tracer"]:
        rs = [r for r in ok if r["integrator"] == integrator]
        if not rs:
            continue
        render = sum(num(r, "render_s") or 0 for r in rs)
        rays = sum(num(r, "rays") or 0 for r in rs)
        print(f"  {integrator:<12} {len(rs):>6} {hours(sum(num(r, 'wall_s') or 0 for r in rs)):>9} "
              f"{hours(sum(num(r, 'build_s') or 0 for r in rs)):>9} {hours(render):>9} "
              f"{rays / render / 1e6 if render else 0:>8.2f}")
    print("\n  Slowest:")
    for r in sorted(ok, key=lambda r: -(num(r, "wall_s") or 0))[:args.top]:
        spread = f" ± {num(r, 'render_std_s'):.1f}s" if num(r, "render_std_s") else ""
        print(f"    {r['scene']:<28} {hours(num(r, 'wall_s') or 0):>8}  {r['integrator']}{spread}")
    for r in this:
        if r["status"] != "ok":
            print(f"  Failed: {r['scene']}: {r['note']}")
    peak = lambda r: num(r, "peak_footprint_mib") or num(r, "peak_rss_mib") or 0
    measured = [r for r in ok if peak(r)]
    if measured:
        ram = (num(measured[0], "ram_gib") or 0) * 1024
        print(f"\n  Most memory (peak footprint, or resident size; {ram / 1024:.0f} GiB here):")
        for r in sorted(measured, key=lambda r: -peak(r))[:args.top]:
            flag = "  over RAM" if ram and peak(r) > ram else ""
            print(f"    {r['scene']:<28} {peak(r) / 1024:>6.1f} GiB  {r['major_faults'] or '?':>9} faults{flag}")

    if not prev:
        print(f"\nNo earlier {kind} measurement on this machine to compare with.")
        return
    print(f"\nAgainst {prev_run} at {next(iter(prev.values()))['commit'][:9]}:")
    same, changed = [], []
    for r in ok:
        p = prev.get(r["scene"])
        if p is None or p["status"] != "ok":
            continue
        (same if p["scene_hash"] == r["scene_hash"] else changed).append((r, p))
    for key, label in [("trace_s", "render"), ("setup_s", "GPU setup"), ("build_s", "build"),
                       ("wall_s", "wall")]:
        a = sum(metric(p, key) or 0 for _, p in same)
        b = sum(metric(r, key) or 0 for r, _ in same)
        if a:
            print(f"  {label:<9} {hours(a):>8} -> {hours(b):>8} ({(b / a - 1) * 100:+.0f}%) over {len(same)} unchanged scenes")
    print("  (render: less the GPU's setup, which is counted apart)")
    min_seconds = args.min_seconds if args.min_seconds is not None else 0.5 if kind == "suite" else 5
    for key, what in [("trace_s", "Render time, less the GPU's setup,"), ("setup_s", "GPU setup")]:
        moves = []
        for r, p in same:
            a, b = metric(p, key), metric(r, key)
            if a and b and max(a, b) >= (min_seconds if key == "trace_s" else 0.1) \
                    and abs(b / a - 1) >= args.threshold:
                moves.append((b / a, r, a, b))
        if moves:
            print(f"\n  {what} changed by {args.threshold:.0%} or more:")
            for ratio, r, a, b in sorted(moves, key=lambda m: m[0]):
                print(f"    {r['scene']:<28} {hours(a):>8} -> {hours(b):>8}  x{ratio:.2f}")
    switched = [(r, p) for r, p in same + changed if r["integrator"] != p["integrator"]]
    if switched:
        print("\n  Rendered differently:")
        for r, p in switched:
            print(f"    {r['scene']:<28} {p['integrator']} -> {r['integrator']}")
    if changed:
        print(f"\n  Scene changed, not compared: {', '.join(r['scene'] for r, _ in changed)}")
    newly_failed = [r["scene"] for r in this if r["status"] != "ok" and prev.get(r["scene"], {}).get("status") == "ok"]
    if newly_failed:
        print(f"\n  Failed this time only: {', '.join(newly_failed)}")
    differ = [r for r in ok if (num(r, "diff_coarse") or 0) >= args.diff]
    if differ:
        print(f"\n  Pictures differing from the last by {args.diff} levels RMS in "
              f"{common.COARSE}-pixel blocks or more (brightness change in brackets):")
        for r in differ:
            print(f"    {r['scene']:<28} {r['diff_coarse']:>8}  ({r['diff_bias']})")
