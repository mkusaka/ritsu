"""Check placement, verdicts and the plan of perf/multicore/measure.py without measuring."""
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import measure
import second  # noqa: E402
import spread  # noqa: E402
from baseline import quota_stats
from defaults import Failure
from swap_checks import nearest, rates


class Swap(unittest.TestCase):
    def test_idle_sample_uses_matching_thread_sets(self):
        first = ({"1": (100, 5, 4), "2": (50, 4, 3)}, 1024)
        last = ({"1": (2_000_100, 8, 6), "2": (50, 5, 4)}, 1028)
        self.assertEqual(rates(first, last, 2), dict(cpu_ms_per_second=1, activations_per_second=2,
                                                    voluntary_per_second=1.5, rss_before_kib=1024,
                                                    rss_after_kib=1028))
        with self.assertRaises(Failure):
            rates(first, ({"1": (200, 8, 5)}, 1024), 2)
        self.assertEqual(nearest(list(reversed(range(1, 101))), .99), 99)

    def test_quota_reads_only_the_servers_cgroup(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder)
            (path / "cgroup.procs").write_text("101\n")
            (path / "cpu.stat").write_text("usage_usec 100000\nnr_periods 2\nnr_throttled 2\nthrottled_usec 10000\n")
            self.assertEqual(quota_stats(path, 101), dict(nr_periods=2, nr_throttled=2, throttled_usec=10000))
            with self.assertRaises(Failure):
                quota_stats(path, 10)


