"""Every demo scene at its full settings, one after another (was scripts/render-all.sh).

Each image is written beside its scene file (demo/scenes/<name>.png), refreshing the demo
images; `--samples N` makes a quick preview in target/benchmark/all/ instead, leaving them
alone. Each scene is also a row of results.csv (kind `all`; previews to
target/benchmark/previews.csv), its log and /usr/bin/time's report kept in
demo/benchmarks/logs/<run>/. A failed scene is reported and the run carries on. Renders start
afresh unless `--resume` (a saved render state is keyed by the scene file, not the renderer).
The run ends with a report against the previous `all` run on this machine.

It takes hours: run it in the background, eg.
  nohup scripts/benchmark.py all > target/benchmark/all.out 2>&1 &
"""
import argparse
import glob
import os
import subprocess

from benchmarking import analysis, common, results

OUT = os.path.join(common.OUT, "all")


def scenes(names):
    if names:
        found = []
        for name in names:
            path = common.find_scene(name)
            if path is None:
                raise SystemExit(f"No scene called {name}")
            found.append(path)
        return found
    paths = []
    for pattern in ["demo/*.json", "demo/scenes/*.json", "demo/scenes/*.nff"]:
        paths += sorted(glob.glob(os.path.join(common.ROOT, pattern)))
    return paths


def head_image(image):
    rel = os.path.relpath(os.path.abspath(image), common.ROOT)
    return subprocess.run(["git", "show", f"HEAD:{rel}"], cwd=common.ROOT, capture_output=True).stdout


def run_all(args):
    paths = scenes(args.scene)
    if args.list:
        print("\n".join(common.relative(p) for p in paths))
        return
    if args.samples and args.commit:
        raise SystemExit("--commit renders at full settings; it can't be used with --samples")
    os.makedirs(OUT, exist_ok=True)
    run, head, dirty = common.now_utc(), common.git("rev-parse", "HEAD"), common.dirty_tree()
    logs = os.path.join(OUT if args.samples else results.LOGS, run.replace(":", ""))
    os.makedirs(logs, exist_ok=True)
    print("Building...", flush=True)
    if not common.build(os.path.join(OUT, "build.log"), gpu=not args.cpu):
        raise SystemExit(f"Build failed: see {common.relative(os.path.join(OUT, 'build.log'))}")
    columns = common.machine_columns(run, head, dirty)
    failed = 0
    for i, scene in enumerate(paths, 1):
        name = common.scene_name(scene)
        image = os.path.splitext(scene)[0] + ".png"
        if args.missing and os.path.exists(image):
            print(f"[{i}/{len(paths)}] {name}: has an image, skipped", flush=True)
            continue
        options = [] if args.resume else ["--fresh"]
        if args.samples:
            image = os.path.join(OUT, name + ".png")
            options += ["--samples", str(args.samples), "-o", image]
        print(f"[{i}/{len(paths)}] {common.now_utc()[11:19]} {name}...", flush=True)
        renders = []
        for k in range(args.runs):
            suffix = f".{k}" if args.runs > 1 else ""
            log, timing = (os.path.join(logs, f"{name}{suffix}.{ext}") for ext in ["log", "time"])
            status, wall = common.timed([common.RAYS, os.path.relpath(scene, common.ROOT), *options],
                                        log, timing)
            renders.append(results.render_figures(log, timing, wall, status))
            if status != 0:
                break
            # Repeats start afresh, or they would only add samples.
            options = [o for o in options if o != "--fresh"] + ["--fresh"]
        row = {k: "" for k in results.FIELDS}
        row.update(columns)
        row.update(results.combine(renders))
        row.update({"kind": "all", "scene": name, "scene_hash": common.file_hash(scene),
                    "preview_samples": args.samples or "", "gpu": renders[-1].get("gpu", "")})
        if row["status"] == "ok":
            print(f"    done in {common.num(row, 'wall_s'):.0f}s on the {row['integrator']} -> "
                  f"{common.relative(image)}", flush=True)
            if not args.samples and os.path.exists(image):
                old = head_image(image)
                if old:
                    with open(image, "rb") as f:
                        row["diff_mean"], row["diff_rmse"] = common.image_diff(f.read(), old)
            if args.commit:
                subprocess.run(["git", "commit", "-q", "-m", f"Render the {name} scene", "--", image],
                               cwd=common.ROOT)
        else:
            failed += 1
            print(f"    FAILED: {row['note']}", flush=True)
        results.append(row, preview=bool(args.samples))
    print(f"Finished: {failed} failed.\n", flush=True)

    analysis.report(argparse.Namespace(preview=bool(args.samples), kind="all", run=run, against=None,
                                       top=10, threshold=0.1, min_seconds=30, diff=8))
    if args.commit:
        subprocess.run(["git", "add", "-f", results.CSV, logs], cwd=common.ROOT)
        subprocess.run(["git", "commit", "-q", "-m", "Record the benchmark's run of every scene",
                        "--", results.CSV, logs], cwd=common.ROOT)
    if failed:
        raise SystemExit(1)
