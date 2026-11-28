#!/usr/bin/env python3
"""Statistics of scripts/render-all.sh's runs, kept so that re-runs can be compared.

render-all.sh calls `record` after each scene and `report` at the end. A row per scene per
run is appended to demo/benchmarks/render-all.csv (full-settings runs) or
target/render-all/previews.csv (runs with --samples), with:

  run, commit, dirty   the run's start (UTC), HEAD, and whether src/, shaders/ or Cargo
                       files differed from HEAD when it started
  cpu, threads, gpu    the machine; gpu is the adapter, when the GPU rendered the scene
  scene, scene_hash    the scene, and a hash of its file: times only compare between rows
                       of the same hash (files the scene names are not hashed)
  status               ok or failed (note: the log's last line)
  wall_s               the whole process; build_s, render_s the renderer's own figures
  integrator           gpu, wavefront or path-tracer; note gives why the GPU was refused
  width, height, samples, rays, mrays_per_s, peak_build_mib, primitives
  peak_rss_mib, peak_footprint_mib, major_faults, cpu_s, ram_gib
                       the whole process's peak resident memory, and on macOS its peak
                       footprint (with compressed and swapped pages), page faults that read
                       from disk (swapping, mostly), user and system CPU seconds, and the
                       machine's memory: from /usr/bin/time, in <scene>.time beside the log
  diff_mean, diff_rmse the new image against HEAD's, in 8-bit levels (needs Pillow and
                       numpy; blank otherwise). Sampling noise alone gives a few levels

  # A run in progress, or one made before render-all.sh recorded: import its logs
  scripts/render-all-stats.py import
  machine, model, os, rustc, power
                       the machine's name (RAYS_BENCH_MACHINE; blank: it is known by its CPU),
                       its hardware model, operating system, compiler and power source (ac or
                       battery, which may throttle a laptop)

  # A run in progress, or one made before render-all.sh recorded: import its logs
  scripts/render-all-stats.py import
  # Compare the latest run with the previous one on this machine
  scripts/render-all-stats.py report
  # How fast each machine is against the reference, from the scenes both rendered alike
  scripts/render-all-stats.py machines
  # Every scene's time by commit on one chart (target/render-all/history.png; needs matplotlib)
  uv run --with matplotlib scripts/render-all-stats.py plot [--normalise] [scene...]

Machines are compared through work both measured: the same scene file rendered by the same
renderer (the trees of src/, shaders/, Cargo.toml and build.rs, so commits changing only
scripts or statistics count as one) with the same integrator. The median ratio is the
machines' factor, separately for the GPU and the CPU; machines that never measured the same
work are linked through others. To link a new machine, run it at a commit another machine
has run (`git checkout <commit>`; a dirty tree compares with nothing).
"""
import argparse
import csv
import datetime
import hashlib
import io
import os
import platform
import re
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "target/render-all")
FULL_CSV = os.path.join(ROOT, "demo/benchmarks/render-all.csv")
PREVIEW_CSV = os.path.join(OUT, "previews.csv")
FIELDS = [
    "run", "commit", "dirty", "cpu", "threads", "gpu", "preview_samples", "scene", "scene_hash",
    "status", "wall_s", "build_s", "render_s", "integrator", "width", "height", "samples",
    "rays", "mrays_per_s", "peak_build_mib", "peak_rss_mib", "peak_footprint_mib", "major_faults",
    "cpu_s", "ram_gib", "primitives", "diff_mean", "diff_rmse", "note",
    "machine", "model", "os", "rustc", "power",
]
ANSI = re.compile(r"\x1b\[[0-9;]*m")


def git(*args):
    return subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True).stdout.strip()


def cpu_name():
    try:
        with open("/proc/cpuinfo") as f:
            for line in f:
                if line.startswith("model name"):
                    return line.split(":", 1)[1].strip()
    except OSError:
        pass
    if sys.platform == "darwin":
        name = subprocess.run(["sysctl", "-n", "machdep.cpu.brand_string"],
                              capture_output=True, text=True).stdout.strip()
        if name:
            return name
    return platform.processor() or platform.machine()


