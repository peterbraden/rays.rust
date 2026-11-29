"""The speed results, demo/benchmarks/results.csv: a row per scene per measurement.

  kind                 suite (the key scenes, a mean of `runs` renders) or all (every demo
                       scene at full settings, usually once)
  run, commit, dirty   when the measurement started (UTC), the commit measured, and whether
                       its renderer's sources (src/, shaders/, Cargo files, build.rs) differed
  machine ... ram_gib  who measured (common.MACHINE_FIELDS); gpu is the adapter, when the GPU
                       rendered the scene
  preview_samples      for `all --samples`, those samples (such rows go to target/, not here)
  scene, scene_hash    the scene, and a hash of what was rendered: its file, with a suite's
                       overrides. Times only compare between rows of the same hash
  status, note         ok or failed (note: the log's last line); for ok rows, why the GPU or
                       the wavefront integrator passed the scene over
  runs                 renders measured; wall_s, build_s, render_s, trace_s and device_s are
                       their means and the *_std_s columns their standard deviations
  render_s             the render's elapsed time, which includes setting up the GPU
  trace_s              render_s less setup_s: the comparable figure across integrators
  setup_s, shader_s    setting up the GPU, and compiling its shader within that
  device_s             the GPU's kernels, stages together
  integrator, width, height, samples, rays, mrays_per_s, primitives, peak_build_mib
                       from the render's log
  peak_rss_mib, peak_footprint_mib, major_faults, cpu_s
                       from /usr/bin/time (the most of any run, CPU seconds their mean)
  diff_mean, diff_rmse, diff_bias, diff_coarse
                       the picture against the last one this machine measured of the scene
                       (all: HEAD's image), in 8-bit levels: mean and RMS difference (mostly
                       noise at few samples), mean signed difference (brightness), RMS
                       difference of 8-pixel blocks (what changed); needs Pillow and numpy
"""
import os
import statistics

from benchmarking import common

CSV = os.path.join(common.BENCH, "results.csv")
PREVIEW_CSV = os.path.join(common.OUT, "previews.csv")
LOGS = os.path.join(common.BENCH, "logs")
FIELDS = [
    "kind", *common.MACHINE_FIELDS, "preview_samples", "scene", "scene_hash", "status", "runs",
    "wall_s", "wall_std_s", "build_s", "build_std_s", "render_s", "render_std_s", "trace_s", "trace_std_s", "setup_s",
    "shader_s", "device_s", "device_std_s", "integrator",
    "width", "height", "samples", "rays", "mrays_per_s", "primitives", "peak_build_mib",
    "peak_rss_mib", "peak_footprint_mib", "major_faults", "cpu_s", *common.DIFF_FIELDS, "note",
]


def append(row, preview=False):
    common.append_row(PREVIEW_CSV if preview else CSV, row, FIELDS)


def read(preview=False):
    return common.read_rows(PREVIEW_CSV if preview else CSV)


def combine(renders):
    """One row's figures from several renders of a scene, each a dict of what its log and
    /usr/bin/time said plus its wall time: means and standard deviations of the times, the
    most memory, the rest from the last render. Failed renders make the row failed."""
    row = {}
    ok = [r for r in renders if r.get("status") == "ok"]
    last = renders[-1]
    row.update({k: v for k, v in last.items() if k in FIELDS})
    row["runs"] = len(ok)
    if len(ok) < len(renders):
        row["status"] = "failed"
        row["note"] = next(r.get("last_line", "") for r in renders if r.get("status") != "ok")
        return row
    row["status"] = "ok"
    for key in ["wall_s", "build_s", "render_s", "trace_s", "device_s"]:
        values = [common.num(r, key) for r in ok]
        values = [v for v in values if v is not None]
        row[key] = f"{statistics.mean(values):.3f}" if values else ""
        row[key.replace("_s", "_std_s")] = f"{statistics.stdev(values):.3f}" if len(values) > 1 else ""
    for key in ["setup_s", "shader_s"]:
        values = [common.num(r, key) for r in ok if common.num(r, key) is not None]
        row[key] = f"{statistics.mean(values):.3f}" if values else ""
    for key in ["peak_rss_mib", "peak_footprint_mib", "major_faults", "peak_build_mib"]:
        values = [common.num(r, key) for r in ok if common.num(r, key) is not None]
        row[key] = f"{max(values):.0f}" if values else ""
    cpu = [common.num(r, "cpu_s") for r in ok if common.num(r, "cpu_s") is not None]
    row["cpu_s"] = f"{statistics.mean(cpu):.1f}" if cpu else ""
    rays, render = common.num(row, "rays"), common.num(row, "render_s")
    if rays and render:
        row["mrays_per_s"] = f"{rays / render / 1e6:.3f}"
    return row


def render_figures(log, timing, wall, status):
    """A render's figures, for combine."""
    figures = common.parse_log(common.read_text(log))
    figures.update(common.parse_time(common.read_text(timing)) if timing else {})
    figures["wall_s"] = f"{wall:.2f}"
    figures["status"] = "ok" if status == 0 else "failed"
    return figures
