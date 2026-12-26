"""Tests of the lab's parsing, comparison and frame checks. No title is started."""
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import numpy as np

import orion_lab as lab

LOG = """2026-01-01T10:00:00.000000Z  INFO larp_gpu::startup: startup: phase reached phase="first present" ms=3200
2026-01-01T10:00:10.000000Z  INFO larp_gpu::startup: startup: phase reached phase="startup pipelines drained" ms=10822
2026-01-01T10:00:20.000000Z  INFO larp_gpu::host: times between presents over 100 frames: shortest 33.1 ms, median 33.3, 95th percentile 33.5, 99th 40.0, longest 45.0; change from one to the next: median 0.0 ms, 95th percentile 1.0, largest 12.0; total interval 1 us
2026-01-01T10:00:25.000000Z  INFO larp_gpu::host: times between presents over 300 frames: shortest 33.1 ms, median 33.3, 95th percentile 34.5, 99th 60.0, longest 90.0; change from one to the next: median 0.0 ms, 95th percentile 3.0, largest 50.0; total interval 1 us
2026-01-01T10:00:26.000000Z ERROR larp_gpu::host: something
2026-01-01T10:00:27.000000Z  INFO larp_gpu::cardmem: card memory summary pools=AliasPool 1205, Textures 761 idle_lowered=0
"""


