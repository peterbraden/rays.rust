#!/usr/bin/env python3
"""Tests of scripts/benchmark.py's parsing, combining and comparing.

  uv run --with pillow --with numpy scripts/test_benchmark.py  # without them, image diffs are skipped
"""
import json
import os
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from benchmarking import analysis, common, integrators, plot, results, suite, variance  # noqa: E402


def row(run, cpu, scene, seconds, integrator="wavefront", commit="c1", dirty="0",
        scene_hash="h", status="ok", machine="", kind="suite"):
    r = {k: "" for k in results.FIELDS}
    r.update(run=run, cpu=cpu, scene=scene, render_s=str(seconds), integrator=integrator,
             commit=commit, dirty=dirty, scene_hash=scene_hash, status=status, machine=machine,
             kind=kind)
    return r


# Commits c1 and c1b build the same renderer; c2 another.
KEYS = {"c1": "r1", "c1b": "r1", "c2": "r2"}


class MachineFactors(unittest.TestCase):
    def test_the_same_renderer_at_different_commits_compares(self):
        # A has the most rows, so is the reference, though B has more measurements.
        rows = [row("a1", "A", "s", 10), row("a1", "A", "t", 10), row("a1", "A", "u", 10),
                row("b1", "B", "s", 5, commit="c1b"), row("b2", "B", "x", 5, commit="c2")]
        factors, ref = analysis.machine_factors(rows, KEYS)
        self.assertEqual(ref, "A")
        self.assertAlmostEqual(factors[("B", "cpu")][0], 2.0)

    def test_different_renderers_dont_compare(self):
        rows = [row("a1", "A", "s", 10), row("b1", "B", "s", 5, commit="c2")]
        factors, _ = analysis.machine_factors(rows, KEYS, reference="A")
        self.assertNotIn(("B", "cpu"), factors)

    def test_a_dirty_tree_compares_with_nothing(self):
        rows = [row("a1", "A", "s", 10), row("b1", "B", "s", 5, dirty="1")]
        factors, _ = analysis.machine_factors(rows, KEYS, reference="A")
        self.assertNotIn(("B", "cpu"), factors)

    def test_changed_scenes_and_failures_dont_compare(self):
        rows = [row("a1", "A", "s", 10), row("b1", "B", "s", 5, scene_hash="other"),
                row("a1", "A", "t", 10), row("b1", "B", "t", 5, status="failed")]
        factors, _ = analysis.machine_factors(rows, KEYS, reference="A")
        self.assertNotIn(("B", "cpu"), factors)

    def test_suite_and_full_runs_of_one_scene_compare(self):
        rows = [row("a1", "A", "s", 10, kind="all"), row("b1", "B", "s", 5, kind="suite")]
        factors, _ = analysis.machine_factors(rows, KEYS, reference="A")
        self.assertAlmostEqual(factors[("B", "cpu")][0], 2.0)

    def test_gpu_and_cpu_have_their_own_factors(self):
        rows = [row("a1", "A", "s", 10), row("b1", "B", "s", 5),
                row("a1", "A", "g", 10, "gpu"), row("b1", "B", "g", 20, "gpu")]
        factors, _ = analysis.machine_factors(rows, KEYS, reference="A")
        self.assertAlmostEqual(factors[("B", "cpu")][0], 2.0)
        self.assertAlmostEqual(factors[("B", "gpu")][0], 0.5)

    def test_the_median_ignores_an_outlier(self):
        rows = []
        for scene, b in [("s", 5), ("t", 5), ("u", 100)]:
            rows += [row("a1", "A", scene, 10), row("b1", "B", scene, b)]
        factors, _ = analysis.machine_factors(rows, KEYS, reference="A")
        self.assertAlmostEqual(factors[("B", "cpu")][0], 2.0)

    def test_machines_link_through_another(self):
        rows = [row("a1", "A", "s", 10), row("b1", "B", "s", 5),
                row("b2", "B", "s", 4, commit="c2"), row("c1", "C", "s", 8, commit="c2")]
        factors, _ = analysis.machine_factors(rows, KEYS, reference="A")
        self.assertAlmostEqual(factors[("C", "cpu")][0], 2.0 * 0.5)
        self.assertEqual(factors[("C", "cpu")][2], "B")

    def test_short_times_dont_count(self):
        rows = [row("a1", "A", "s", 0.1), row("b1", "B", "s", 0.05)]
        factors, _ = analysis.machine_factors(rows, KEYS, reference="A")
        self.assertNotIn(("B", "cpu"), factors)

    def test_a_named_machine_is_its_own(self):
        rows = [row("a1", "A", "s", 10), row("b1", "A", "s", 5, machine="laptop")]
        factors, _ = analysis.machine_factors(rows, KEYS, reference="A")
        self.assertAlmostEqual(factors[("laptop", "cpu")][0], 2.0)


