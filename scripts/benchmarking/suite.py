"""The key scenes (demo/benchmarks/suite.json), each rendered several times, at commits.

With no commits named, the working tree is measured (built in place). Named commits, or
`--history N --every K` (master's first-parent history), are each checked out into a scratch
worktree (target/benchmark/worktree), built there with their own Cargo.lock into a target
directory of their own, and render the suite's scenes from *this* checkout: every commit
renders the same files, so old commits measure the same work as new ones (a scene an old
commit can't read is recorded as failed). A commit renders only the scenes this machine hasn't
measured its renderer on, failures included (`--force` renders them all again), so the history
can be backfilled a little at a time, a scene added to the suite reaches back alone, and a new
machine can catch up on old renderers.

Each scene is copied with its overrides (width, height, supersamples: top-level fields every
version of the format reads) into target/benchmark/suite/ and rendered from the repository's
root, where scenes' asset paths resolve, without options (old commits know few), its saved
render state removed first so that each render starts afresh.
"""
import functools
import json
import os
import shutil
import subprocess

from benchmarking import analysis, common, results

SUITE = os.path.join(common.BENCH, "suite.json")
WORKTREE = os.path.join(common.OUT, "worktree")
TARGET = os.path.join(common.OUT, "worktree-target")
SCENES = os.path.join(common.OUT, "suite")
IMAGES = os.path.join(common.OUT, "images")
OVERRIDES = ["width", "height", "supersamples"]


def load(path=SUITE, only=None):
    """The suite's entries: {name, scene, overrides}, and its default number of runs."""
    with open(path) as f:
        suite = json.load(f)
    entries = []
    for e in suite["scenes"]:
        name = e.get("name") or common.scene_name(e["scene"])
        if only and name not in only:
            continue
        entries.append({"name": name, "scene": e["scene"],
                        "overrides": {k: e[k] for k in OVERRIDES if k in e}})
    missing = set(only or []) - {e["name"] for e in entries}
    if missing:
        raise SystemExit(f"Not in the suite: {', '.join(sorted(missing))}")
    return entries, suite.get("runs", 3)


def scene_bytes(entry):
    """What is rendered for an entry: its file, or with overrides, the file's JSON with them."""
    with open(os.path.join(common.ROOT, entry["scene"]), "rb") as f:
        data = f.read()
    if not entry["overrides"]:
        return data
    if not entry["scene"].endswith(".json"):
        raise SystemExit(f"{entry['scene']}: only JSON scenes take overrides")
    doc = json.loads(data)
    doc.update(entry["overrides"])
    return (json.dumps(doc, indent=2) + "\n").encode()


def prepare(entry):
    """The entry's scene in target/benchmark/suite/, and its hash (the file's own hash when
    there are no overrides, so that it compares with `all` runs of the scene)."""
    import hashlib
    data = scene_bytes(entry)
    os.makedirs(SCENES, exist_ok=True)
    path = os.path.join(SCENES, entry["name"] + os.path.splitext(entry["scene"])[1])
    with open(path, "wb") as f:
        f.write(data)
    return path, hashlib.sha256(data).hexdigest()[:12]


def unmeasured(rows, machine, renderer, entries):
    """The entries (with their scene hashes) this machine hasn't measured that renderer on; a
    failure counts as measured, since it would fail again."""
    have = {r["scene_hash"] for r in rows if r["kind"] == "suite" and common.machine_key(r) == machine
            and r["dirty"] != "1" and analysis.renderer_key(r["commit"]) == renderer}
    return [(e, h) for e, h in entries if h not in have]


def worktree():
    if not os.path.exists(os.path.join(WORKTREE, ".git")):
        os.makedirs(common.OUT, exist_ok=True)
        subprocess.run(["git", "worktree", "add", "--detach", "--force", WORKTREE, "HEAD"],
                       cwd=common.ROOT, check=True, capture_output=True)
    return WORKTREE


def build_commit(sha, log, gpu=True):
    """Build a commit in the worktree; with the GPU where the commit has it, unless asked not to.
    The binary, or None."""
    src = worktree()
    common.git("checkout", "--detach", "--force", sha, cwd=src)
    common.git("clean", "-fdq", cwd=src)
    if not gpu:
        return os.path.join(TARGET, "release/rays") if common.build(log, gpu=False, cwd=src, target_dir=TARGET) else None
    if not common.build(log, gpu=True, cwd=src, target_dir=TARGET):
        if "does not have" not in common.read_text(log) and "feature" not in common.read_text(log):
            return None
        if not common.build(log, gpu=False, cwd=src, target_dir=TARGET):
            return None
    return os.path.join(TARGET, "release/rays")


def commits(args):
    """The commits to measure, oldest first; None for the working tree."""
    if not args.revs and not args.history:
        return None
    master = next((r for r in ("origin/master", "master")
                   if common.git("rev-parse", "--verify", "--quiet", r)), None)
    if args.history:
        if master is None:
            raise SystemExit("No master branch for --history")
        revs = common.git("rev-list", "--first-parent", master).split()[::args.every][:args.history]
    else:
        revs = args.revs
    shas = []
    for r in revs:
        sha = common.git("rev-parse", "--verify", "--quiet", r + "^{commit}")
        if not sha:
            raise SystemExit(f"No commit {r}")
        shas.append(sha)
    order = {}
    if master:
        order = {s: i for i, s in enumerate(common.git("rev-list", "--first-parent", "--topo-order",
                                                       "--reverse", master).split())}
    when = lambda s: int(common.git("show", "-s", "--format=%ct", s) or 0)
    return sorted(dict.fromkeys(shas), key=lambda s: (order.get(s, float("inf")), when(s)))