class Parsing(unittest.TestCase):
    def test_frames_are_weighted_by_their_windows_and_say_what_they_are(self):
        r = lab.parse_log(LOG)
        f = r["frames"]
        self.assertEqual((f["windows"], f["frames"]), (2, 400))
        self.assertEqual(f["p99_ms_mean_of_windows"], 55.0)
        self.assertEqual(f["p99_ms_worst_window"], 60.0)
        self.assertEqual(f["longest_frame_ms"], 90.0)
        self.assertEqual(f["windows_with_a_frame_over_50_ms"], 1)
        self.assertIn("derived", f["source"])
        self.assertEqual(r["startup_ms"]["startup pipelines drained"], 10822)
        self.assertEqual((r["errors"], r["panics"]), (1, 0))
        self.assertTrue(r["card_memory_pools_mb"].startswith("AliasPool 1205"))

    def test_hitches_are_summed_over_the_span_and_an_older_log_says_it_has_none(self):
        self.assertEqual(lab.parse_log(LOG)["frames"]["hitches"]["source"], lab.UNAVAILABLE)
        line = ("2026-01-01T10:00:{:02d}.500000Z  INFO larp_gpu::host: frame pacing over {} frames: {} over twice the "
                "median ({} ms); since start: {} frames, 99.9th percentile {} ms, {} over twice their window's median\n")
        log = LOG + line.format(20, 100, 0, "66.6", 100, "45.0", 0) + line.format(25, 300, 3, "66.6", 400, "88.5", 3)
        h = lab.parse_log(log)["frames"]["hitches"]
        self.assertEqual((h["count"], h["frames_counted"], h["per_thousand_frames"]), (3, 400, 7.5))
        self.assertEqual((h["since_start_frames"], h["since_start_p999_ms"], h["since_start_count"]), (400, 88.5, 3))
        # Only the first window is inside this span.
        h = lab.parse_log(log, begin=0, end=22)["frames"]["hitches"]
        self.assertEqual((h["count"], h["frames_counted"], h["since_start_p999_ms"]), (0, 100, 45.0))

    def test_long_frames_are_placed_in_time_and_name_what_took_them(self):
        hitch = ("2026-01-01T10:00:{:02d}.000000Z  WARN larp_gpu::host: hitch: frame interval exceeded threshold "
                 "dt_ms={} present_ms={} prep_ms={} gpu_wait_ms=0.0 draws={} submissions={} lists={} prep_max_ms=9.5 making=0\n")
        log = (LOG + hitch.format(5, 135.8, 87.3, 8.2, 8, 1, 2) + hitch.format(30, 70.0, 2.0, 61.0, 900, 6, 40)
               + hitch.format(31, 80.0, 30.0, 30.0, 300, 2, 10)
               + "2026-01-01T10:02:00.000000Z  WARN larp_gpu::host: hitch: frame interval exceeded threshold dt_ms=66.0 pace_wait_ms=Some(1.5)\n")
        r = lab.long_frames(log, world_s=20)
        self.assertEqual(r["count"], 4)
        self.assertEqual([f["when"] for f in r["frames"]], ["loading", "first minute in the world"] * 1 + ["first minute in the world", "later"])
        self.assertEqual(r["frames"][0]["largest_slot"], "present_ms")
        self.assertEqual((r["frames"][1]["largest_slot"], r["frames"][1]["lists"]), ("prep_ms", 40.0))
        # Two slots of 30 ms in an 80 ms frame: neither explains it, and the report says so.
        self.assertEqual(r["frames"][2]["largest_slot"], "none over half")
        first = r["by_period"]["first minute in the world"]
        self.assertEqual((first["count"], first["longest_ms"], first["draws_median"]), (2, 80.0, 900.0))
        # An older build's line has no work counters: they are absent, not zero.
        self.assertNotIn("draws", r["frames"][3])
        self.assertEqual(lab.long_frames(LOG)["count"], 0)

    def test_a_long_frame_carries_the_threads_that_ran_in_it(self):
        log = (LOG + "2026-01-01T10:00:30.000000Z  WARN larp_gpu::host: hitch: frame interval exceeded threshold dt_ms=50.0 present_ms=1.0 draws=3000\n"
               + '2026-01-01T10:00:30.000100Z  WARN larp_gpu::host: threads on a processor during long frame dt_ms=50.0 presenter_cpu_ms=10.0 '
                 'process_cpu_ms=95.5 running=3 threads=140 page_faults=812 top="mapped@7ff6000+0x1a2b#4412 48.0ms 96% (usual 31%); '
                 '*larp submit#99 10.0ms 20% (usual 22%); orion pipeline writer#7 9.0ms 18% (usual 0%)"\n'
               # A thread line whose frame is not the one before it is not attached to it.
               + "2026-01-01T10:00:40.000000Z  WARN larp_gpu::host: hitch: frame interval exceeded threshold dt_ms=44.0 present_ms=1.0\n"
               + '2026-01-01T10:00:40.000100Z  WARN larp_gpu::host: threads on a processor during long frame dt_ms=41.0 presenter_cpu_ms=1.0 '
                 'process_cpu_ms=2.0 running=1 threads=140 page_faults=0 top=""\n')
        r = lab.long_frames(log, world_s=20)
        first, second = r["frames"]
        self.assertEqual((first["presenter_cpu_ms"], first["process_cpu_ms"], first["threads_running"], first["page_faults"]), (10.0, 95.5, 3, 812))
        self.assertEqual(first["threads"][0], {"name": "mapped@7ff6000+0x1a2b", "presenter": False, "cpu_ms": 48.0, "share_pct": 96.0, "usual_pct": 31.0})
        self.assertEqual((first["threads"][1]["name"], first["threads"][1]["presenter"]), ("larp submit", True))
        self.assertNotIn("threads", second)
        period = r["by_period"]["first minute in the world"]
        self.assertEqual((period["with_thread_times"], period["presenter_on_a_processor_share_median"], period["page_faults_median"]), (1, 0.2, 812))
        # 96 against 31 is well above usual; 18 against 0 is not.
        self.assertEqual(period["threads_well_above_their_usual_share"], {"mapped@7ff6000+0x1a2b": 1})

    def test_a_long_frame_says_where_the_presenting_thread_was(self):
        hitch = "2026-01-01T10:00:{:02d}.000000Z  WARN larp_gpu::host: hitch: frame interval exceeded threshold dt_ms=50.0 present_ms=1.0 draws=3000\n"
        threads = ('2026-01-01T10:00:{:02d}.000100Z  WARN larp_gpu::host: threads on a processor during long frame dt_ms=50.0 presenter_cpu_ms={} '
                   'process_cpu_ms=400.0 running=30 threads=180 page_faults=20 top="*title+0x99#3 10.0ms 20% (usual 13%)" '
                   'presenter_wait_ms={} presenter_wake_ms={} presenter_other_ms={} presenter_waits="{}" other_waits="{}" chain="t#3 ran 10.0ms, waited 36.0ms at WaitForSingleObject +0x1a2b3c <- t#4412 ran 44.0ms" timeline=""\n')
        log = (LOG
               # Waited 36 ms for a semaphore another thread released late, then ran at once.
               + hitch.format(30) + threads.format(30, 10.0, 38.0, 0.2, 2.0,
                   "WaitForSingleObject +0x1a2b3c 36.0ms x1 (usual 18.0ms) woken by title+0x2215ea0#4412 then 0.2ms to run; Sleep +0x77 2.0ms x2 (usual 2.0ms)",
                   "title+0x2215ea0#4412 critical section +0x500 19.0ms x3 (usual 0.1ms)")
               # Signalled early and kept from a processor for 22 ms.
               + hitch.format(31) + threads.format(31, 10.0, 30.0, 22.0, 10.0,
                   "condition variable +0x900 30.0ms x1 (usual 18.0ms) woken by title+0x2215ea0#4412 then 22.0ms to run", "")
               # Neither on a processor nor in a wait the trace times.
               + hitch.format(32) + threads.format(32, 9.0, 6.0, 0.0, 35.0, "", ""))
        r = lab.long_frames(log, world_s=20)
        a, b, c = r["frames"]
        self.assertEqual([a["where_it_went"], b["where_it_went"], c["where_it_went"]], [lab.WAITED, lab.WOKEN_LATE, lab.UNTIMED])
        self.assertEqual(a["presenter_waits"][0], {"kind": "WaitForSingleObject", "place": "0x1a2b3c", "ms": 36.0, "calls": 1, "usual_ms": 18.0,
                                                   "woken_by": "title+0x2215ea0#4412", "ms_to_run_after_the_signal": 0.2})
        self.assertEqual(a["other_waits"][0]["thread"], "title+0x2215ea0")
        self.assertEqual((a["other_waits"][0]["kind"], a["other_waits"][0]["ms"]), ("critical section", 19.0))
        self.assertEqual(c["presenter_waits"], [])
        self.assertEqual(a["chain"], "t#3 ran 10.0ms, waited 36.0ms at WaitForSingleObject +0x1a2b3c <- t#4412 ran 44.0ms")
        self.assertNotIn("timeline", a)
        late = ('2026-01-01T10:00:40.900000Z  WARN larp_gpu::host::thread_trace::os: where the frame\'s chain stood once the frame was late '
                'into_frame_ms=41.2 stood="#3 at ntdll.dll+0x1234: orion.exe+0x99 | #4412 at larp-image.dll+0x55: larp-image.dll+0x77"\n')
        r2 = lab.long_frames(LOG + late + hitch.format(41) + hitch.format(50), world_s=20)
        self.assertEqual(r2["frames"][0]["stood_when_late"]["into_frame_ms"], "41.2")
        self.assertIn("#4412 at larp-image.dll+0x55", r2["frames"][0]["stood_when_late"]["stood"])
        # Nine seconds later it is another frame's.
        self.assertNotIn("stood_when_late", r2["frames"][1])
        period = r["by_period"]["first minute in the world"]
        self.assertEqual(period["presenter_largest_part"], {lab.WAITED: 1, lab.WOKEN_LATE: 1, lab.UNTIMED: 1})
        self.assertEqual(period["presenter_longest_wait_at"], {"WaitForSingleObject 0x1a2b3c": 1, "condition variable 0x900": 1})
        # A line of a build without the waits has no verdict rather than a wrong one.
        self.assertIsNone(lab.where_it_went({"presenter_cpu_ms": 10.0}))

    def test_work_levels_give_the_processors_kept_busy_by_period(self):
        line = ('2026-01-01T10:00:{:02d}.000000Z  INFO larp_gpu::host: threads on a processor over the last frames frames=300 '
                'process_processors={} system_processors={} presenter_share=0.21 threads=180 page_faults=900 '
                'top="title+0x1a2b#12 64.0ms 64% (usual 60%); *title+0x99#3 21.0ms 21% (usual 20%)"\n')
        r = lab.work_levels(LOG + line.format(25, "11.50", "Some(13.2)") + line.format(35, "9.50", "Some(10.0)")
                            + line.format(45, "10.00", "None"), world_s=20)
        first = r["by_period"]["first minute in the world"]
        self.assertEqual((first["windows"], first["process_processors_median"], first["process_processors_max"]), (3, 10.0, 11.5))
        self.assertEqual((first["system_processors_median"], first["system_processors_max"]), (13.2, 13.2))
        self.assertEqual(r["windows"][0]["busiest"][0], {"name": "title+0x1a2b", "share_pct": 64.0})
        self.assertIsNone(r["windows"][2]["system_processors"])
        self.assertEqual(lab.work_levels(LOG)["count"], 0)

    def test_only_the_measured_span_counts_and_an_empty_one_is_unavailable(self):
        self.assertEqual(lab.parse_log(LOG, begin=22, end=30)["frames"]["frames"], 300)
        self.assertEqual(lab.parse_log(LOG, begin=60)["frames"]["source"], lab.UNAVAILABLE)
        self.assertEqual(lab.parse_log("no stamps")["frames"]["source"], lab.UNAVAILABLE)

    def test_a_missing_figure_is_unavailable_never_zero(self):
        self.assertEqual(lab.measured(None)["source"], lab.UNAVAILABLE)
        self.assertEqual(lab.measured([])["source"], lab.UNAVAILABLE)
        self.assertEqual(lab.measured(0)["source"], "detected")
        self.assertEqual(lab.series([{"vram_mb": None}], "vram_mb")["source"], lab.UNAVAILABLE)
        self.assertEqual(lab.vendor(r"PCI\VEN_1002&DEV_7480"), "AMD")
        self.assertEqual(lab.vendor(r"PCI\VEN_8086&DEV_56A0"), "Intel")
        self.assertEqual(lab.vendor(""), "other")