def duration(text):
    """Rust's Debug format for a Duration: 1.5s, 759.29ms, 12.3µs."""
    m = re.match(r"([0-9.]+)\s*(s|ms|µs|us|ns)$", text.strip())
    if not m:
        return None
    return float(m.group(1)) * {"s": 1, "ms": 1e-3, "µs": 1e-6, "us": 1e-6, "ns": 1e-9}[m.group(2)]


def parse_log(path):
    """What a render's log says: its size, samples, rays, times and integrator."""
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            text = f.read()
    except OSError:
        return {}
    # The terminal preview is coloured blocks; progress bars rewrite lines with \r.
    lines = [ANSI.sub("", l).strip() for l in re.split(r"[\r\n]", text)]
    lines = [l for l in lines if l and "█" not in l]
    row = {}
    gpu_refused = wavefront_refused = None
    for l in lines:
        if m := re.match(r"- Output: (\d+)x(\d+) @ (?:\d+ to )?(\d+) samples", l):
            row["width"], row["height"], row["samples"] = m.groups()
        elif m := re.match(r"- Scene Objects: \d+, Primitives: (\d+)", l):
            row["primitives"] = m.group(1)
        elif m := re.match(r"- Built in ([0-9.]+) s(?:, peak memory (\d+) MiB)?", l):
            row["build_s"] = m.group(1)
            row["peak_build_mib"] = m.group(2) or ""
        elif m := re.match(r"- Integrator: (.+)", l):
            row["integrator"] = ("gpu" if "GPU" in m.group(1) else "wavefront"
                                 if "wavefront" in m.group(1) else "path-tracer")
        elif m := re.match(r"- GPU: (.+)", l):
            row["gpu"] = m.group(1)
        elif m := re.match(r"- The GPU can't render this scene \((.*)\); rendering with", l):
            gpu_refused = m.group(1)
        elif m := re.match(r"- The wavefront integrator (?:can't render this scene \((.*)\)|doesn't sample adaptively); rendering with the path tracer", l):
            wavefront_refused = m.group(1) or "adaptive sampling"
        elif m := re.match(r"\| Rays Cast: (\d+)", l):
            row["rays"] = m.group(1)
        elif m := re.match(r"\| Elapsed Time: (.+)", l):
            seconds = duration(m.group(1))
            row["render_s"] = "" if seconds is None else f"{seconds:.3f}"
        elif m := re.match(r"\| Rays per sec: ([0-9.]+)", l):
            row["mrays_per_s"] = f"{float(m.group(1)) / 1e6:.3f}"
    if "integrator" in row:
        pass
    elif "gpu" in row:
        # Logs before rays named its integrator.
        row["integrator"] = "gpu"
    elif any(l.startswith("- Wavefront integrator: ") for l in lines) and wavefront_refused is None:
        row["integrator"] = "wavefront"
    elif "render_s" in row:
        row["integrator"] = "path-tracer"
    row["note"] = "; ".join(r for r in [gpu_refused, wavefront_refused] if r)
    row["last_line"] = lines[-1] if lines else ""
    return row


def parse_time(path):
    """What /usr/bin/time says of the render: `-l` on macOS, `-v` on Linux."""
    try:
        with open(path) as f:
            text = f.read()
    except OSError:
        return {}
    row = {}
    mib = lambda n, scale: f"{int(n) * scale / 2**20:.0f}"
    if m := re.search(r"(\d+)\s+maximum resident set size", text):
        row["peak_rss_mib"] = mib(m.group(1), 1)
    if m := re.search(r"(\d+)\s+peak memory footprint", text):
        row["peak_footprint_mib"] = mib(m.group(1), 1)
    if m := re.search(r"(\d+)\s+page faults", text):
        row["major_faults"] = m.group(1)
    if m := re.search(r"([0-9.]+) real\s+([0-9.]+) user\s+([0-9.]+) sys", text):
        row["cpu_s"] = f"{float(m.group(2)) + float(m.group(3)):.1f}"
    if m := re.search(r"Maximum resident set size \(kbytes\): (\d+)", text):
        row["peak_rss_mib"] = mib(m.group(1), 1024)
    if m := re.search(r"Major \(requiring I/O\) page faults: (\d+)", text):
        row["major_faults"] = m.group(1)
    user = re.search(r"User time \(seconds\): ([0-9.]+)", text)
    system = re.search(r"System time \(seconds\): ([0-9.]+)", text)
    if user and system:
        row["cpu_s"] = f"{float(user.group(1)) + float(system.group(1)):.1f}"
    return row


