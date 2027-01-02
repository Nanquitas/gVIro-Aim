# SPDX-License-Identifier: GPL-3.0-or-later
"""The generator can be tested without Native, VISE or a GPU."""

import json
import math
from pathlib import Path
import tempfile
import unittest

import fleet


class Campaign(unittest.TestCase):
    def setUp(self):
        self.models = fleet.catalog()
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)

    def test_schedule_covers_the_catalog_and_keeps_both_directions_together(self):
        requests = fleet.requests_for(self.models)
        self.assertEqual(set(requests), set(self.models))
        total = fleet.plan(self.models, self.root, requests, repeats=2)
        cases = json.loads((self.root / fleet.SCHEDULE).read_text(encoding="utf-8"))
        self.assertGreater(total, 0)
        self.assertNotIn("__CASES__", (self.root / "probe.luau").read_text(encoding="utf-8"))
        previous = 0
        for case in cases:
            self.assertGreaterEqual(case["start"] + 1e-6, previous)
            previous = case["start"] + case["length"]
            if case["family"] in fleet.EXCLUDED:
                self.assertEqual(case["trials"], [])
                continue
            self.assertTrue(case["trials"])
            trials = case["trials"]
            for i in range(0, len(trials), 4):
                group = trials[i:i+4]
                self.assertEqual([t["sign"] for t in group], [-1, 1, 1, -1])
                self.assertEqual(len({(t["speed"], t["axis"]) for t in group}), 1)
                self.assertLess(group[-1]["begin"] + group[-1]["length"], case["length"])
        self.assertAlmostEqual(total, previous)

    def test_angles_wrap_and_collision_or_traffic_invalidate_the_pass(self):
        trial = dict(axis="yaw", length=1.0, sign=1)
        samples = [[i/25, i*40, 10.0, (-i*.008) % math.tau, 0, 0, 0.2, 1, 0, 0] for i in range(26)]
        self.assertAlmostEqual(fleet.angular_delta(0, math.tau - .01), -.01)
        self.assertAlmostEqual(fleet.score_trial(trial, samples)["gain"], .1)
        for column, reason in [(8, "collision"), (9, "foreign_vehicle")]:
            samples[14][column] = 1
            self.assertEqual(fleet.score_trial(trial, samples)["result"], reason)
            samples[14][column] = 0
        samples[14][6] = 0
        self.assertEqual(fleet.score_trial(trial, samples)["result"], "input_unstable")
        samples[14][2] = float("nan")
        self.assertEqual(fleet.score_trial(trial, samples)["result"], "missing_samples")

    def test_speed_is_measured_and_delays_need_agreement(self):
        a = dict(result="valid", speed_kmh=19.5, gain=.12, delay_ms=200)
        b = dict(result="valid", speed_kmh=20.5, gain=.11, delay_ms=350)
        pair, _ = fleet.paired("boat", a, b)
        self.assertEqual(pair["band"], 20)
        self.assertIsNone(pair["delay"])
        for field, value, reason in (("speed_kmh", 45, "different_speeds"), ("gain", -.12, "asymmetric"),
                                     ("gain", .02, "asymmetric"), ("result", "collision", "rejected_side")):
            self.assertEqual(fleet.paired("boat", a, {**b, field: value})[1], reason)

    def test_separate_axes_missing_peers_and_bounds(self):
        cells = {}
        for i, (gain, delay) in enumerate(((.001, 150), (.2, 350), (3.0, 350))):
            cells["plane", "roll", 210, str(i)] = dict(gain=gain, delay=delay)
        cells["plane", "pitch", 210, "0"] = dict(gain=.7, delay=50)
        values = fleet.fit(cells)
        self.assertEqual(len(values), 3)
        self.assertEqual(values["plane", "roll", 210, "0"], (.35, 40))
        self.assertEqual(values["plane", "roll", 210, "2"], (-.32, 0))

    def test_duplicating_a_model_does_not_move_the_family_target(self):
        rows = [dict(model=m, family="car", axis="yaw", band=36, gain=g, measured=36, delay=None)
                for m, g in (("banshee", .15), ("mule", .08), ("police", .12))]
        self.assertEqual(fleet.fit(fleet.summarize(rows)),
                         fleet.fit(fleet.summarize(rows + [rows[0]] * 20)))

    def test_capture_requires_pool_check_and_completed_session(self):
        requests = {"banshee": [(36, "yaw")]}
        fleet.plan(self.models, self.root, requests)
        log = self.root / "vise.log"
        events = ["fleet-drive|start|banshee|car"]
        for flag in ("driver_confirmed", "previous_vehicle_clear_before_spawn", "drive_completed"):
            events.append(f"fleet-drive|status|banshee|{flag}")
        for index, direction in ((1, -1), (2, 1)):
            for i in range(26):
                events.append(f"fleet-drive|sample|banshee|{index}|{i/25}|{i*40}|10|"
                              f"{-i*.008*direction}|0|0|{.2*direction}|1|0|0")

        def accepted():
            log.write_text("\n".join(events) + "\n", encoding="utf-8")
            return fleet.read_batches(self.models, [self.root, self.root])[0]

        self.assertEqual(accepted(), [])
        events.append("fleet-drive|done")
        self.assertEqual(accepted(), [])
        events.insert(1, "fleet-drive|status|banshee|world_pool_scan_verified")
        self.assertEqual(len(accepted()), 1)
        gaps = fleet.requests_for(self.models, [self.root], ["banshee"])
        self.assertNotIn((36, "yaw"), gaps["banshee"])
        self.assertIn((60, "yaw"), gaps["banshee"])

    def test_settling_keeps_neutral_time_between_passes(self):
        requests = {"dinghy": [(33, "yaw")], "maverick": [(45, "pitch")]}
        fleet.plan(self.models, self.root, requests, settle=True)
        boat, heli = json.loads((self.root / fleet.SCHEDULE).read_text(encoding="utf-8"))
        a, b = boat["trials"]
        self.assertTrue(a["settle"] and b["settle"])
        self.assertGreater(b["begin"] - a["begin"] - a["length"], 1.5)
        self.assertFalse(heli["trials"][0]["settle"])
        self.assertIn(",true}", (self.root / "probe.luau").read_text(encoding="utf-8"))

    def test_partial_runs_cannot_replace_the_reference_or_reuse_stale_rows(self):
        path = self.root / "pairs.csv"
        fleet.write_csv(path, [dict(model="mule")])
        fleet.write_csv(path, [])
        self.assertFalse(path.read_bytes())
        row = dict(family="car", axis="yaw", status="measured")
        with self.assertRaisesRegex(ValueError, "Partial catalog"):
            fleet.update([row], self.root / "absent.rs")

    def test_gap_fill_paces_road_trials_without_changing_their_targets(self):
        trial = dict(model="sanchez", family="motorcycle", target=36.0, first="valid", second="valid",
                     first_kmh=27, second_kmh=27)
        entries = fleet.road_entries(self.models, [trial])
        fleet.plan(self.models, self.root, {"sanchez": [(36, "yaw")]}, entries=entries)
        group = json.loads((self.root / fleet.SCHEDULE).read_text(encoding="utf-8"))[0]["trials"]
        self.assertEqual([r["entry_kmh"] for r in group], [48.0, 48.0])
        self.assertEqual([r["speed"] for r in group], [10.0, 10.0])
        self.assertFalse(fleet.road_entries(self.models, [dict(trial, second="collision")]))
        self.assertFalse(fleet.road_entries(self.models, [dict(trial, first_kmh=45)]))

    def test_versions_must_match_before_a_run_or_a_fit(self):
        manifest = self.root / "manifest.json"
        setup = dict(generation="one", vise="a")
        manifest.write_text(json.dumps(dict(setup=setup)), encoding="utf-8")
        fleet.check_versions([self.root], setup)
        for field in ("generation", "vise"):
            with self.assertRaises(ValueError):
                fleet.check_versions([self.root], {**setup, field: "other"})
        with self.assertRaises(FileNotFoundError):
            fleet.read_batches(self.models, [self.root / "typo"])

    def test_native_clock_check_detects_multiple_late_stick_onsets(self):
        import native

        def sample(i, t, command):
            return f"fleet-drive|sample|test|{i}|{t}|1|3|0|0|0|{command}|1|0|0\n".encode()

        late = sample(1, 1.05, -.18) + sample(1, 1.11, -.18)
        self.assertFalse(native.late_inputs(late))
        self.assertTrue(native.late_inputs(late + sample(2, 1.08, .18)))
        self.assertFalse(native.late_inputs(sample(1, .14, -.18) + late + sample(2, 1.08, .18)))
        self.assertFalse(native.late_inputs(sample(1, .65, 0) + sample(2, .75, 0)))

    def test_coverage_counts_unique_models_across_bands_and_axes(self):
        car = dict(model="banshee", family="car", status="measured", axis="yaw", band_kmh=16, smoothing_ms=0)
        plane = dict(car, model="duster", family="plane", axis="roll", band_kmh=160)
        summary = fleet.overview([
            plane, dict(plane, axis="pitch"),
            car, dict(car, band_kmh=36), dict(car, model="mule", status="no_reliable_pair"),
            dict(car, model="sprayer", status="no_driver"), dict(car, model="trailer", family="passive", status="passive"),
        ])
        self.assertIn("5 entries", summary)
        self.assertIn("3 models eligible for direct control, the table covers 2", summary)
        self.assertIn("4 points", summary)

    def test_generation_is_deterministic(self):
        reference = {("car", "yaw", 16, "banshee"): (.1, 10), ("car", "yaw", 36, "mule"): (-.2, 30)}
        text = fleet.rust(self.models, reference)
        self.assertEqual(text, fleet.rust(dict(reversed(list(self.models.items()))), reference))
        self.assertIn("point(-0.2, 30)", text)
        self.assertEqual(text.count("Curve {"), 2)


if __name__ == "__main__":
    unittest.main()