@functools.lru_cache(maxsize=None)
def commit_time(sha):
    """A commit's time (seconds since the epoch), or None if git doesn't know it."""
    out = common.git("log", "-1", "--format=%ct", sha)
    return int(out) if out.isdigit() else None


def previous_picture(folder, commit, dirty):
    """The kept picture of the latest commit before this one, so that commits measured in any
    order are each compared with their predecessor; a dirty tree's is its own commit's. None if
    there is none."""
    own = commit_time(commit)
    if own is None or not os.path.isdir(folder):
        return None
    best = None
    for f in os.listdir(folder):
        name = f.removesuffix(".png")
        if name.endswith("+dirty") or (name == commit[:9] and dirty != "1"):
            continue
        t = commit_time(name)
        if t is not None and (t < own or name == commit[:9]) and (best is None or t > best[0]):
            best = (t, f)
    return os.path.join(folder, best[1]) if best else None


def measure(binary, commit, dirty, entries, runs, timeout):
    """Render each entry `runs` times with the binary and record a row per scene."""
    run = common.now_utc()
    logs = os.path.join(common.OUT, "logs", run.replace(":", ""))
    os.makedirs(logs, exist_ok=True)
    os.makedirs(IMAGES, exist_ok=True)
    columns = common.machine_columns(run, commit, dirty)
    for entry in entries:
        path, scene_hash = prepare(entry)
        image = os.path.splitext(path)[0] + ".png"
        renders, attempt, warmed = [], 0, False
        while len(renders) < runs:
            i, attempt = attempt, attempt + 1
            for stale in [image, image + ".accum", path + ".accum"]:
                if os.path.exists(stale):
                    os.remove(stale)
            log = os.path.join(logs, f"{entry['name']}.{i}.log")
            timing = os.path.join(logs, f"{entry['name']}.{i}.time")
            status, wall = common.timed([binary, os.path.relpath(path, common.ROOT)], log, timing,
                                        timeout=timeout)
            figures = results.render_figures(log, timing, wall, status)
            if status == 0 and figures.get("integrator") == "gpu" and not warmed:
                # The first render on the GPU pays for compiling its pipelines; render again.
                warmed = True
                continue
            renders.append(figures)
            if status != 0:
                break
        row = {k: "" for k in results.FIELDS}
        row.update(columns)
        row.update(results.combine(renders))
        row.update({"kind": "suite", "scene": entry["name"], "scene_hash": scene_hash})
        row["gpu"] = renders[-1].get("gpu", "")
        if row["status"] == "ok" and os.path.exists(image):
            # Every commit's picture of the scene as rendered now (its hash: the file and its
            # overrides), to look at where the differences say something changed.
            folder = os.path.join(IMAGES, entry["name"], scene_hash)
            before = previous_picture(folder, commit, dirty)
            if before:
                with open(image, "rb") as a, open(before, "rb") as b:
                    row.update(common.image_diff(a.read(), b.read()))
            kept = os.path.join(folder, f"{commit[:9]}{'+dirty' if dirty == '1' else ''}.png")
            os.makedirs(folder, exist_ok=True)
            shutil.copy(image, kept)
        results.append(row)
        spread = f" ± {row['render_std_s']}" if row.get("render_std_s") else ""
        print(f"  {entry['name']:<20} {row['status']:<6} render {row.get('render_s') or '-':>8}{spread} s"
              f"  {row.get('integrator') or ''}", flush=True)
    return run


def suite(args):
    entries, default_runs = load(args.suite, args.scene or None)
    runs = args.runs or default_runs
    shas = commits(args)
    if shas is None:
        print("Building the working tree...", flush=True)
        if not common.build(os.path.join(common.OUT, "build.log"), gpu=not args.cpu):
            raise SystemExit(f"Build failed: see {common.relative(os.path.join(common.OUT, 'build.log'))}")
        head = common.git("rev-parse", "HEAD")
        print(f"{head[:9]} (working tree) x{runs}", flush=True)
        measure(common.RAYS, head, common.dirty_tree(), entries, runs, args.timeout)
        return
    rows = results.read()
    machine = common.machine_key(common.machine_columns("", "", ""))
    hashed = [(e, prepare(e)[1]) for e in entries]
    for sha in shas:
        subject = common.git("show", "-s", "--format=%cs %s", sha)
        todo = hashed if args.force else unmeasured(rows, machine, analysis.renderer_key(sha), hashed)
        if not todo:
            print(f"{sha[:9]} {subject[:70]}: measured", flush=True)
            continue
        missing = "" if len(todo) == len(hashed) else f" ({len(todo)} of {len(hashed)} scenes)"
        print(f"{sha[:9]} {subject[:70]}{missing}: building...", flush=True)
        log = os.path.join(common.OUT, "logs", f"build-{sha[:12]}.log")
        binary = build_commit(sha, log, gpu=not args.cpu)
        if binary is None:
            print(f"  build failed: see {common.relative(log)}", flush=True)
            continue
        measure(binary, sha, "0", [e for e, _ in todo], runs, args.timeout)