class Combine(unittest.TestCase):
    def test_means_and_spreads(self):
        renders = [{"status": "ok", "render_s": str(v), "wall_s": str(v + 1), "build_s": "1",
                    "peak_rss_mib": str(m), "rays": "1000000", "integrator": "gpu"}
                   for v, m in [(9, 100), (10, 300), (11, 200)]]
        r = results.combine(renders)
        self.assertEqual((r["status"], r["runs"]), ("ok", 3))
        self.assertEqual((r["render_s"], r["render_std_s"]), ("10.000", "1.000"))
        self.assertEqual(r["wall_s"], "11.000")
        self.assertEqual(r["build_std_s"], "0.000")
        self.assertEqual(r["peak_rss_mib"], "300")
        self.assertEqual(r["mrays_per_s"], "0.100")

    def test_one_render_has_no_spread(self):
        r = results.combine([{"status": "ok", "render_s": "4"}])
        self.assertEqual((r["render_s"], r["render_std_s"]), ("4.000", ""))

    def test_a_failure_fails_the_row(self):
        r = results.combine([{"status": "ok", "render_s": "4"},
                             {"status": "failed", "last_line": "panicked"}])
        self.assertEqual((r["status"], r["runs"], r["note"]), ("failed", 1, "panicked"))


LOG = """\x1b[1m# Scene\x1b[0m
- The GPU can't render this scene (participating media); rendering with the wavefront integrator
- Integrator: the wavefront integrator (the kernels, on the CPU)
- Output: 480x320 @ 8 samples -> x.png
- Scene Objects: 3, Primitives: 120
- Built in 0.52 s, peak memory 70 MiB
| Rays Cast: 5000000
| Elapsed Time: 2.5s
| Rays per sec: 2000000
- Mean FLIP error: 0.0213 (max 0.4)
"""