def machine_model():
    """The hardware's model name (MacBookPro18,3; a Linux board's product name)."""
    if sys.platform == "darwin":
        return subprocess.run(["sysctl", "-n", "hw.model"], capture_output=True, text=True).stdout.strip()
    try:
        with open("/sys/devices/virtual/dmi/id/product_name") as f:
            return f.read().strip()
    except OSError:
        return ""


def power_source():
    """ac or battery: a laptop on battery may run slower."""
    if sys.platform == "darwin":
        out = subprocess.run(["pmset", "-g", "batt"], capture_output=True, text=True).stdout
        return "battery" if "Battery Power" in out else "ac" if "AC Power" in out else ""
    supplies = "/sys/class/power_supply"
    try:
        for name in os.listdir(supplies):
            path = os.path.join(supplies, name, "online")
            if os.path.exists(path):
                with open(path) as f:
                    return "ac" if f.read().strip() == "1" else "battery"
    except OSError:
        pass
    return ""


def rustc_version():
    try:
        return subprocess.run(["rustc", "-V"], cwd=ROOT, capture_output=True, text=True).stdout.split(" (")[0]
    except OSError:
        return ""


def ram_gib():
    try:
        if sys.platform == "darwin":
            out = subprocess.run(["sysctl", "-n", "hw.memsize"], capture_output=True, text=True).stdout
            return f"{int(out) / 2**30:.0f}"
        return f"{os.sysconf('SC_PAGE_SIZE') * os.sysconf('SC_PHYS_PAGES') / 2**30:.0f}"
    except (ValueError, OSError):
        return ""


def png_pixels(data):
    from PIL import Image
    import numpy as np
    return np.asarray(Image.open(io.BytesIO(data)).convert("RGB"), dtype=np.float64)


def image_diff(image):
    """Mean and RMS difference, in 8-bit levels, from HEAD's copy of the image."""
    rel = os.path.relpath(os.path.abspath(image), ROOT)
    old = subprocess.run(["git", "show", f"HEAD:{rel}"], cwd=ROOT, capture_output=True).stdout
    if not old or not os.path.exists(image):
        return "", ""
    try:
        import numpy as np
        with open(image, "rb") as f:
            a, b = png_pixels(f.read()), png_pixels(old)
    except ImportError:
        return "", ""
    if a.shape != b.shape:
        return "size", "size"
    d = a - b
    return f"{np.abs(d).mean():.3f}", f"{np.sqrt((d * d).mean()):.3f}"


