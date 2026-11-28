#!/usr/bin/env python3
"""Tests of render-all-stats.py's comparisons of machines and runs.

  python3 scripts/test_render_all_stats.py
"""
import importlib.util
import os
import unittest

spec = importlib.util.spec_from_file_location(
    "stats", os.path.join(os.path.dirname(os.path.abspath(__file__)), "render-all-stats.py"))
stats = importlib.util.module_from_spec(spec)
spec.loader.exec_module(stats)


def row(run, cpu, scene, seconds, integrator="wavefront", commit="c1", dirty="0",
        scene_hash="h", status="ok", machine=""):
    r = {k: "" for k in stats.FIELDS}
    r.update(run=run, cpu=cpu, scene=scene, render_s=str(seconds), integrator=integrator,
             commit=commit, dirty=dirty, scene_hash=scene_hash, status=status, machine=machine)
    return r


# Commits c1 and c1b build the same renderer; c2 another.
KEYS = {"c1": "r1", "c1b": "r1", "c2": "r2"}


class MachineFactors(unittest.TestCase):
    def test_the_same_renderer_at_different_commits_compares(self):
        rows = [row("a1", "A", "s", 10), row("a2", "A", "s", 10),
                row("b1", "B", "s", 5, commit="c1b")]
        factors, ref = stats.machine_factors(rows, KEYS)
        self.assertEqual(ref, "A")
        self.assertAlmostEqual(factors[("B", "cpu")][0], 2.0)

    def test_different_renderers_dont_compare(self):
        rows = [row("a1", "A", "s", 10), row("b1", "B", "s", 5, commit="c2")]
        factors, _ = stats.machine_factors(rows, KEYS, reference="A")
        self.assertNotIn(("B", "cpu"), factors)

    def test_a_dirty_tree_compares_with_nothing(self):
        rows = [row("a1", "A", "s", 10), row("b1", "B", "s", 5, dirty="1")]
        factors, _ = stats.machine_factors(rows, KEYS, reference="A")
        self.assertNotIn(("B", "cpu"), factors)

    def test_changed_scene_files_and_failures_dont_compare(self):
        rows = [row("a1", "A", "s", 10), row("b1", "B", "s", 5, scene_hash="other"),
                row("a1", "A", "t", 10), row("b1", "B", "t", 5, status="failed")]
        factors, _ = stats.machine_factors(rows, KEYS, reference="A")
        self.assertNotIn(("B", "cpu"), factors)

    def test_gpu_and_cpu_have_their_own_factors(self):
        rows = [row("a1", "A", "s", 10), row("b1", "B", "s", 5),
                row("a1", "A", "g", 10, "gpu"), row("b1", "B", "g", 20, "gpu")]
        factors, _ = stats.machine_factors(rows, KEYS, reference="A")
        self.assertAlmostEqual(factors[("B", "cpu")][0], 2.0)
        self.assertAlmostEqual(factors[("B", "gpu")][0], 0.5)

    def test_the_median_ignores_an_outlier(self):
        # Scene u swapped on B: one slow outlier mustn't move the factor.
        rows = []
        for scene, b in [("s", 5), ("t", 5), ("u", 100)]:
            rows += [row("a1", "A", scene, 10), row("b1", "B", scene, b)]
        factors, _ = stats.machine_factors(rows, KEYS, reference="A")
        self.assertAlmostEqual(factors[("B", "cpu")][0], 2.0)

    def test_machines_link_through_another(self):
        # A and C never rendered the same work; both did with B.
        rows = [row("a1", "A", "s", 10), row("b1", "B", "s", 5),
                row("b2", "B", "s", 4, commit="c2"), row("c1", "C", "s", 8, commit="c2")]
        factors, _ = stats.machine_factors(rows, KEYS, reference="A")
        self.assertAlmostEqual(factors[("C", "cpu")][0], 2.0 * 0.5)
        self.assertEqual(factors[("C", "cpu")][2], "B")

    def test_short_times_dont_count(self):
        rows = [row("a1", "A", "s", 0.1), row("b1", "B", "s", 0.05)]
        factors, _ = stats.machine_factors(rows, KEYS, reference="A")
        self.assertNotIn(("B", "cpu"), factors)

    def test_a_named_machine_is_its_own(self):
        rows = [row("a1", "A", "s", 10), row("b1", "A", "s", 5, machine="laptop")]
        factors, _ = stats.machine_factors(rows, KEYS, reference="A")
        self.assertAlmostEqual(factors[("laptop", "cpu")][0], 2.0)


class RunIndex(unittest.TestCase):
    def test_chained_over_shared_scenes(self):
        rows = [row("1", "A", "s", 10), row("1", "A", "t", 10),
                row("2", "A", "s", 5), row("2", "A", "t", 20),   # geometric mean x1
                row("3", "A", "s", 2.5), row("3", "A", "u", 99)]  # only s shared: x0.5
        index = stats.run_index(rows, KEYS)["A"]
        self.assertEqual([round(i, 6) for _, i, _ in index], [1, 1, 0.5])
        self.assertEqual([n for _, _, n in index], [0, 2, 1])

    def test_a_changed_scene_file_isnt_shared(self):
        rows = [row("1", "A", "s", 10), row("2", "A", "s", 1, scene_hash="new")]
        index = stats.run_index(rows, KEYS)["A"]
        self.assertEqual([(i, n) for _, i, n in index], [(1, 0), (1, 0)])


if __name__ == "__main__":
    unittest.main()