class Logs(unittest.TestCase):
    def test_a_render_log(self):
        r = common.parse_log(LOG)
        self.assertEqual((r["width"], r["height"], r["samples"]), ("480", "320", "8"))
        self.assertEqual((r["integrator"], r["rays"], r["render_s"]), ("wavefront", "5000000", "2.500"))
        self.assertEqual((r["build_s"], r["peak_build_mib"], r["primitives"]), ("0.52", "70", "120"))
        self.assertEqual((r["mrays_per_s"], r["flip"]), ("2.000", "0.0213"))
        self.assertEqual(r["note"], "participating media")

    def test_an_old_commits_log(self):
        # Before the bars and before the integrator was named: the path tracer.
        r = common.parse_log("Rays Cast: 42\nElapsed Time: 759.29ms\n")
        self.assertEqual((r["rays"], r["render_s"], r["integrator"]), ("42", "0.759", "path-tracer"))
        # Older still (2022): the unit in the label.
        r = common.parse_log("| Rays Cast: 17822648\n| Elapsed Time (s): 7.1604\n")
        self.assertEqual((r["render_s"], r["integrator"]), ("7.160", "path-tracer"))

    def test_the_gpus_setup_is_counted_apart(self):
        r = common.parse_log(
            "- GPU: Apple M1 Pro (Metal), tracing by ray queries\n"
            "- GPU set up in 839 ms: the scene's buffers 9 ms, the device 3 ms, the shader 752 ms, "
            "the kernels 39 ms, the acceleration structure 36 ms\n"
            "- Integrator: the kernels on the GPU\n"
            "| Elapsed Time: 1.077037333s\n"
            "|   on the device, stages together: 0.205 s\n")
        self.assertEqual((r["setup_s"], r["shader_s"], r["device_s"]), ("0.839", "0.752", "0.205"))
        self.assertEqual((r["render_s"], r["trace_s"]), ("1.077", "0.238"))

    def test_without_a_gpu_the_render_is_the_trace(self):
        self.assertEqual(common.parse_log(LOG)["trace_s"], "2.500")

    def test_a_gpu_log_without_its_setup_has_no_trace(self):
        """Commits before the set-up was printed: unknown, rather than the render's time."""
        r = common.parse_log("- Integrator: the kernels on the GPU\n| Elapsed Time: 1.5s\n")
        self.assertNotIn("trace_s", r)

    def test_rows_without_a_trace_fall_back_to_the_render(self):
        old = {"render_s": "3.0", "trace_s": "", "render_std_s": "0.5", "trace_std_s": ""}
        self.assertEqual((analysis.metric(old, "trace_s"), analysis.metric(old, "trace_std_s")), (3.0, 0.5))
        self.assertIsNone(analysis.metric(old, "device_s"))
        self.assertEqual(analysis.metric(dict(old, trace_s="2.0"), "trace_s"), 2.0)

    def test_time_on_macos_and_linux(self):
        mac = common.parse_time("  12.00 real  70.5 user  1.5 sys\n  1048576  maximum resident set size\n"
                                "  7  page faults\n  2097152  peak memory footprint\n")
        self.assertEqual((mac["peak_rss_mib"], mac["peak_footprint_mib"], mac["major_faults"], mac["cpu_s"]),
                         ("1", "2", "7", "72.0"))
        linux = common.parse_time("User time (seconds): 3.25\nSystem time (seconds): 0.75\n"
                                  "Maximum resident set size (kbytes): 2048\n"
                                  "Major (requiring I/O) page faults: 3\n")
        self.assertEqual((linux["peak_rss_mib"], linux["major_faults"], linux["cpu_s"]), ("2", "3", "4.0"))

    def test_variance_report(self):
        text = ("- 4 renders at 64 samples per pixel, 1.25 s each\n"
                "- relMSE of one render: mean 0.00057, median 0.00031\n"
                "- Efficiency 1 / (relMSE x time): 1403.5088\n")
        self.assertEqual(variance.parse(text), {"seconds": "1.25", "rel_mse": "0.00057",
                                                "median_rel_mse": "0.00031", "efficiency": "1403.5088"})

    def test_fallbacks(self):
        self.assertTrue(integrators.fell_back("gpu", "- Integrator: the path tracer"))
        self.assertFalse(integrators.fell_back("gpu", "- GPU: Apple M1 Pro (Metal)"))
        self.assertTrue(integrators.fell_back("wavefront", "- Integrator: the path tracer"))
        self.assertFalse(integrators.fell_back("wavefront", "- Integrator: the wavefront integrator"))
        self.assertFalse(integrators.fell_back("trace", ""))