class Memory(unittest.TestCase):
    def test_a_steady_rise_shows_as_growth_and_a_flat_series_does_not(self):
        rising = [{"t": 10 * i, "private_mb": 1000 + 5 * i} for i in range(12)]
        flat = [{"t": 10 * i, "private_mb": 1000 + (i % 2)} for i in range(12)]
        self.assertEqual(lab.growth(rising, "private_mb")["mb_per_minute"], 30.0)
        self.assertLess(abs(lab.growth(flat, "private_mb")["mb_per_minute"]), 1.0)
        self.assertEqual(lab.growth(rising[:3], "private_mb")["source"], lab.UNAVAILABLE)


class Comparison(unittest.TestCase):
    def report(self, p99, private, drained=None):
        return {
            "scored": True, "hold_s": 180,
            "runtime": {"frames": {"p99_ms_mean_of_windows": p99}, "startup_ms": {"startup pipelines drained": drained} if drained else {}},
            "process": {"private_mb": {"max": private}},
        }

    def test_changes_past_the_tolerance_are_named_and_missing_figures_are_not_compared(self):
        rows = {r["metric"]: r for r in lab.compare_reports(self.report(36.8, 17000, 351401), self.report(39.8, 17100, 10822))}
        self.assertEqual(rows["99th percentile ms (mean of windows)"]["verdict"], "worse")
        self.assertEqual(rows["private memory MB (max)"]["verdict"], "within noise")
        self.assertEqual(rows["ms to startup pipelines drained"]["verdict"], "better")
        self.assertEqual(rows["video memory MB (max)"]["verdict"], "not comparable")