def scene_hash(scene):
    with open(scene, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()[:12]


def read_rows(path):
    if not os.path.exists(path):
        return []
    with open(path, newline="") as f:
        return list(csv.DictReader(f))


def append_row(path, row):
    new = not os.path.exists(path)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    if not new:
        with open(path, newline="") as f:
            header = next(csv.reader(f), [])
        if header != FIELDS:
            # Columns were added: rewrite the earlier rows with them, blank.
            rows = read_rows(path)
            with open(path + ".tmp", "w", newline="") as f:
                w = csv.DictWriter(f, fieldnames=FIELDS, extrasaction="ignore")
                w.writeheader()
                w.writerows(rows)
            os.replace(path + ".tmp", path)
    with open(path, "a", newline="") as f:
        w = csv.DictWriter(f, fieldnames=FIELDS, extrasaction="ignore")
        if new:
            w.writeheader()
        w.writerow(row)


def make_row(run, commit, dirty, scene, status, wall, preview, log, image):
    parsed = parse_log(log)
    row = {k: "" for k in FIELDS}
    row.update(parsed)
    row.update(parse_time(os.path.splitext(log)[0] + ".time"))
    row["ram_gib"] = ram_gib()
    row.update({
        "run": run, "commit": commit, "dirty": dirty, "cpu": cpu_name(),
        "threads": os.cpu_count(), "preview_samples": preview or "",
        "scene": os.path.splitext(os.path.basename(scene))[0], "scene_hash": scene_hash(scene),
        "status": status, "wall_s": wall,
        # RAYS_BENCH_MACHINE names the machine; otherwise it is known by its CPU.
        "machine": os.environ.get("RAYS_BENCH_MACHINE", ""), "model": machine_model(),
        "os": platform.platform(terse=True), "rustc": rustc_version(), "power": power_source(),
    })
    if status != "ok":
        row["note"] = parsed.get("last_line", "")
    elif not preview:
        row["diff_mean"], row["diff_rmse"] = image_diff(image)
    return row


def record(args):
    row = make_row(args.run, args.commit or git("rev-parse", "HEAD"), args.dirty, args.scene,
                   args.status, args.wall, args.preview, args.log, args.image)
    append_row(PREVIEW_CSV if args.preview else FULL_CSV, row)


def find_scene(name):
    for f in [f"demo/scenes/{name}.json", f"demo/scenes/{name}.nff", f"demo/{name}.json"]:
        if os.path.exists(os.path.join(ROOT, f)):
            return os.path.join(ROOT, f)
    return None


def import_run(args):
    """The latest run in summary.txt, from its logs (which later runs overwrite)."""
    with open(os.path.join(OUT, "summary.txt")) as f:
        lines = f.read().splitlines()
    start = max(i for i, l in enumerate(lines) if l.startswith("# "))
    m = re.match(r"# (\d{4}-\d\d-\d\d \d\d:\d\d) (\S+)\s*(?:\((\d+) spp preview\))?", lines[start])
    when, short, preview = m.groups()
    run = datetime.datetime.strptime(when, "%Y-%m-%d %H:%M").astimezone(
        datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    commit = git("rev-parse", short) or short
    path = PREVIEW_CSV if preview else FULL_CSV
    have = {(r["run"], r["scene"]) for r in read_rows(path)}
    count = 0
    for l in lines[start + 1:]:
        name, status, wall = l.split()[:3]
        scene = find_scene(name)
        if scene is None or (run, name) in have:
            continue
        image = os.path.join(OUT, f"{name}.png") if preview else os.path.splitext(scene)[0] + ".png"
        row = make_row(run, commit, "", scene, "ok" if status == "ok" else "failed",
                       wall.rstrip("s"), preview, os.path.join(OUT, f"{name}.log"), image)
        append_row(path, row)
        count += 1
    print(f"Imported {count} scenes of the run of {when} into {os.path.relpath(path, ROOT)}")


def num(row, key):
    try:
        return float(row[key])
    except (KeyError, ValueError):
        return None


def hours(s):
    return f"{int(s // 3600)}h {int(s % 3600 // 60):02d}m" if s >= 3600 else f"{s:.0f}s" if s < 120 else f"{s / 60:.0f}m"


def report(args):
    path = PREVIEW_CSV if args.preview else FULL_CSV
    rows = read_rows(path)
    if not rows:
        print(f"No runs recorded in {os.path.relpath(path, ROOT)}")
        return
    run = args.run or rows[-1]["run"]
    this = [r for r in rows if r["run"] == run]
    if not this:
        print(f"No run {run} in {os.path.relpath(path, ROOT)}")
        return
    cpu = machine_key(this[0])
    # The previous run on this machine at the same settings.
    earlier = sorted({r["run"] for r in rows if r["run"] < run and machine_key(r) == cpu
                      and r["preview_samples"] == this[0]["preview_samples"]})
    prev_run = args.against or (earlier[-1] if earlier else None)
    prev = {r["scene"]: r for r in rows if r["run"] == prev_run}

    ok = [r for r in this if r["status"] == "ok"]
    print(f"Run {run} at {this[0]['commit'][:9]}{' (dirty)' if this[0]['dirty'] == '1' else ''} on {cpu}: "
          f"{len(ok)} of {len(this)} scenes rendered, {hours(sum(num(r, 'wall_s') or 0 for r in this))} in all")
    print(f"\n  {'integrator':<12} {'scenes':>6} {'wall':>9} {'build':>9} {'render':>9} {'Mrays/s':>8}")
    for kind in ["gpu", "wavefront", "path-tracer"]:
        rs = [r for r in ok if r["integrator"] == kind]
        if not rs:
            continue
        render = sum(num(r, "render_s") or 0 for r in rs)
        rays = sum(num(r, "rays") or 0 for r in rs)
        print(f"  {kind:<12} {len(rs):>6} {hours(sum(num(r, 'wall_s') or 0 for r in rs)):>9} "
              f"{hours(sum(num(r, 'build_s') or 0 for r in rs)):>9} {hours(render):>9} "
              f"{rays / render / 1e6 if render else 0:>8.2f}")
    print("\n  Slowest:")
    for r in sorted(ok, key=lambda r: -(num(r, "wall_s") or 0))[:args.top]:
        print(f"    {r['scene']:<28} {hours(num(r, 'wall_s') or 0):>8}  {r['integrator']}")
    for r in this:
        if r["status"] != "ok":
            print(f"  Failed: {r['scene']}: {r['note']}")
    peak = lambda r: num(r, "peak_footprint_mib") or num(r, "peak_rss_mib") or 0
    measured = [r for r in ok if peak(r)]
    if measured:
        ram = (num(measured[0], "ram_gib") or 0) * 1024
        print(f"\n  Most memory (peak footprint, or resident size; {ram / 1024:.0f} GiB here):")
        for r in sorted(measured, key=lambda r: -peak(r))[:args.top]:
            cpu = num(r, "cpu_s")
            render = (num(r, "wall_s") or 0)
            busy = f"{cpu / render:.1f} cores busy" if cpu and render else ""
            flag = "  over RAM" if ram and peak(r) > ram else ""
            print(f"    {r['scene']:<28} {peak(r) / 1024:>6.1f} GiB  {r['major_faults'] or '?':>9} faults  {busy}{flag}")

    if not prev:
        print("\nNo earlier run on this machine at these settings to compare with.")
        return
    print(f"\nAgainst the run of {prev_run} at {next(iter(prev.values()))['commit'][:9]}:")
    same, changed = [], []
    for r in ok:
        p = prev.get(r["scene"])
        if p is None or p["status"] != "ok":
            continue
        (same if p["scene_hash"] == r["scene_hash"] else changed).append((r, p))
    for key, label in [("render_s", "render"), ("build_s", "build"), ("wall_s", "wall")]:
        a = sum(num(p, key) or 0 for _, p in same)
        b = sum(num(r, key) or 0 for r, _ in same)
        if a:
            print(f"  {label:<7} {hours(a):>8} -> {hours(b):>8} ({(b / a - 1) * 100:+.0f}%) over {len(same)} unchanged scenes")
    moves = []
    for r, p in same:
        a, b = num(p, "render_s"), num(r, "render_s")
        if a and b and max(a, b) >= args.min_seconds and abs(b / a - 1) >= args.threshold:
            moves.append((b / a, r, a, b))
    if moves:
        print(f"\n  Render time changed by {args.threshold:.0%} or more:")
        for ratio, r, a, b in sorted(moves, key=lambda m: m[0]):
            print(f"    {r['scene']:<28} {hours(a):>8} -> {hours(b):>8}  x{ratio:.2f}")
    switched = [(r, p) for r, p in same + changed if r["integrator"] != p["integrator"]]
    if switched:
        print("\n  Rendered differently:")
        for r, p in switched:
            print(f"    {r['scene']:<28} {p['integrator']} -> {r['integrator']}")
    if changed:
        print(f"\n  Scene file changed, not compared: {', '.join(r['scene'] for r, _ in changed)}")
    grew = []
    for r, p in same:
        a, b = peak(p), peak(r)
        if a and b and max(a, b) >= 256 and abs(b / a - 1) >= args.threshold * 2:
            grew.append((b / a, r, a, b))
    if grew:
        print(f"\n  Peak memory changed by {args.threshold * 2:.0%} or more:")
        for ratio, r, a, b in sorted(grew, key=lambda m: m[0]):
            print(f"    {r['scene']:<28} {a:>6.0f} -> {b:>6.0f} MiB  x{ratio:.2f}")
    newly_failed = [r["scene"] for r in this if r["status"] != "ok" and prev.get(r["scene"], {}).get("status") == "ok"]
    if newly_failed:
        print(f"\n  Failed this time only: {', '.join(newly_failed)}")
    differ = [r for r in ok if (num(r, "diff_rmse") or 0) >= args.diff]
    if differ:
        print(f"\n  Pictures differing from HEAD's by {args.diff} levels RMS or more:")
        for r in differ:
            print(f"    {r['scene']:<28} {r['diff_rmse']}")


# Comparing machines and commits.
#
# A machine is known by the `machine` column (RAYS_BENCH_MACHINE), or by its CPU. Two rows
# measure the same work when they render the same scene file (scene_hash) with the same
# renderer: the trees of src/, shaders/, Cargo.toml and build.rs at the row's commit, so
# commits that change only scripts, scenes' images or statistics count as one. A dirty row
# is a renderer of its own. Rows that measure the same work on two machines give the ratio
# of their speeds; the median over many scenes is the machines' factor, kept apart for the
# GPU and the CPU, which differ between machines by different amounts.

def machine_key(row):
    return row.get("machine") or row["cpu"]


def device(row):
    return "gpu" if row["integrator"] == "gpu" else "cpu"


RENDERER_PATHS = ["src", "shaders", "Cargo.toml", "build.rs"]


def renderer_keys(commits):
    """Each commit's renderer: a hash of the trees it builds from; the commit if unknown."""
    keys = {}
    for c in commits:
        out = subprocess.run(["git", "ls-tree", c, "--", *RENDERER_PATHS], cwd=ROOT,
                             capture_output=True, text=True)
        keys[c] = hashlib.sha256(out.stdout.encode()).hexdigest()[:12] if out.returncode == 0 and out.stdout else c[:12]
    return keys


def commit_dates(commits):
    dates = {}
    for c in commits:
        dates[c] = git("log", "-1", "--format=%cI", c) or ""
    return dates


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


def timings(rows, keys, metric, min_seconds):
    """{work: {machine: median metric}} over the rows that rendered."""
    out = {}
    for r in rows:
        v = num(r, metric)
        if r["status"] != "ok" or v is None or v < min_seconds:
            continue
        out.setdefault(work(r, keys), {}).setdefault(machine_key(r), []).append(v)
    return {w: {m: median(vs) for m, vs in ms.items()} for w, ms in out.items()}


def machine_factors(rows, keys, metric="render_s", reference=None, min_seconds=1.0):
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
        runs = {m: len({r["run"] for r in rows if machine_key(r) == m}) for m in machines}
        reference = max(machines, key=lambda m: (runs[m], m))
    times = timings(rows, keys, metric, min_seconds)
    ratios = {}
    for w, ms in times.items():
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


def run_index(rows, keys, metric="render_s", min_seconds=1.0):
    """Each machine's runs as an index of speed: 1 at its first run, then chained.

    From one run to the next on a machine, the geometric mean ratio of the times of the
    scenes both rendered from the same file with the same integrator. Returns
    {machine: [(run, index, scenes compared)]}, oldest first.
    """
    import math
    out = {}
    for m in sorted({machine_key(r) for r in rows}):
        by_run = {}
        for r in rows:
            v = num(r, metric)
            if machine_key(r) == m and r["status"] == "ok" and v is not None and v >= min_seconds:
                by_run.setdefault(r["run"], {})[(r["scene"], r["scene_hash"], r["integrator"])] = v
        series, index, prev = [], 1.0, None
        for run in sorted(by_run):
            n = 0
            if prev is not None:
                shared = by_run[run].keys() & by_run[prev].keys()
                n = len(shared)
                if n:
                    index *= math.exp(sum(math.log(by_run[run][k] / by_run[prev][k]) for k in shared) / n)
            series.append((run, index, n))
            prev = run
        out[m] = series
    return out


def machines(args):
    path = PREVIEW_CSV if args.preview else FULL_CSV
    rows = read_rows(path)
    keys = renderer_keys({r["commit"] for r in rows})
    factors, ref = machine_factors(rows, keys, args.metric, args.reference, args.min_seconds)
    print(f"Machines in {os.path.relpath(path, ROOT)}, against {ref} ({args.metric}; "
          f"a factor above 1: slower than it):")
    for m in sorted({machine_key(r) for r in rows}):
        mine = [r for r in rows if machine_key(r) == m]
        first = mine[0]
        print(f"\n  {m}: {len({r['run'] for r in mine})} runs, {first['threads']} threads"
              f"{', ' + first['ram_gib'] + ' GiB' if first['ram_gib'] else ''}"
              f"{', GPU ' + next((r['gpu'] for r in mine if r['gpu']), '') if any(r['gpu'] for r in mine) else ''}")
        for dev in ["cpu", "gpu"]:
            f = factors.get((m, dev))
            if f is None:
                print(f"    {dev}: no work in common with {ref}")
            elif f[1] is None:
                print(f"    {dev}: the reference")
            else:
                print(f"    {dev}: x{1 / f[0]:.2f} the time, over {f[1]} scenes{' via ' + f[2] if f[2] else ''}")



LINESTYLES = ["-", "--", ":", "-."]
MARKERS = ["o", "s", "^", "D", "v", "P"]


def plot(args):
    """Every scene's time by the renderer's version on one chart: a colour a scene, a marker
    and line style a machine. Lines join versions of the same scene file."""
    try:
        import matplotlib
        matplotlib.use("Agg")
        import matplotlib.pyplot as plt
        from matplotlib.lines import Line2D
    except ImportError:
        sys.exit("plot needs matplotlib: uv run --with matplotlib scripts/render-all-stats.py plot")
    path = PREVIEW_CSV if args.preview else FULL_CSV
    rows = [r for r in read_rows(path) if not args.scene or r["scene"] in args.scene]
    if not rows:
        sys.exit(f"No rows in {os.path.relpath(path, ROOT)}")
    commits = {r["commit"] for r in rows}
    keys, dates = renderer_keys(commits), commit_dates(commits)
    # The renderer's versions in order of their first commit, labelled by it.
    labels = {}
    for r in sorted(rows, key=lambda r: (dates.get(r["commit"], ""), r["run"])):
        labels.setdefault(renderer(r, keys), r["commit"][:7] + ("*" if r["dirty"] == "1" else ""))
    xi = {v: i for i, v in enumerate(labels)}
    machines_ = sorted({machine_key(r) for r in rows},
                       key=lambda m: min(r["run"] for r in rows if machine_key(r) == m))
    factors, ref = machine_factors(rows, keys, args.metric, args.reference, args.min_seconds)
    scenes = sorted({r["scene"] for r in rows})
    palette = [*plt.get_cmap("tab20").colors, *plt.get_cmap("tab20b").colors, *plt.get_cmap("tab20c").colors]
    colour = {s: palette[i % len(palette)] for i, s in enumerate(scenes)}

    def value(r):
        v = num(r, args.metric)
        if r["status"] != "ok" or v is None or v <= 0:
            return None
        if args.normalise:
            f = factors.get((machine_key(r), device(r)))
            return None if f is None else v * f[0]
        return v

    fig, ax = plt.subplots(figsize=(max(10, 1.2 * len(labels) + 6), 10))
    for m_i, m in enumerate(machines_):
        style, mark = LINESTYLES[m_i % len(LINESTYLES)], MARKERS[m_i % len(MARKERS)]
        for scene in scenes:
            pts = [(xi[renderer(r, keys)], value(r), r["scene_hash"]) for r in rows
                   if r["scene"] == scene and machine_key(r) == m]
            pts = sorted((p for p in pts if p[1] is not None), key=lambda p: p[0])
            # A changed scene file starts a new line.
            segment = []
            for p in pts + [None]:
                if segment and (p is None or p[2] != segment[-1][2]):
                    ax.plot([q[0] for q in segment], [q[1] for q in segment], linestyle=style,
                            marker=mark, color=colour[scene], linewidth=1.2, markersize=5)
                    segment = []
                if p is not None:
                    segment.append(p)
    ax.set_yscale("log")
    ax.set_xticks(range(len(labels)), list(labels.values()), rotation=45, ha="right")
    ax.set_xlim(-0.5, len(labels) - 0.5)
    ax.set_xlabel("renderer version (first commit; commits changing only scripts or statistics share one; * dirty)")
    what = {"render_s": "render time", "wall_s": "wall time", "build_s": "build time"}[args.metric]
    ax.set_ylabel(f"{what}, s" + (f" (on {ref}'s scale)" if args.normalise else ""))
    ax.grid(True, which="major", alpha=0.3)
    ax.set_title(f"render-all: {what} by commit, {len(scenes)} scenes on {len(machines_)} machines")
    machine_legend = ax.legend(
        [Line2D([], [], color="black", linestyle=LINESTYLES[i % len(LINESTYLES)], marker=MARKERS[i % len(MARKERS)])
         for i in range(len(machines_))],
        [m + (" (reference)" if args.normalise and m == ref else "") for m in machines_],
        loc="upper left", title="machine")
    ax.add_artist(machine_legend)
    ax.legend([Line2D([], [], color=colour[s], linewidth=3) for s in scenes], scenes,
              loc="upper left", bbox_to_anchor=(1.01, 1), fontsize=7, title="scene",
              ncol=max(1, (len(scenes) + 44) // 45), frameon=False)
    fig.tight_layout()
    target = args.output or os.path.join(OUT, "history.png")
    os.makedirs(os.path.dirname(os.path.abspath(target)), exist_ok=True)
    fig.savefig(target, dpi=130, bbox_inches="tight")
    print(f"Wrote {os.path.relpath(target, ROOT) if os.path.abspath(target).startswith(ROOT) else target}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="command", required=True)
    r = sub.add_parser("record", help="append one scene's row (called by render-all.sh)")
    r.add_argument("--run", required=True)
    r.add_argument("--commit", default="")
    r.add_argument("--dirty", default="")
    r.add_argument("--scene", required=True)
    r.add_argument("--status", required=True)
    r.add_argument("--wall", required=True)
    r.add_argument("--preview", default="", help="the run's --samples, for a preview")
    r.add_argument("--log", required=True)
    r.add_argument("--image", required=True)
    i = sub.add_parser("import", help="import the latest run in summary.txt from its logs")
    p = sub.add_parser("report", help="summarise a run and compare it with the previous one")
    p.add_argument("--run", help="the run to report (default: the latest)")
    p.add_argument("--against", help="the run to compare with (default: the previous one on this machine)")
    p.add_argument("--preview", action="store_true", help="report preview runs")
    p.add_argument("--top", type=int, default=10, help="how many of the slowest scenes to list")
    p.add_argument("--threshold", type=float, default=0.1, help="the change in render time worth listing")
    p.add_argument("--min-seconds", type=float, default=30, help="ignore scenes quicker than this")
    p.add_argument("--diff", type=float, default=8, help="RMS difference in levels worth listing")
    for name, help_ in [("machines", "list the machines and how fast each is against the reference"),
                        ("plot", "chart every scene's time by commit, a colour a scene, a marker a machine")]:
        q = sub.add_parser(name, help=help_)
        q.add_argument("--preview", action="store_true", help="preview runs")
        q.add_argument("--metric", default="render_s", choices=["render_s", "wall_s", "build_s"])
        q.add_argument("--reference", help="the machine others are scaled to (default: the one with most runs)")
        q.add_argument("--min-seconds", type=float, default=1.0,
                       help="times shorter than this don't count towards factors (timer noise)")
        if name == "plot":
            q.add_argument("-o", "--output", help="the image to write, .png, .svg or .pdf "
                                                    "(default: target/render-all/history.png)")
            q.add_argument("--normalise", action="store_true",
                           help="scale each machine's times onto the reference's by its factor")
            q.add_argument("scene", nargs="*", help="only these scenes")
    args = ap.parse_args()
    {"record": record, "import": import_run, "report": report, "machines": machines,
     "plot": plot}[args.command](args)


if __name__ == "__main__":
    main()