class Suite(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        patch = mock.patch.object(suite, "SCENES", self.dir.name)
        patch.start()
        self.addCleanup(patch.stop)

    def test_a_scene_without_overrides_is_its_file(self):
        entry = {"name": "teapot-sky", "scene": "demo/benchmarks/teapot-sky.json", "overrides": {}}
        path, h = suite.prepare(entry)
        self.assertEqual(h, common.file_hash(os.path.join(common.ROOT, entry["scene"])))
        self.assertEqual(h, common.file_hash(path))

    def test_overrides_change_the_scene_and_its_hash(self):
        plain = {"name": "lamps", "scene": "demo/benchmarks/lamps.json", "overrides": {}}
        small = dict(plain, overrides={"width": 64, "supersamples": 2})
        _, h0 = suite.prepare(plain)
        path, h1 = suite.prepare(small)
        self.assertNotEqual(h0, h1)
        with open(path) as f:
            doc = json.load(f)
        self.assertEqual((doc["width"], doc["supersamples"]), (64, 2))
        self.assertEqual(suite.prepare(small)[1], h1)

    def test_the_suite_file_loads(self):
        entries, runs = suite.load()
        self.assertGreater(len(entries), 3)
        self.assertGreater(runs, 1)
        for e in entries:
            self.assertTrue(os.path.exists(os.path.join(common.ROOT, e["scene"])), e["scene"])
        only, _ = suite.load(only=["teapot-sky"])
        self.assertEqual([e["name"] for e in only], ["teapot-sky"])
        with self.assertRaises(SystemExit):
            suite.load(only=["no-such-scene"])

    def test_only_the_scenes_a_renderer_lacks_are_rendered(self):
        rows = [row("a1", "A", "s", 1, scene_hash="h1"), row("a1", "A", "t", 1, scene_hash="h2", status="failed"),
                row("d1", "A", "u", 1, scene_hash="h3", dirty="1")]
        s, t, u, new = ("s", "h1"), ("t", "h2"), ("u", "h3"), ("n", "new")
        with mock.patch.object(analysis, "renderer_key", lambda c: KEYS[c]):
            # A failure counts: it would fail again.
            self.assertEqual(suite.unmeasured(rows, "A", "r1", [s, t]), [])
            self.assertEqual(suite.unmeasured(rows, "A", "r1", [s, t, new]), [new])
            self.assertEqual(suite.unmeasured(rows, "B", "r1", [s]), [s])
            self.assertEqual(suite.unmeasured(rows, "A", "r2", [s]), [s])
            # A dirty tree's measurement is of no commit.
            self.assertEqual(suite.unmeasured(rows, "A", "r1", [u]), [u])


class Plot(unittest.TestCase):
    def test_commits_of_one_renderer_share_a_version(self):
        rows = [row("1", "A", "s", 1, commit="c1"), row("2", "B", "s", 1, commit="c1b"),
                row("3", "A", "s", 1, commit="c2")]
        labels = plot.versions(rows, KEYS, {"c1": "2022-09-01T10:00:00+01:00", "c1b": "2022-09-02T10:00:00+01:00",
                                            "c2": "2022-09-03T10:00:00+01:00"})
        self.assertEqual(list(labels), ["r1", "r2"])
        self.assertEqual(list(labels.values()), ["c1 2022-09-01", "c2 2022-09-03"])
        self.assertEqual(list(plot.versions(rows, KEYS, {}).values()), ["c1", "c2"])

    def test_a_changed_scene_breaks_its_line(self):
        rows = [row("1", "A", "s", 1, commit="c1"), row("2", "A", "s", 2, commit="c2", scene_hash="new"),
                row("1", "B", "s", 4, commit="c1")]
        rows[0]["render_std_s"] = "0.5"
        xi = {"r1": 0, "r2": 1}
        lines = plot.series(rows, KEYS, xi, lambda r: float(r["render_s"]),
                            lambda r: common.num(r, "render_std_s") or 0)
        self.assertEqual(lines[("s", "A", "h")], [(0, 1.0, 0.5, "wavefront")])
        self.assertEqual(lines[("s", "A", "new")], [(1, 2.0, 0, "wavefront")])
        self.assertEqual(lines[("s", "B", "h")], [(0, 4.0, 0, "wavefront")])
        self.assertEqual(plot.current(rows), {"s": "new"})

    def test_versions_of_two_scene_files_measured_in_turn_make_two_lines(self):
        rows = [row("1", "A", "s", 1, commit="c1"), row("2", "A", "s", 2, commit="c1", scene_hash="big"),
                row("3", "A", "s", 3, commit="c2"), row("4", "A", "s", 4, commit="c2", scene_hash="big")]
        lines = plot.series(rows, KEYS, {"r1": 0, "r2": 1}, lambda r: float(r["render_s"]), lambda r: 0)
        self.assertEqual(lines, {("s", "A", "h"): [(0, 1.0, 0, "wavefront"), (1, 3.0, 0, "wavefront")],
                                 ("s", "A", "big"): [(0, 2.0, 0, "wavefront"), (1, 4.0, 0, "wavefront")]})

    def test_a_version_measured_again_shows_its_newest_measurement(self):
        """c1 and c1b are one version: the later run replaces the earlier, whatever the order of
        the rows; c2 is another version and keeps its own point."""
        rows = [row("3", "A", "s", 3, commit="c1b"), row("1", "A", "s", 1, commit="c1"),
                row("2", "A", "s", 2, commit="c2")]
        lines = plot.series(rows, KEYS, {"r1": 0, "r2": 1}, lambda r: float(r["render_s"]), lambda r: 0)
        self.assertEqual(lines[("s", "A", "h")], [(0, 3.0, 0, "wavefront"), (1, 2.0, 0, "wavefront")])

    def test_relative_times_are_each_over_the_lines_first(self):
        lines = {("a", "m", "h"): [(0, 10.0, 1.0, "path-tracer"), (2, 2.0, 0.5, "gpu")],
                 ("b", "m", "h"): [(1, 0.5, 0, "gpu"), (2, 1.0, 0, "gpu")]}
        out = plot.relative(lines)
        self.assertEqual(out[("a", "m", "h")], [(0, 1.0, 0.1, "path-tracer"), (2, 0.2, 0.05, "gpu")])
        self.assertEqual(out[("b", "m", "h")], [(1, 1.0, 0, "gpu"), (2, 2.0, 0, "gpu")])

    def test_a_root_scale_starts_at_zero_with_its_labels_apart(self):
        try:
            import matplotlib
        except ImportError:
            self.skipTest("matplotlib")
        matplotlib.use("Agg")
        import matplotlib.pyplot as plt
        _, ax = plt.subplots()
        ax.plot([0, 1], [0.2, 650])
        plot.scale_axis(ax, "cbrt")
        ticks = list(ax.get_yticks())
        self.assertEqual(ax.get_ylim()[0], 0)
        self.assertIn(300, ticks)
        self.assertTrue(all((b ** (1 / 3) - a ** (1 / 3)) >= ax.get_ylim()[1] ** (1 / 3) / 20
                            for a, b in zip(ticks, ticks[1:])))
        plot.scale_axis(ax, "log")
        self.assertEqual(ax.get_yscale(), "log")

    def test_moves_between_integrators_are_counted_where_they_happen(self):
        """Two scenes move to the GPU at the second version, one of them back to the CPU at the
        third; a row without an integrator is the path tracer's; a changed scene file starts a
        new line, so its change of integrator isn't a move."""
        rows = [row("1", "A", "s", 1, commit="c1", integrator=""), row("2", "A", "s", 1, commit="c2", integrator="gpu"),
                row("3", "A", "s", 1, commit="c3", integrator="wavefront"),
                row("1", "A", "t", 1, commit="c1", integrator="path-tracer"), row("2", "A", "t", 1, commit="c2", integrator="gpu"),
                row("1", "A", "u", 1, commit="c1"), row("2", "A", "u", 1, commit="c2", integrator="gpu", scene_hash="new")]
        keys = {"c1": "r1", "c2": "r2", "c3": "r3"}
        lines = plot.series(rows, keys, {"r1": 0, "r2": 1, "r3": 2}, lambda r: 1.0, lambda r: 0)
        self.assertEqual(plot.moves(lines), {1: {("path-tracer", "gpu"): 2}, 2: {("gpu", "wavefront"): 1}})

    def test_each_move_is_lettered_and_noted_in_order(self):
        """Moves are lettered left to right, the larger share of a version's moves first."""
        notes = plot.move_notes({3: {("wavefront", "gpu"): 1}, 1: {("path-tracer", "gpu"): 2, ("path-tracer", "wavefront"): 5}})
        self.assertEqual(notes, [(1, "a", "5 to wavefront, 2 to GPU"), (3, "b", "1 to GPU from wavefront")])


class Files(unittest.TestCase):
    def test_new_columns_rewrite_the_file(self):
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "x.csv")
            common.append_row(path, {"a": 1}, ["a"])
            common.append_row(path, {"a": 2, "b": 3}, ["a", "b"])
            self.assertEqual(common.read_rows(path), [{"a": "1", "b": ""}, {"a": "2", "b": "3"}])