class Frames(unittest.TestCase):
    def scene(self):
        rng = np.random.default_rng(7)
        return rng.integers(40, 220, size=(360, 640, 3), dtype=np.uint8)

    def test_a_normal_frame_raises_nothing(self):
        self.assertEqual(lab.check_frame(self.scene()), [])

    def test_black_flat_magenta_torn_and_holed_frames_are_flagged(self):
        self.assertEqual(lab.check_frame(np.zeros((360, 640, 3), np.uint8)), ["black frame"])
        self.assertEqual(lab.check_frame(np.full((360, 640, 3), 128, np.uint8)), ["flat frame (one colour)"])
        magenta = self.scene()
        magenta[:120] = (255, 0, 255)
        self.assertTrue(any("magenta" in f for f in lab.check_frame(magenta)))
        torn = self.scene()
        torn[200:] = 90
        self.assertTrue(any("constant" in f for f in lab.check_frame(torn)))
        holed = self.scene()
        holed[:180, :320] = 0
        self.assertTrue(any("black blocks" in f for f in lab.check_frame(holed)))

    def test_black_before_the_first_lit_frame_is_startup_and_black_after_it_is_a_fault(self):
        import tempfile
        from PIL import Image
        with tempfile.TemporaryDirectory() as folder:
            black = np.zeros((90, 160, 3), np.uint8)
            for n, pixels in ((1, black), (2, black), (4, self.scene()), (8, black), (16, self.scene())):
                Image.fromarray(pixels).save(Path(folder) / f"frame-{n}.png")
            result = lab.check_frames(Path(folder))
            self.assertEqual(result["black_at_startup"], ["frame-1.png", "frame-2.png"])
            self.assertEqual([f["file"] for f in result["flagged"]], ["frame-8.png"])
            # Nothing but black is a fault, not a long start.
            for n in (4, 16):
                Image.fromarray(black).save(Path(folder) / f"frame-{n}.png")
            self.assertEqual(len(lab.check_frames(Path(folder))["flagged"]), 5)

    def test_one_bad_frame_between_two_good_ones_is_a_jump(self):
        self.assertEqual(lab.flicker([100, 101, 20, 100, 99]), [2])
        # A cut to another scene is not a flicker.
        self.assertEqual(lab.flicker([100, 100, 20, 20, 20]), [])