def machine(folder, sockets, each, threads):
    """The files of /sys for a machine whose second threads come after all first ones, as Linux numbers them."""
    total = sockets * each
    for cpu in range(total * threads):
        core = cpu % total
        base = Path(folder, "cpu", f"cpu{cpu}")
        (base / "topology").mkdir(parents=True)
        (base / "cache/index3").mkdir(parents=True)
        (base / "topology/thread_siblings_list").write_text(",".join(str(core + total * t) for t in range(threads)))
        (base / "cache/index3/level").write_text("3")
        (base / "cache/index3/shared_cpu_list").write_text(str(core // 8))
    for node in range(sockets):
        path = Path(folder, "node", f"node{node}")
        path.mkdir(parents=True)
        path.joinpath("cpulist").write_text(",".join(f"{node * each + total * t}-{(node + 1) * each - 1 + total * t}" for t in range(threads)))
    return measure.cores(range(total * threads), folder)


class Place(unittest.TestCase):
    def check(self, sockets, each, threads, workers):
        with tempfile.TemporaryDirectory() as folder:
            found = machine(folder, sockets, each, threads)
        self.assertEqual(len(found), sockets * each)
        server, client = measure.place(found, workers)
        core = {cpu: index for index, c in enumerate(found) for cpu in c["cpus"]}
        node = {cpu: c["node"] for c in found for cpu in c["cpus"]}
        # One thread of each core, all in one node, and no core shared with the client or the system.
        self.assertEqual(len({core[cpu] for cpu in server}), workers)
        self.assertEqual(len({node[cpu] for cpu in server}), 1)
        self.assertFalse({core[cpu] for cpu in server} & {core[cpu] for cpu in client})
        self.assertNotIn(0, {core[cpu] for cpu in (*server, *client)})
        self.assertGreaterEqual(len({core[cpu] for cpu in client}), 0.75 * workers)
        self.assertEqual(len(client), len({core[cpu] for cpu in client}) * threads)
        return server, client

    def test_large_enough(self):
        self.check(1, 17, 1, 8)
        self.check(1, 32, 2, 8)
        self.check(1, 48, 2, 16)
        self.check(1, 64, 1, 16)
        self.check(2, 24, 2, 16)
        self.check(1, 96, 1, 32)
        # The machines of Ubicloud: 30 cores, and 15 cores with two threads.
        for workers, cores in ((8, 12), (12, 17), (16, 13)):
            self.assertEqual(len(self.check(1, 30, 1, workers)[1]), cores)
        self.assertEqual(len(self.check(1, 15, 2, 8)[1]), 12)

    def test_too_small(self):
        for sockets, each, threads, workers in ((1, 1, 2, 1), (1, 14, 1, 8), (1, 28, 2, 16), (4, 8, 2, 8)):
            with self.subTest(each=each, workers=workers), self.assertRaises(measure.Small):
                self.check(sockets, each, threads, workers)

    def test_lists(self):
        self.assertEqual(measure.numbers("0-2,8,10-11"), [0, 1, 2, 8, 10, 11])
        self.assertEqual(measure.numbers(""), [])


class Verdict(unittest.TestCase):
    def table(self, ours, theirs, metric, counts=None):
        good = dict.fromkeys(range(len(ours)), 1.0)
        return {("c", 8, "a"): {metric: dict(enumerate(ours)), "counts": counts or good},
                ("c", 8, "b"): {metric: dict(enumerate(theirs)), "counts": good}}

    def judge(self, *arguments, **options):
        table = self.table(*arguments, **options)
        return measure.verdict(table, "c", 8, "a", "b", arguments[2])[0]

    def test_sides(self):
        self.assertEqual(self.judge([110] * 5, [100] * 5, "per_second"), "better")
        self.assertEqual(self.judge([110] * 5, [100] * 5, "p99_us"), "worse")
        self.assertEqual(self.judge([90] * 5, [100] * 5, "cpu_us"), "better")
        self.assertEqual(self.judge([104] * 5, [100] * 5, "per_second"), "open")
        # Four of five rounds have to agree.
        self.assertEqual(self.judge([110, 110, 110, 110, 90], [100] * 5, "per_second"), "better")
        self.assertEqual(self.judge([110, 110, 110, 90, 90], [100] * 5, "per_second"), "open")

    def test_samples_that_do_not_count(self):
        bad = {0: 1.0, 1: 0.0, 2: 0.0, 3: 0.0, 4: 1.0}
        self.assertEqual(self.judge([110] * 5, [100] * 5, "per_second", counts=bad), "no verdict")
        self.assertEqual(measure.verdict({}, "c", 8, "a", "b", "ns"), ("no verdict", None))


class Report(unittest.TestCase):
    def job(self, folder, name, ours, theirs):
        path = Path(folder, name)
        path.mkdir()
        (path / "machine.json").write_text('{"processor": "P"}')
        rows = ["cell,workers,runtime,round,metric,value"]
        for runtime, value in ((measure.CORE, ours), ("tokio", theirs), ("ritsu", 100)):
            rows += [f'"5,000/s, 64",8,{runtime},{n},{metric},{v}' for n in range(5) for metric, v in (("p99_us", value), ("cpu_us", 10), ("counts", 1))]
        (path / "samples.csv").write_text("\n".join(rows) + "\n")
        return path

    def line(self, *jobs):
        with tempfile.TemporaryDirectory() as folder:
            text = measure.report_text([self.job(folder, f"job{n}", *values) for n, values in enumerate(jobs)])
        self.assertIn("Spread between the jobs" if len(jobs) > 1 else "1 of 3 jobs", text)
        return next(line for line in text.partition("### The new core")[2].splitlines() if "p99, us" in line)

    def test_a_refused_machine_leaves_no_samples(self):
        with tempfile.TemporaryDirectory() as folder:
            (refused := Path(folder, "refused")).mkdir()
            text = measure.report_text([refused, self.job(folder, "job", 80, 100)])
        self.assertIn("better, 0.80", text)

    def test_jobs_have_to_agree(self):
        self.assertIn("better, 0.80/0.80/0.80", self.line((80, 100), (80, 100), (80, 100)))
        self.assertIn("jobs disagree, 0.80/0.80/1.20", self.line((80, 100), (80, 100), (120, 100)))
        self.assertIn("jobs disagree, 0.80/1.00/0.80", self.line((80, 100), (100, 100), (80, 100)))
        self.assertIn("better, 0.80", self.line((80, 100)))


class Itself(unittest.TestCase):
    def test_a_cell_that_cannot_repeat_itself_has_no_verdict(self):
        values = lambda v: {"cpu_us": dict.fromkeys(range(5), v), "counts": dict.fromkeys(range(5), 1)}
        for again, wanted in ((10, "better"), (11, "no verdict")):
            table = {("c", 8, measure.CORE): values(10), ("c", 8, "tokio"): values(20), ("c", 8, measure.AGAIN): values(again)}
            self.assertEqual(measure.verdict(table, "c", 8, measure.CORE, "tokio", "cpu_us")[0], wanted)


class Gains(unittest.TestCase):
    def table(self, ours, theirs, again=None, counts=1):
        values = lambda v: {"per_second": dict.fromkeys(range(5), v), "counts": dict.fromkeys(range(5), counts)}
        speeds = {measure.CORE: ours, "tokio": theirs, measure.AGAIN: again or ours}
        return {("c", w, name): values(v if w > 1 else 100) for name, v in speeds.items() for w in (1, 8)}

    def test_gain(self):
        self.assertEqual(measure.gain(self.table(700, 700), "c", 8), ("as Tokio", 1.0))
        self.assertEqual(measure.gain(self.table(800, 700), "c", 8)[0], "as Tokio")
        self.assertEqual(measure.gain(self.table(350, 700), "c", 8), ("less", 0.5))
        self.assertEqual(measure.gain(self.table(350, 700, 400), "c", 8)[0], "differs from itself")
        self.assertEqual(measure.gain(self.table(350, 700, counts=0), "c", 8)[0], "too few samples")

    def test_owner_of_a_lock(self):
        text = """@by[
    queued_spin_lock_slowpath+130
    _raw_spin_lock_irqsave+60
    ep_poll_callback+50
    sock_def_readable+70
    tcp_data_queue+100
]: 700
@by[
    __pv_queued_spin_lock_slowpath+1
    lock_sock_nested+60
    tcp_recvmsg+50
]: 200
@by[
    something_else+1
]: 5
@kernel_ns: 905
"""
        found = measure.by_owner(text)
        self.assertEqual((found["event_queue"], found["network"], found["other"], found["futex"]), (700, 200, 5, 0))

    def test_the_limit(self):
        extra = {("c", 8, measure.CORE): {"count_locks_per_reply": 3, "count_contended_per_reply": 0.01, "count_sources_contended_per_reply": 0.08,
                                          "count_offers_per_reply": 0.02, "count_withdraws_per_reply": 0.02, "trace_worker_ns_per_reply": 1000,
                                          "trace_kernel_ns_event_queue_per_reply": 60, "trace_kernel_ns_per_reply": 100}}
        text = "\n".join(measure.gain_text([(Path("job"), {}, self.table(350, 700), extra)]))
        self.assertIn("| c | 8 | 3.5 | 7.0 |  | less, 0.50 | **less** |", text)
        self.assertIn("| job | c | 8 | 1.00% | 8.00% | 6.00% | 4.00% | 0.0400, too many | sources |", text)


class Second(unittest.TestCase):
    def test_arms(self):
        machine = [{"cpus": [n, n + 15], "node": 0, "cache": ""} for n in range(15)]
        arms, client = second.arms(machine)
        self.assertEqual(arms["tokio, " + second.THREADS], ("tokio", 2, [1, 16]))
        self.assertEqual(arms["tokio, " + second.CORES], ("tokio", 2, [1, 2]))
        self.assertEqual(arms["tokio, " + second.SHARED], ("tokio", 2, [1]))
        self.assertEqual((len(arms), client), (13, [11, 12, 13, 14]))
        single = [{"cpus": [n], "node": 0, "cache": ""} for n in range(30)]
        self.assertEqual(len(second.arms(single)[0]), 9)

    def test_counters(self):
        text = "20000;;cycles:u;1;100.00;;\n<not supported>;;instructions;0;100.00;;\n30;;cpu-migrations;1;100.00;;\n"
        self.assertEqual(second.counted(text, 1000), {"cycles": 20, "cpu-migrations": 0.03})

    def test_result(self):
        def job(cost):
            values = lambda v: {"cpu_us": dict.fromkeys(range(10), v), "counts": dict.fromkeys(range(10), 1)}
            return {("L", 0, f"tokio, {second.ALONE}"): values(10), ("L", 0, f"tokio, {second.CORES}"): values(cost)}
        name = f"tokio, {second.CORES}"
        self.assertEqual(second.result([job(12), job(13), job(12)], "L", name, "cpu_us"), "1.20 more (1.20/1.30/1.20)")
        self.assertEqual(second.result([job(12), job(10), job(12)], "L", name, "cpu_us"), "1.20 open (1.20/1.00/1.20)")


class Plan(unittest.TestCase):
    def test_cells(self):
        for workers in ((1,), (1, 2, 4, 8), measure.WORKERS):
            found = measure.cells(workers, {})
            names = [(cell["name"], cell["workers"]) for cell in found]
            self.assertEqual(len(names), len(set(names)))
            # Each worker needs a connection, and Ritsu has room for 8,192 tasks on one worker.
            for cell in found:
                self.assertGreaterEqual(cell["conns"], cell["workers"])
                self.assertLess(cell["conns"], 8192)
        self.assertIn("5,000", measure.plan_text())

    def test_early_set(self):
        names = {cell["name"] for cell in measure.cells(measure.EARLY["workers"], {})} | {case[0] for case in measure.small((1,))}
        self.assertLessEqual(set(measure.EARLY["cells"]), names)

    def test_loads_that_grow(self):
        rates = {(8, "tenth"): 80_000, (8, "half"): 400_000}
        loads = {cell["name"]: cell["load"] for cell in measure.cells((8,), rates)}
        self.assertEqual(loads["a tenth of the maximum, 64 each"], "80000")
        self.assertEqual(loads["a half of the maximum, 64 each"], "400000")


class Spreading(unittest.TestCase):
    def job(self, busy=100, blocked=100, again=100, replies=100, counts=5, tokio=(150, 90)):
        """One job in which today's way and the present core have 100 of everything. Tokio has this p99 and these replies."""
        def values(p99, rate=100):
            return {"p99_us": dict.fromkeys(range(5), p99), "per_second": dict.fromkeys(range(5), rate), "counts": {n: float(n < counts) for n in range(5)}}
        table = {}
        for cell, p99 in ((spread.BUSY, busy), (spread.BLOCKED, blocked)):
            for w in spread.WORKERS:
                table |= {(cell, w, spread.PRESENT): values(100), (cell, w, "tokio"): values(*tokio), (cell, w, spread.TODAY): values(100),
                          (cell, w, spread.AGAIN): values(again), (cell, w, spread.SHORTEST): values(p99, replies)}
        return table

    def test_condition(self):
        ask = lambda *jobs: spread.condition(jobs, spread.SHORTEST)
        self.assertEqual(ask(self.job(103), self.job(90), self.job()), "yes")
        self.assertEqual(ask(self.job(104), self.job(90), self.job()), "no")
        self.assertEqual(ask(self.job(replies=96)), "no")
        self.assertEqual(ask(self.job(replies=97)), "yes")
        # The core differs from itself, or too few rounds count.
        self.assertEqual(ask(self.job(), self.job(again=104)), "no verdict")
        self.assertEqual(ask(self.job(), self.job(counts=2)), "no verdict")
        self.assertEqual(ask(), "no verdict")

    def test_the_better_one_is_the_measure(self):
        job = self.job(tokio=(90, 110))
        self.assertEqual([spread.chosen([job], 8, metric)[0] for metric in ("p99_us", "per_second")], ["tokio", "tokio"])
        self.assertEqual(spread.condition([job], spread.SHORTEST), "no")
        # Each metric has its own measure.
        job = self.job(busy=92, replies=98, tokio=(90, 90))
        self.assertEqual([spread.chosen([job], 8, metric)[0] for metric in ("p99_us", "per_second")], ["tokio", spread.PRESENT])
        self.assertEqual(spread.condition([job], spread.SHORTEST), "yes")
        # The median of the jobs decides, not one of them.
        jobs = [self.job(tokio=(p99, 90)) for p99 in (50, 120, 130)]
        self.assertEqual(spread.chosen(jobs, 8, "p99_us")[0], spread.PRESENT)
        self.assertEqual(spread.chosen([self.job(counts=2)], 8, "p99_us")[0], None)

    def test_all_started_on_one_worker(self):
        ask = lambda *jobs: spread.one_start(jobs, spread.SHORTEST)
        self.assertEqual(ask(self.job(busy=150, replies=90)), "yes")
        self.assertEqual(ask(self.job(replies=90, tokio=(150, 100))), "no")

    def test_replaces(self):
        ask = lambda *jobs: spread.replaces(jobs, spread.SHORTEST)
        self.assertEqual(ask(self.job(85), self.job(50)), "yes")
        self.assertEqual(ask(self.job(85), self.job(86)), "no")
        self.assertEqual(ask(self.job(80, blocked=104)), "no")
        self.assertEqual(ask(self.job(80, replies=97)), "no")

    def test_order_and_arms(self):
        rounds = [list(spread.order(number)) for number in range(3)]
        self.assertEqual(len(rounds[0]), len(spread.WORKERS) * (2 * len(spread.ARMS) + 1))
        self.assertEqual(sorted(rounds[0]), sorted(rounds[1]))
        self.assertNotEqual(rounds[0][0], rounds[1][0])
        self.assertIn("PROTO_SPREAD=4", spread.baseline.program("server", spread.SURPLUS))


if __name__ == "__main__":
    unittest.main()