def png(value, size=(4, 4)):
    """A grey PNG's bytes."""
    import io
    from PIL import Image
    out = io.BytesIO()
    Image.new("RGB", size, (value,) * 3).save(out, format="PNG")
    return out.getvalue()


def grey(levels):
    """A PNG's bytes from a 2-D array of levels."""
    import io
    import numpy as np
    from PIL import Image
    out = io.BytesIO()
    Image.fromarray(np.repeat(levels[:, :, None], 3, axis=2).astype(np.uint8)).save(out, format="PNG")
    return out.getvalue()


@unittest.skipIf(common.can_diff_images(), "needs Pillow and numpy")
class ImageDiffs(unittest.TestCase):
    def test_the_difference_is_in_8_bit_levels(self):
        d = common.image_diff(png(13, (8, 8)), png(10, (8, 8)))
        self.assertEqual(d, {"diff_mean": "3.000", "diff_rmse": "3.000", "diff_bias": "3.000",
                             "diff_coarse": "3.000"})
        self.assertEqual(common.image_diff(png(10), png(13))["diff_bias"], "-3.000")
        self.assertEqual(set(common.image_diff(png(10), png(10, (4, 5))).values()), {"size"})

    def test_blocks_average_noise_away_but_not_a_shift(self):
        """Noise alone: a large RMS difference, a small one in blocks. A shifted picture: large
        in both, though its brightness is the same."""
        import numpy as np
        rng = np.random.default_rng(1)
        scene = np.kron(np.indices((8, 8)).sum(axis=0) % 2, np.ones((16, 16))) * 200 + 20
        noisy = lambda: np.clip(scene + rng.normal(0, 30, scene.shape), 0, 255)
        noise = common.image_diff(grey(noisy()), grey(noisy()))
        self.assertGreater(float(noise["diff_rmse"]), 30)
        self.assertLess(float(noise["diff_coarse"]), 6)
        shifted = common.image_diff(grey(np.roll(scene, 5, axis=1)), grey(scene))
        self.assertGreater(float(shifted["diff_coarse"]), 30)
        self.assertLess(abs(float(shifted["diff_bias"])), 1)

    def test_each_commit_is_diffed_against_its_predecessor_and_kept(self):
        """The first picture of a scene has nothing to compare with; a commit measured later
        than one after it is compared with the one before it; a dirty tree with its own commit;
        a failed render neither compares nor is kept; a picture of the scene with other
        overrides is compared only with its own kind."""
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        shades = iter([50, 50, 70, 70, 60, 75, None, 90])
        times = {"aaaaaaaaa": 1, "bbbbbbbbb": 2, "ccccccccc": 3, "ddddddddd": 4, "eeeeeeeee": 5}
        rows = []

        def render(cmd, log, timing, timeout=None, cwd=None):
            open(log, "w").close()
            shade = next(shades)
            if shade is None:
                return 1, 1.0
            image = os.path.splitext(os.path.join(common.ROOT, cmd[1]))[0] + ".png"
            with open(image, "wb") as f:
                f.write(png(shade))
            return 0, 1.0

        entry = {"name": "teapot-sky", "scene": "demo/benchmarks/teapot-sky.json", "overrides": {}}
        with mock.patch.object(common, "OUT", d.name), \
                mock.patch.object(suite, "SCENES", os.path.join(d.name, "suite")), \
                mock.patch.object(suite, "IMAGES", os.path.join(d.name, "images")), \
                mock.patch.object(suite, "commit_time", lambda sha: times.get(sha[:9])), \
                mock.patch.object(common, "timed", render), \
                mock.patch.object(common, "machine_columns", lambda run, c, dirty: {"commit": c}), \
                mock.patch.object(results, "append", rows.append):
            suite.measure("rays", "aaaaaaaaaaa", "0", [entry], 2, 60)
            suite.measure("rays", "ccccccccccc", "0", [entry], 2, 60)
            suite.measure("rays", "bbbbbbbbbbb", "0", [entry], 1, 60)
            suite.measure("rays", "ccccccccccc", "1", [entry], 1, 60)
            suite.measure("rays", "ddddddddddd", "0", [entry], 1, 60)
            suite.measure("rays", "eeeeeeeeeee", "0", [dict(entry, overrides={"width": 64})], 1, 60)
        self.assertEqual([(r["status"], r["diff_bias"]) for r in rows],
                         [("ok", ""), ("ok", "20.000"), ("ok", "10.000"), ("ok", "5.000"),
                          ("failed", ""), ("ok", "")])
        h = common.file_hash(os.path.join(common.ROOT, entry["scene"]))
        kept = os.path.join(d.name, "images", "teapot-sky", h)
        self.assertEqual(sorted(os.listdir(kept)),
                         ["aaaaaaaaa.png", "bbbbbbbbb.png", "ccccccccc+dirty.png", "ccccccccc.png"])