class Sets(unittest.TestCase):
    def report(self, median, p99, held=True, survived=True):
        return {"label": "x", "survived_hold": survived,
                "runtime": {"frames": {"median_ms": median, "p99_ms_mean_of_windows": p99}, "scene": {"held": held}}}

    def row(self, rows, name):
        return next(r for r in rows if r["metric"] == name)

    def test_a_figure_is_worse_only_when_the_medians_differ_and_the_ranges_are_apart(self):
        before = [self.report(25.0, 35.0), self.report(25.2, 36.0), self.report(25.1, 40.0)]
        after = [self.report(27.0, 37.0), self.report(27.3, 39.0), self.report(26.9, 38.0)]
        rows = lab.compare_sets(before, after)
        self.assertEqual(self.row(rows, "median frame ms")["verdict"], "worse")
        # The 99th percentiles overlap: the sessions' own spread covers the change.
        self.assertEqual(self.row(rows, "99th percentile ms (mean of windows)")["verdict"], "within the spread")
        self.assertEqual(self.row(lab.compare_sets(after, before), "median frame ms")["verdict"], "better")
        self.assertEqual(self.row(rows, "errors logged")["verdict"], "not comparable")

    def test_one_session_a_side_is_not_a_result(self):
        rows = lab.compare_sets([self.report(25.0, 35.0)], [self.report(30.0, 35.0)])
        self.assertEqual(self.row(rows, "median frame ms")["verdict"], "one session a side: not a result")

    def test_a_session_that_paused_or_died_is_named(self):
        self.assertEqual(lab.usable(self.report(25, 35)), [])
        self.assertEqual(len(lab.usable(self.report(25, 35, held=False, survived=False))), 2)

    def test_the_spread_of_an_even_count_takes_the_middle_two(self):
        self.assertEqual(lab.spread([4, None, 1, 3, 2]), {"median": 2.5, "min": 1, "max": 4, "n": 4})
        self.assertIsNone(lab.spread([None]))

    def test_a_variant_names_its_build_its_trace_and_its_switches(self):
        v = lab.parse_variant("new,exe=C:/b/orion.exe,trace=40,LARP_FRAME_RATE=120")
        self.assertEqual(v, {"name": "new", "set": ["LARP_FRAME_RATE=120"], "exe": "C:/b/orion.exe", "ini": None, "plan": None, "trace": 40})
        hq = lab.parse_variant("hq,ini=C:/s/hq.ini,plan=C:/s/hq.json")
        self.assertEqual((hq["ini"], hq["plan"], hq["set"]), ("C:/s/hq.ini", "C:/s/hq.json", []))
        self.assertEqual(lab.parse_variant("base"), {"name": "base", "set": [], "exe": None, "ini": None, "plan": None, "trace": None})


class MemoryModules(unittest.TestCase):
    def test_a_module_below_the_speed_its_part_number_carries_is_named(self):
        note = lab.memory_note([{"part": "F4-3600C18-8GTZRX", "mhz": 2133}, {"part": "TEAMGROUP-UD4-3000", "mhz": 2133}])
        self.assertEqual(len(note["value"]), 3)
        self.assertIn("rated 3600 MHz", note["value"][0])
        self.assertIn("rated 3000 MHz", note["value"][1])
        self.assertIn("different part numbers", note["value"][2])
        # At its rated speed, or with a part number that says nothing: no note.
        self.assertIsNone(lab.memory_note([{"part": "F4-3600C18-8GTZRX", "mhz": 3600}, {"part": "F4-3600C18-8GTZRX", "mhz": 3600}])["value"])
        self.assertIsNone(lab.memory_note([{"part": "M378A1K43CB2", "mhz": 2133}])["value"])


class NewLines(unittest.TestCase):
    def test_the_budget_the_display_and_the_scene_are_read_from_the_log(self):
        stamp = "2026-01-01T10:00:{:02d}.000000Z  INFO larp_gpu::host: "
        log = (stamp.format(1) + "start\n"
               + stamp.format(6) + lab.BUDGET + " frames=100 interval_ms=25.00 prep_ms=6.00 present_ms=1.00 list_wait_ms=2.00\n"
               + stamp.format(6) + "40.0 fps, 25.0 ms/frame (6.0 ms preparing), 4000 draws/frame; dropped\n"
               + stamp.format(11) + lab.BUDGET + " frames=300 interval_ms=25.00 prep_ms=2.00 present_ms=1.00 list_wait_ms=4.00\n"
               + stamp.format(11) + lab.SHOWN + " seconds=5.0 presents=200 refreshes=300 shown_again=100 without_a_refresh=0\n"
               + stamp.format(11) + "40.0 fps, 25.0 ms/frame (6.0 ms preparing), 90 draws/frame; dropped\n")
        r = lab.parse_log(log)
        self.assertEqual((r["frame_budget"]["prep_ms"], r["frame_budget"]["list_wait_ms"]), (3.0, 3.5))
        self.assertEqual(r["display"]["shown_again_per_thousand_presents"], 500.0)
        self.assertEqual(r["display"]["refreshes_per_second"], 60.0)
        # The second window drew a fortieth of the first: a pause.
        self.assertFalse(r["scene"]["held"])
        self.assertEqual(lab.frame_budget([])["source"], lab.UNAVAILABLE)


if __name__ == "__main__":
    unittest.main()