class Warmup(unittest.TestCase):
    def measure(self, integrator, statuses):
        """The render times measure keeps of renders by this integrator, failing as told."""
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        statuses, seconds, rows = iter(statuses), iter(range(1, 10)), []

        def render(cmd, log, timing, timeout=None, cwd=None):
            with open(log, "w") as f:
                f.write(f"- Integrator: {integrator}\n")
            return next(statuses), float(next(seconds))

        entry = {"name": "teapot-sky", "scene": "demo/benchmarks/teapot-sky.json", "overrides": {}}
        figures = lambda log, timing, wall, status: {"integrator": integrator, "wall_s": f"{wall:.2f}",
                                                     "render_s": f"{wall:.2f}",
                                                     "status": "ok" if status == 0 else "failed"}
        with mock.patch.object(common, "OUT", d.name), \
                mock.patch.object(suite, "SCENES", os.path.join(d.name, "suite")), \
                mock.patch.object(suite, "IMAGES", os.path.join(d.name, "images")), \
                mock.patch.object(common, "timed", render), \
                mock.patch.object(results, "render_figures", figures), \
                mock.patch.object(common, "machine_columns", lambda run, c, dirty: {"commit": c}), \
                mock.patch.object(results, "append", rows.append):
            suite.measure("rays", "aaaaaaaaaaa", "0", [entry], 2, 60)
        return rows[0]

    def test_the_first_gpu_render_is_dropped(self):
        row = self.measure("gpu", [0, 0, 0])
        self.assertEqual((row["status"], row["runs"], row["render_s"]), ("ok", 2, "2.500"))

    def test_cpu_renders_are_all_kept(self):
        row = self.measure("wavefront", [0, 0])
        self.assertEqual((row["runs"], row["render_s"]), (2, "1.500"))

    def test_a_failed_first_render_is_not_taken_for_a_warm_up(self):
        row = self.measure("gpu", [1])
        self.assertEqual(row["status"], "failed")


if __name__ == "__main__":
    unittest.main()
