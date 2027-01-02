#!/usr/bin/env python3
"""Capture, qualify and check fixed-window operation costs (see docs/zero-cost-checks.md)."""
import argparse
from bisect import bisect_right
from collections import Counter, defaultdict
import contextlib
import csv
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import re
import runpy
import shlex
import shutil
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace

budgets = SimpleNamespace(**runpy.run_path(str(Path(__file__).with_name("function_budgets.py"))))
MAP = runpy.run_path(str(Path(__file__).with_name("cost-map.py")))
LSE = runpy.run_path(str(Path(__file__).with_name("lse-receipt.py")))
ROOT = MAP["ROOT"]
TABLE = Path("perf/baseline/costgate.csv")
FUNCTIONS = TABLE.with_name("costgate-functions.json")
BUDGETS = TABLE.with_name("costgate-budgets.csv")
DIST = "target/costgate"
RUST = "1.101.0"
N = 16
CORES = ("ritsu", "proto-lazy")
UNITS = ("instructions", "rmw", "syscalls", "allocations", "reallocations", "bytes")
REPEATS = 3
HOSTS = 4
HOLDOUTS = 30
WINDOW = "fixed-clock-v1"
# Only self cost: Rust call sites, Vec growth and executed atomics remain counted.
HEAP_SELF = re.compile(r"(?:__libc_)?(?:malloc|calloc|realloc|free)|_int_(?:malloc|realloc|free(?:_create_chunk|_merge_chunk|_maybe_consolidate)?)|alloc_perturb|free_perturb|unlink_chunk|tcache_init|malloc_consolidate|sysmalloc|arena_get2|new_heap|munmap_chunk")
MEMORY_SELF = re.compile(r"(?:__GI_)?(?:memcpy|memmove|memset|memcmp|bcmp)|__(?:memcpy|memmove|memset|memcmp)_(?:avx_unaligned_erms|avx2_unaligned_erms|avx2_movbe|sse2_unaligned_erms|generic|simd|sve|mops)")
LOADER_SELF = {"_dl_find_dso_for_object", "_dl_addr_inside_object"}
LEVELS = ("allow", "warn", "deny")
OPERATIONS = {
    "spawn": ("ritsu::LocalExecutor::spawn_local",),
    "wake": ("ritsu::coop::yield_now",),
    "lock": ("ritsu::sync::Mutex::lock",),
    "channel": ("ritsu::channel::mpsc::Sender::send", "ritsu::channel::mpsc::Receiver::recv"),
    "h1-first-1": ("ritsu_http::ServerConnection::new", "ritsu_http::ServerConnection::run", "ritsu_http::Exchange::respond"),
    "h1-first-10": (), "h1-first-body": ("ritsu_http::Exchange::read",),
    "h1-reuse-1": (), "h1-reuse-10": (), "h1-reuse-body": (),
    "h2-stream": ("ritsu_http_proto::h2::frame::Codec::receive", "ritsu_http_proto::h2::streams::Streams::receive",
                  "ritsu_http_proto::h2::streams::Streams::commit", "ritsu_http_proto::h2::frame::Codec::send"),
    "ws-message": ("ritsu_ws::WebSocket::recv", "ritsu_ws::WebSocket::send"),
    "tls-record": ("ritsu_tls::TlsStream::read", "ritsu_tls::TlsStream::write", "ritsu_tls::TlsStream::flush"),
    "timer-arm": ("ritsu::time::Timer::after",), "timer-cancel": (), "timer-fire": ("ritsu::time::TestClock::advance",),
    "select": ("ritsu::future::select",), "join": ("ritsu::future::join",),
    "timeout": ("ritsu::time::timeout",), "file-read": ("ritsu::fs::FileSystem::read",),
    "semaphore": ("ritsu::sync::Semaphore::acquire",),
    "notify": ("ritsu::sync::Notify::notified", "ritsu::sync::Notify::notify_one"),
    "broadcast": ("ritsu::channel::broadcast::Sender::send", "ritsu::channel::broadcast::Receiver::recv"),
    "echo-script": ("ritsu::io::Transfer::read_exact", "ritsu::io::Transfer::write_all"),
}
CONTROLS = {"channel": "rmw", "join": "allocations", "echo-script": "syscalls", "notify": "rmw"}
FIELDS = ("architecture", "compiler", "operation", "core", "unit", "value", "tolerance", "level", "atomic_mode")


def run(*args, **kwargs):
    return subprocess.run(args, check=True, text=True, cwd=ROOT, **kwargs)


def text(*args, **kwargs):
    return run(*args, stdout=subprocess.PIPE, **kwargs).stdout.strip()


def dump(path, data):
    with path.open("w") as file:
        json.dump(data, file, sort_keys=True, separators=(",", ":"))
        file.write("\n")


def load(path):
    return json.loads(path.read_text())


def syscall_window(lines, frame=None, stacks=None):
    active = ended = False
    calls, pending = Counter(), set()
    stack = None
    for line in lines:
        if line.startswith(" > ") and frame is not None:
            if stack is not None:
                stack.append(frame(line))
            continue
        if stack is not None:
            stacks[tuple(stack)] += 1
            stack = None
        pid = re.match(r"^\s*(\d+)\s+", line)
        tid = pid[1] if pid else ""
        line = line[pid.end():] if pid else line
        if re.match(r'^write\(1, "costgate:start\\n"', line):
            if active or ended:
                raise ValueError("duplicate syscall window")
            active = True
        elif re.match(r'^write\(1, "costgate:end\\n"', line):
            if not active:
                raise ValueError("syscall window ended before it started")
            active, ended = False, True
        elif active:
            if name := re.match(r"(\w+)\(", line):
                calls[name[1]] += 1  # The opening line of a resumed call counts once.
                if frame is not None:
                    if line.rstrip().endswith("<unfinished ...>"):
                        pending.add(tid)
                    else:
                        stack = []
            elif line.startswith("<... ") and tid in pending:
                pending.remove(tid)
                stack = []
            elif not line.startswith(("<... ", "+++ ", "--- ")):
                raise ValueError(f"unrecognized syscall record: {line.rstrip()}")
    if not ended or active:
        raise ValueError("no complete syscall window")
    return calls


def strace_frames(binary, code):
    if "stack-trace" not in text("strace", "-V"):
        print("strace has no stack support; syscall budgets use only whole-window bounds", flush=True)
        return None
    return frame_decoder(text("objdump", "-h", binary).splitlines(), code)


def frame_decoder(headers, code):
    sections = [tuple(int(x, 16) for x in match.groups()) for line in headers
                if (match := re.match(r"\s*\d+\s+\S+\s+([0-9a-f]+)\s+([0-9a-f]+)\s+[0-9a-f]+\s+([0-9a-f]+)\s+2\*\*", line))]
    entries = sorted(code)

    def decode(line):
        match = re.fullmatch(r" > (/[^(]+)\([^\n]*\) \[0x([0-9a-f]+)\]\s*", line)
        if not match:
            return None  # Explicit unwind error or an unrecognized frame.
        if Path(match[1]).name != "cost-work":
            return ""  # Known non-executable frame, not an unknown executable name.
        offset = int(match[2], 16)
        # libunwind reports file offsets; libdw can report a fixed ELF's virtual address.
        candidates = {offset + vma - start for size, vma, start in sections if start <= offset < start + size}
        if any(vma <= offset < vma + size for size, vma, _ in sections):
            candidates.add(offset)
        names = set()
        for address in candidates:
            i = bisect_right(entries, address) - 1
            if i >= 0:
                name, body = code[entries[i]]
                if address <= max(body) + 15:
                    names.add(MAP["HASH"].sub("", name))
        return names.pop() if len(names) == 1 else None

    return decode


def split_instructions(profile):
    gated, report = {}, {}
    for symbol, count in profile.items():
        obj, _, name = symbol.partition("] ")
        name = re.sub(r"\.(?:part|isra|constprop)\.\d+$", "", name.split("@", 1)[0])
        addresses = obj == "[libc.so.6" and (HEAP_SELF.fullmatch(name) or MEMORY_SELF.fullmatch(name))
        loader = obj.startswith("[ld-linux-") and name in LOADER_SELF
        if addresses or loader:
            report[symbol] = count
        else:
            gated[symbol] = count
    return gated, report


def capture(binary, counted, code, scratch, op, core, phase, control=False, *, functions=False, frame=None, timing=None):
    cg, trace = scratch / "callgrind", scratch / "strace"
    env = os.environ | {"COST_GATE_FILE": str(scratch / "input"), "COST_GATE_CONTROL": op if control else "",
                        "COST_GATE_PHASE": phase}

    def once(command, program, size):
        result = text(*command, program, core, "gate-" + op, str(size), env=env, timeout=45)
        lines = result.splitlines()
        if lines[-1:] != [f"ok,{core},gate-{op},{size}"] or lines.count(f"clock,{phase},500000000") != 1:
            raise ValueError(f"no completion or fixed-clock receipt for {core}/{op}")
        return lines

    def counts(size):
        edges = {} if functions else None
        stacks = Counter()
        once(("valgrind", "-q", "--tool=callgrind", "--collect-atstart=no", "--toggle-collect=*gate_window*",
              "--dump-instr=yes", "--error-exitcode=97", f"--callgrind-out-file={cg}"), binary, size)
        start = time.monotonic()
        with cg.open() as lines:
            own, _, atomic, _ = MAP["callgrind"](lines, code, edges=edges)
        if functions and timing is not None:
            timing["parse"] += time.monotonic() - start
        def name(index):
            return MAP["HASH"].sub("", code[index][0] if isinstance(index, int) else index)
        profiles = {}
        for unit, events in (("instructions", own), ("rmw", atomic)):
            by_name = Counter()
            for index, count in events.items():
                if count:
                    by_name[name(index)] += count
            profiles[unit] = by_name
        profiles["instructions"], profiles["report_only_ir"] = split_instructions(profiles["instructions"])
        trace_args = ("-k",) if frame else ()
        start = time.monotonic()
        once(("strace", "-fq", *trace_args, "-o", trace), binary, size)
        with trace.open() as lines:
            calls = syscall_window(lines, frame, stacks)
        if frame and timing is not None:
            timing["trace"] += time.monotonic() - start
        profiles["syscalls"] = calls
        values = {unit: sum(parts.values()) for unit, parts in profiles.items() if unit in UNITS}
        for line in once((), counted, size):
            if line.startswith("count,"):
                _, unit, amount = line.split(",")
                values[unit] = int(amount)
        if values.keys() != set(UNITS):
            raise ValueError(f"incomplete measurement for {core}/{op}")
        if functions:
            start = time.monotonic()
            profiles["function_windows"] = [budgets.window(values, own, atomic, edges, name, stacks)]
            if timing is not None:
                timing["join"] += time.monotonic() - start
        return values, profiles

    if not op.startswith("h1-reuse-"):
        return counts(N)
    before, old = counts(N)
    after, new = counts(2 * N)
    return ({unit: after[unit] - before[unit] for unit in UNITS},
            {unit: old[unit] + new[unit] if unit == "function_windows" else
             {name: count for name in new[unit].keys() | old[unit].keys()
              if (count := new[unit].get(name, 0) - old[unit].get(name, 0))}
             for unit in new})


def sample(options, *, root=ROOT, compiler=RUST, revision=None):
    start = time.monotonic()
    arch = platform.machine()
    if platform.system() != "Linux" or arch not in ("x86_64", "aarch64"):
        raise ValueError("costgate needs Linux x86-64 or ARM64 with Valgrind, binutils and strace")
    os.environ["COST_TOOLCHAIN"] = compiler
    work = root / DIST
    binary = MAP["build"](root, work, gate=True)
    plain = binary.parent / "plain" / binary.name
    plain.parent.mkdir(exist_ok=True)
    # Both builds share their Cargo cache, but Callgrind must not count the instrumented allocator.
    plain.unlink(missing_ok=True)
    os.link(binary, plain)
    counted_build = MAP["build"](root, work, counted=True, gate=True)
    mode = "n/a"
    if arch == "aarch64":
        states = [LSE["receipt"](exe) for exe in (plain, counted_build)]
        LSE["require_match"](states)
        mode = states[0]
        print(f"ARM64 native outlined-atomic dispatch: {mode}")
    code = MAP["disassemble"](text("objdump", "-dw", "--no-show-raw-insn", "--demangle=rust", plain).splitlines())
    policy = getattr(options, "budget_rows", ())
    all_functions = getattr(options, "function_windows", False)
    cells = {(r["operation"], r["core"]) for r in policy}
    syscells = {(r["operation"], r["core"]) for r in policy if r["cost"] == "syscalls"}
    start_frames = time.monotonic()
    frames = strace_frames(plain, code) if all_functions or syscells else None
    symbol_seconds = time.monotonic() - start_frames if frames else 0
    def digest(exe):
        with exe.open("rb") as file:
            return hashlib.file_digest(file, "sha256").hexdigest()
    assert text("rustc", f"+{compiler}", "--version").split()[1] == compiler
    result = dict(architecture=arch, compiler=compiler, n=N, revision=revision or text("git", "rev-parse", "HEAD"),
                  boot=Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
                  github=os.getenv("GITHUB_ACTIONS") == "true", host=text("lscpu"),
                  digest=digest(plain), counted_digest=digest(counted_build), atomic_mode=mode, window=WINDOW,
                  callgrind=text("valgrind", "--version"), libc=text("getconf", "GNU_LIBC_VERSION"), rounds=[], launches=[])
    ops = options.operation or list(OPERATIONS)
    with tempfile.TemporaryDirectory(dir=work) as tmp:
        scratch = Path(tmp)
        (scratch / "input").write_bytes(b"test")
        for round_num in range(options.repeats + options.validate):
            timing = Counter(symbols=symbol_seconds) if frames else Counter()
            round_start = time.monotonic()
            phase = ("before", "after")[round_num % 2]
            result["launches"].append(dict(started_ns=time.time_ns(), phase=phase))
            round_ = {}
            for op in ops:
                for core in CORES:
                    values, profiles = capture(plain, counted_build, code, scratch, op, core, phase,
                                               functions=all_functions or (op, core) in cells,
                                               frame=frames if all_functions or (op, core) in syscells else None,
                                               timing=timing)
                    round_[f"{op}/{core}"] = [values, profiles]
            result["rounds"].append(round_)
            if round_num == 0:
                result["cold_seconds"] = round(time.monotonic() - start, 2)
            print(f"counted round {round_num + 1} in {time.monotonic() - round_start:.1f}s", flush=True)
            if timing:
                print(f"  function preparation upper bound (includes existing trace and parse work): {timing.total():.3f}s", flush=True)
        result["controls"] = {op: capture(plain, counted_build, code, scratch, op, CORES[0], "after", True)
                              for op in CONTROLS if options.controls and op in ops}
    result["calibration_rounds"] = options.repeats
    result["seconds"] = round(time.monotonic() - start, 2)
    return result


def compare(options):
    """Use one fixture and checkout path; never compare against the limit ledger."""
    arm = platform.machine() == "aarch64"
    compiler = LSE["COMPARE_RUST"] if arm else RUST
    fixture = MAP["MANIFEST"].parent / "src/cost_gate.rs"
    receipts = []
    with tempfile.TemporaryDirectory(prefix="costgate-pair-") as directory:
        root = Path(directory) / "source"
        for ref in options.revisions:
            revision = MAP["archived"](ref, root, extra=(fixture,))
            receipts.append(sample(options, root=root, compiler=compiler, revision=revision))
            # An older archived mtime must not make Cargo reuse the other revision's code.
            shutil.rmtree(root)
    base, head = receipts
    if arm:
        LSE["require_match"]([base["atomic_mode"], head["atomic_mode"]])
    print(f"{base['revision']} -> {head['revision']} ({compiler}, {head['atomic_mode']}; per {N})")
    for i, (left, right) in enumerate(zip(base["rounds"], head["rounds"], strict=True), 1):
        for name, (values, _) in right.items():
            deltas = ", ".join(f"{u} {values[u] - left[name][0][u]:+d}" for u in UNITS)
            print(f"round {i} {name}: {deltas}")
    if options.out:
        options.out.parent.mkdir(parents=True, exist_ok=True)
        dump(options.out, {"base": base, "head": head})


def key(arch, compiler, operation, core, unit):
    return arch, compiler, operation, core, unit


def rowkey(row):
    return tuple(row[field] for field in FIELDS[:5])


def rows(lines):
    items = {}
    reader = csv.DictReader(lines)
    if tuple(reader.fieldnames or ()) not in (FIELDS, FIELDS[:-1]):
        raise ValueError("invalid costgate ledger header")
    for row in reader:
        k = rowkey(row)
        mode = row.setdefault("atomic_mode", "unobserved" if k[0] == "aarch64" else "n/a")
        if (k[0] == "aarch64" and mode not in ("on", "off") and (mode != "unobserved" or row["level"] != "allow")
                or k[0] != "aarch64" and mode != "n/a"):
            raise ValueError(f"invalid ledger atomic mode: {row}")
        if (k in items or None in row or row["level"] not in LEVELS or k[2] not in OPERATIONS
                or k[3] not in CORES or k[4] not in UNITS or any(int(row[f]) < 0 for f in ("value", "tolerance"))):
            raise ValueError(f"invalid ledger row: {row}")
        items[k] = row
    return items


def current_table():
    with (ROOT / TABLE).open() as file:
        return rows(file)


def profile_key(k):
    return "/".join(k)


def can_deny(op, core, unit, spread):
    # The file helper can race with the root about whether to park.
    return (core == CORES[0] and spread == 0
            and not (op == "file-read" and unit in ("instructions", "rmw", "syscalls")))


def calibrate(receipts):
    grouped = defaultdict(list)
    for item in receipts:
        if not item["github"] or item["n"] != N or item["compiler"] != RUST or item.get("window") != WINDOW:
            raise ValueError("qualification needs fixed-clock hosted Linux receipts from pinned official Rust")
        grouped[item["architecture"]].append(item)
    if "x86_64" not in grouped:
        raise ValueError("qualify x86-64 first")
    table, profiles = {}, {}
    for arch, hosts in grouped.items():
        mode = "n/a"
        if arch == "aarch64":
            states = [h.get("atomic_mode", "unobserved") for h in hosts]
            LSE["require_match"](states)
            mode = states[0]
        if len({h["boot"] for h in hosts}) < HOSTS or len({h["boot"] for h in hosts}) != len(hosts):
            raise ValueError(f"{arch}: need at least {HOSTS} distinct runner boots")
        for field in ("revision", "compiler", "callgrind", "libc", "digest", "counted_digest"):
            if len({h[field] for h in hosts}) != 1:
                raise ValueError(f"{arch}: mixed {field} across runners")
        for host in hosts:
            if host["calibration_rounds"] < REPEATS or len(host["rounds"]) < host["calibration_rounds"]:
                raise ValueError(f"{arch}: need {REPEATS} calibration rounds per host")
        for op in OPERATIONS:
            for core in CORES:
                cases = [r[f"{op}/{core}"] for h in hosts for r in h["rounds"][:h["calibration_rounds"]]]
                for unit in UNITS:
                    k = key(arch, RUST, op, core, unit)
                    best = min(cases, key=lambda r: r[0][unit])
                    value = best[0][unit]
                    spread = max(counts[unit] for counts, _ in cases) - value
                    if value < 0:
                        print(f"inconclusive [warn] {profile_key(k)}: negative window slope ({value}, spread {spread})")
                        continue
                    level = "deny" if can_deny(op, core, unit, spread) else "allow"
                    table[k] = dict(zip(FIELDS, (*k, value, spread, level, mode), strict=True))
                    if unit in best[1] and core == CORES[0]:
                        profiles[profile_key(k)] = best[1][unit]
    return table, profiles


def limits_reason(before, after):
    """A lower value must not disguise a higher ceiling or a disabled rule."""
    for k, old in before.items():
        if old["level"] == "allow":
            continue  # A report-only observation is not a ceiling.
        new = after.get(k)
        if (new is None or int(new["value"]) > int(old["value"])
                or int(new["value"]) + int(new["tolerance"]) > int(old["value"]) + int(old["tolerance"])
                or LEVELS.index(new["level"]) < LEVELS.index(old["level"])):
            yield profile_key(k)


def function_limits_reason(before, after):
    for k, old in before.items():
        new = after.get(k)
        if old["level"] != "allow" and (new is None or int(new["at_most"]) > int(old["at_most"])
                or LEVELS.index(new["level"]) < LEVELS.index(old["level"]) or new["expected"] != old["expected"]):
            yield profile_key(k)


def history(base, path=TABLE):
    if not base:
        return
    for sha in text("git", "rev-list", "--full-history", f"{base}..HEAD", "--", path).splitlines():
        def at(ref):
            if subprocess.run(["git", "cat-file", "-e", f"{ref}:{path}"], cwd=ROOT, stderr=subprocess.DEVNULL).returncode:
                return {}
            lines = text("git", "show", f"{ref}:{path}").splitlines()
            return rows(lines) if path == TABLE else {budgets.policy_key(row): row for row in budgets.rows(lines, OPERATIONS, CORES)}
        parents = text("git", "show", "-s", "--format=%P", sha).split()
        after = at(sha)
        # An ordinary merge merely carries a previously reviewed parent value.
        # A new effective raise relative to every parent needs its own reason.
        reason = limits_reason if path == TABLE else function_limits_reason
        raises = [set(reason(at(parent), after)) for parent in parents]
        raised = sorted(set.intersection(*raises)) if raises else []
        if raised and not re.search(r"^Cost-Reason: \S.*\S", text("git", "show", "-s", "--format=%B", sha), re.M):
            raise ValueError(f"{sha} raised or disabled {', '.join(raised)} without a Cost-Reason: trailer")


def write_table(table, profiles):
    with (ROOT / TABLE).open("w", newline="") as file:
        writer = csv.DictWriter(file, FIELDS, lineterminator="\n")
        writer.writeheader()
        writer.writerows(row for _, row in sorted(table.items()))
    # A change to one bucket need not rewrite all of the other profiles in a diff.
    lines = [f"{json.dumps(k)}:{json.dumps(v, sort_keys=True, separators=(',', ':'))}"
             for k, v in sorted(profiles.items())]
    (ROOT / FUNCTIONS).write_text("{\n" + ",\n".join(lines) + "\n}\n")


def check_round(arch, compiler, measured, table, profiles, *, quiet=False, lowered=None, overrides=None, base=None):
    failure = False
    for k, row in sorted(table.items()):
        row_arch, row_compiler, op, core, unit = k
        if (arch, compiler) != (row_arch, row_compiler) or row.get("atomic_mode") == "unobserved":
            continue
        level = (overrides or {}).get(op, (overrides or {}).get("", row["level"]))
        label = f"{op}/{core}/{unit}"
        old, tolerance = int(row["value"]), int(row["tolerance"])
        case = measured.get(f"{op}/{core}")
        value = case[0].get(unit) if case else None
        if value is None or value < 0:
            status = "not found" if value is None else "inconclusive"
            print(f"{status} [{level}] {label}: {value}; recorded {old} + {tolerance}")
            failure |= level == "deny"
        elif value > old + tolerance:
            if level != "allow":
                failure |= level == "deny"
                print(f"over [{level}] {label}: old {old}, new {value}, difference {value - old:+d}, tolerance {tolerance} (per {N})")
                diagnostic = "rmw" if unit == "rmw" else "instructions"
                names = print_growth(diagnostic, profiles.get(profile_key((*k[:-1], diagnostic))), case[1].get(diagnostic))
                if unit == "syscalls":
                    print_growth(unit, profiles.get(profile_key(k)), case[1].get(unit))
                args = ["python3", "scripts/ir-debug.py", "--costgate", "--toolchain", compiler]
                if base:
                    args += ["--against", base]
                args += ["--", names[0]] if names else ["--list"]
                print("  inspect: " + shlex.join(args))
                print("  accept after qualification: python3 perf/costgate.py record target/costgate/receipts --update --reason 'explain the extra work'")
        elif value < old - tolerance and level != "allow":
            lower = row | {"value": value}
            print("lower: " + ",".join(str(lower[f]) for f in FIELDS))
            if lowered is not None:
                lowered[k] = (lower, case[1].get(unit))
        elif not quiet and level != "allow":
            print(f"pass [{level}] {label}: {value} <= {old} + {tolerance}")
    return failure


def print_growth(unit, before, after):
    if before is None or after is None:
        print(f"  {unit}: attribution unavailable")
        return []
    growth = sorted(((after.get(fn, 0) - before.get(fn, 0), fn) for fn in before.keys() | after.keys()), reverse=True)
    print(f"  most {unit} growth: " + (", ".join(f"{fn} +{delta}" for delta, fn in growth[:5] if delta > 0) or "none attributed"))
    return [fn for delta, fn in growth if delta > 0 and not fn.startswith("[")]


def verify(arch, hosts, table, profiles):
    controls = {op: values for item in hosts for op, values in item["controls"].items()}
    for op, unit in CONTROLS.items():
        if arch == "x86_64" or unit in ("allocations", "syscalls"):
            k = key(arch, RUST, op, CORES[0], unit)
            row = table[k]
            value = controls[op][0][unit]
            if not check_round(arch, RUST, {f"{op}/ritsu": controls[op]}, {k: row}, profiles, quiet=True):
                raise ValueError(f"control not caught: {op}/{unit} = {value}; {row}")
            print(f"{arch} control caught: {op}/{unit} = {value}")
    trials = [round_ for item in hosts for round_ in item["rounds"][item["calibration_rounds"]:]]
    launches = [entry for item in hosts for entry in item["launches"][item["calibration_rounds"]:]]
    phases = Counter(entry["phase"] for entry in launches)
    if (len(trials) != len(launches) or len({entry["started_ns"] for entry in launches}) < HOLDOUTS
            or set(phases) != {"before", "after"} or min(phases.values()) < HOLDOUTS // 2):
        raise ValueError(f"{arch}: need {HOLDOUTS} independently started held-outs across the two clock phases")
    misses = []
    for trial in trials:
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            failed = check_round(arch, RUST, trial, table, profiles, quiet=True)
        if failed or output.getvalue():
            misses.append(output.getvalue().strip())
    if misses:
        return misses
    print(f"{arch}: {len(trials)} unchanged held-out runs checked")
    return []


def qualify_arm(hosts, table):
    for op in OPERATIONS:
        cases = [r[f"{op}/ritsu"][0] for host in hosts for r in host["rounds"]]
        ranges = {unit: (min(c[unit] for c in cases), max(c[unit] for c in cases)) for unit in UNITS}
        varied = {unit for unit, (low, high) in ranges.items() if low != high}
        # One unstable atomic route also makes the operation's instruction total unfit for a gate.
        cpu = {"instructions", "rmw"}
        if varied & cpu:
            varied |= cpu
        for unit in UNITS:
            k = key("aarch64", RUST, op, "ritsu", unit)
            if unit in varied and k in table:
                table[k]["level"] = "allow"
            if k not in table or table[k]["level"] == "allow":
                low, high = ranges[unit]
                print(f"report only [allow] aarch64/{op}/{unit}: observed {low} to {high} per {N}")


def qualify_arches(receipts, table, profiles):
    for arch in ("x86_64", "aarch64"):
        hosts = [item for item in receipts if item["architecture"] == arch]
        if not hosts:
            continue
        if arch == "aarch64":
            qualify_arm(hosts, table)
        misses = verify(arch, hosts, table, profiles)
        if misses:
            raise ValueError(f"{arch}: {len(misses)} unchanged held-out runs were not silent:\n" + "\n".join(misses))


def record(options):
    receipts = [load(path) for path in sorted(options.receipts.rglob("sample.json"))]
    table, profiles = calibrate(receipts)
    qualify_arches(receipts, table, profiles)
    previous = current_table()
    match_modes({row["atomic_mode"] for k, row in table.items() if k[0] == "aarch64"}, previous)
    # Requalifying one architecture does not delete the other.
    arches = {item["architecture"] for item in receipts}
    table |= {k: row for k, row in previous.items() if k[0] not in arches}
    profiles |= {k: v for k, v in load(ROOT / FUNCTIONS).items() if k.split("/", 1)[0] not in arches}
    gated = {profile_key(k[:-1]) for k, row in table.items() if row["level"] != "allow"}
    profiles = {k: v for k, v in profiles.items() if k.rsplit("/", 1)[0] in gated}
    lost = [profile_key(k) for k, row in previous.items() if k[0] == "x86_64" and row["level"] == "deny"
            and table.get(k, {}).get("level") != "deny"]
    if lost:
        raise ValueError(f"previously gated x86-64 costs failed to repeat: {', '.join(lost)}")
    raised = list(limits_reason(previous, table))
    if raised and not options.reason.strip():
        raise ValueError(f"need --reason and a Cost-Reason: commit trailer for {', '.join(raised)}")
    if options.update:
        write_table(table, profiles)
    print(f"{'wrote' if options.update else 'qualified'} {len(table)} rows, {sum(r['level'] == 'deny' for r in table.values())} deny")


def match_modes(states, table):
    if states:
        stored = {row["atomic_mode"] for k, row in table.items()
                  if k[0] == "aarch64" and row["atomic_mode"] != "unobserved"}
        LSE["require_match"](sorted(states | stored))


def inventory(path):
    """Use the stable rustdoc inventory; include inherent methods and visible trait methods."""
    recorded = {k[2] for k in current_table() if k[3] == CORES[0]}
    covered = {symbol for op in recorded for symbol in OPERATIONS[op]}
    for crate in ("ritsu", "ritsu_http", "ritsu_http_proto", "ritsu_tls", "ritsu_ws", "ritsu_compat"):
        if not (path / crate / "all.html").is_file():
            raise ValueError(f"missing rustdoc inventory for {crate}")
        for html in sorted((path / crate).rglob("*.html")):
            kind, _, name = html.stem.partition(".")
            prefix = "::".join((*html.relative_to(path).parent.parts, name))
            if kind == "fn" and prefix not in covered:
                print(f"not found [allow] {prefix}")
            if kind not in ("struct", "enum", "trait", "union"):
                continue
            sections = html.read_text().split('id="blanket-implementations"', 1)[0]
            for method in sorted(set(re.findall(r'\bid="(?:tymethod|method)\.([\w]+)"', sections))):
                if (symbol := f"{prefix}::{method}") not in covered:
                    print(f"not found [allow] {symbol}")


def function_rows():
    return list(budgets.rows((ROOT / BUDGETS).read_text().splitlines(), OPERATIONS, CORES)) if (ROOT / BUDGETS).exists() else []


def function_receipt(path):
    data = load(path)
    if (data["compiler"] != RUST or data["n"] != N or data["window"] != WINDOW
            or data["architecture"] not in ("x86_64", "aarch64") or not data["rounds"]):
        raise ValueError(f"not a pinned costgate receipt: {path}")
    return data


def budget_commands(opts):
    data = [function_receipt(path) for path in opts.receipts]
    if opts.command == "budget-check":
        baseline = function_receipt(opts.budget_baseline) if opts.budget_baseline else None
        if baseline and (baseline["architecture"], baseline["atomic_mode"]) != (data[0]["architecture"], data[0]["atomic_mode"]):
            raise ValueError("function baseline needs the same architecture and atomic mode")
        policies = [r for r in function_rows() if not opts.operation or r["operation"] in opts.operation]
        failed = [budgets.check(policies, measured, N, RUST, arch=data[0]["architecture"],
                                baseline=baseline["rounds"][0] if baseline else None, quiet=opts.quiet)
                  for measured in data[0]["rounds"]]
        return int(any(failed))
    def windows(cell):
        values, profiles = cell
        if "function_windows" in profiles:
            return profiles["function_windows"]
        return budgets.legacy_window(values, profiles) if opts.historical else []

    rounds = [r for receipt in data for r in receipt["rounds"]]
    if opts.command == "budget-propose":
        budget_rounds = [{k: (v, p | {"function_windows": captures}) for k, (v, p) in r.items()
                          if (captures := windows((v, p)))} for r in rounds]
        budgets.write(sys.stdout, budgets.propose(budget_rounds, N, operation=opts.operation, core=opts.core,
                                                   function=opts.function, instances=opts.instances, cost=opts.cost,
                                                   scope=opts.scope, limit=opts.top))
        return 0
    existing = function_rows()
    with opts.proposals.open() as file:
        incoming = list(budgets.rows(file, OPERATIONS, CORES))
    if not incoming or not opts.reason.strip():
        raise ValueError("need reviewed proposals and a reason")
    edited = [r | {"reason": opts.reason} for r in incoming]
    for row in edited:
        cell = f'{row["operation"]}/{row["core"]}'
        qualified, revisions, binaries, phases = (defaultdict(set) for _ in range(4))
        reference = defaultdict(Counter)
        for receipt in data:
            arch = receipt["architecture"]
            for launch, measured in zip(receipt["launches"], receipt["rounds"], strict=True):
                captures = windows(measured.get(cell, ({}, {})))
                results = budgets.measure(row, captures, N)
                if any(result[0] != "pass" for result in results):
                    raise ValueError(f"{arch}: proposal did not pass {cell}/{row['function']} in an unchanged window: {results}")
                for _, _, _, callers in results:
                    reference[arch] |= callers
                if receipt["github"] and not any(w.get("legacy") for w in captures):
                    qualified[arch].add((receipt["boot"], launch["started_ns"]))
                    revisions[arch].add(receipt["revision"])
                    binaries[arch].add((receipt["digest"], receipt["counted_digest"], receipt["atomic_mode"]))
                    phases[arch].add(launch["phase"])
        if row["level"] == "deny" and (any(len(qualified[arch]) < 10 or len(binaries[arch]) != 1
                                            or phases[arch] != {"before", "after"} for arch in ("x86_64", "aarch64"))
                                        or len(revisions["x86_64"] | revisions["aarch64"]) != 1):
            raise ValueError("deny needs ten passing windows on each hosted architecture from one unchanged revision")
        row["caller_ir"] = json.dumps(reference, sort_keys=True, separators=(",", ":"))
    final = {budgets.policy_key(r): r for r in [*existing, *edited]}
    output = io.StringIO()
    budgets.write(output, (final[k] for k in sorted(final)))
    list(budgets.rows(output.getvalue().splitlines(), OPERATIONS, CORES))
    (ROOT / BUDGETS).write_text(output.getvalue())
    print(f"recorded {len(edited)} reviewed function policies")
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    for name in ("sample", "check", "compare"):
        cmd = commands.add_parser(name)
        cmd.add_argument("--operation", choices=OPERATIONS, action="append")
        cmd.add_argument("--out", type=Path)
        cmd.add_argument("--repeats", type=int, default=1)
        cmd.add_argument("--validate", type=int, default=0)
        cmd.add_argument("--controls", action="store_true")
    commands.choices["compare"].add_argument("revisions", nargs=2, metavar="REV")
    check = commands.choices["check"]
    check.add_argument("--base", help="check that each limit raise has a commit trailer")
    check.add_argument("--quiet", action="store_true")
    check.add_argument("--update", action="store_true", help="write improvements without raising limits")
    check.add_argument("--budget-baseline", type=Path, help="paired prior receipt for caller growth")
    commands.choices["sample"].add_argument("--function-windows", action="store_true",
                                           help="collect function receipts for all selected cells")
    for name in ("budget-propose", "budget-record", "budget-check"):
        cmd = commands.add_parser(name)
        cmd.add_argument("receipts", nargs="+" if name != "budget-check" else 1, type=Path)
        if name != "budget-check":
            cmd.add_argument("--historical", action="store_true", help="use prior self maps for advisory proposals only")
        if name == "budget-propose":
            cmd.add_argument("--operation", choices=OPERATIONS)
            cmd.add_argument("--core", choices=CORES)
            cmd.add_argument("--function", help="review one named promise, including zero-cost candidates")
            cmd.add_argument("--instances", choices=("exact", "each", "sum"), default="exact")
            cmd.add_argument("--scope", choices=("self", "inclusive"))
            cmd.add_argument("--cost", choices=budgets.COSTS)
            cmd.add_argument("--top", type=int, choices=range(1, 11), default=3)
        elif name == "budget-record":
            cmd.add_argument("--proposals", required=True, type=Path)
            cmd.add_argument("--reason", required=True)
        else:
            cmd.add_argument("--budget-baseline", type=Path)
            cmd.add_argument("--operation", choices=OPERATIONS, action="append")
            cmd.add_argument("--quiet", action="store_true")
    check.add_argument("--level", action="append", default=[], metavar="[OPERATION=]LEVEL")
    qualify = commands.add_parser("record")
    qualify.add_argument("receipts", type=Path)
    qualify.add_argument("--update", action="store_true")
    qualify.add_argument("--reason", default="")
    commands.add_parser("inventory").add_argument("doc", type=Path)
    opts = parser.parse_args()
    if opts.command.startswith("budget-"):
        return budget_commands(opts)
    if opts.command == "inventory":
        inventory(opts.doc)
        return 0
    if opts.command == "record":
        record(opts)
        return 0
    if opts.repeats < 1 or opts.validate < 0:
        parser.error("need positive repeats and nonnegative validation runs")
    if opts.command == "compare":
        compare(opts)
        return 0
    opts.budget_rows = [row for row in function_rows() if not opts.operation or row["operation"] in opts.operation]
    if opts.command == "check":
        history(opts.base)
        history(opts.base, BUDGETS)
        table = current_table()
        profiles = load(ROOT / FUNCTIONS)
        if opts.operation:
            table = {k: row for k, row in table.items() if k[2] in opts.operation}
        ordered = {}
        # Same precedence as prof-assert: command line over environment, named over global within each source.
        for entries in (os.getenv("PROF_ASSERT_LEVEL", "").split(","), opts.level):
            override = {}
            for item in filter(None, entries):
                op, _, level = item.rpartition("=")
                if level not in LEVELS or op and op not in OPERATIONS:
                    parser.error(f"invalid level override: {item}")
                override[op] = level
            if "" in override:
                ordered.clear()
            ordered.update(override)
        if opts.update and (opts.operation or opts.repeats != 1 or opts.validate or opts.controls or ordered):
            parser.error("--update requires one unfiltered, unchanged suite run")
    found = sample(opts)
    if opts.out:
        opts.out.parent.mkdir(parents=True, exist_ok=True)
        dump(opts.out, found)
    if opts.command == "sample":
        return 0
    failed, lowered = False, {}
    arch, compiler = found["architecture"], found["compiler"]
    if arch == "aarch64":
        match_modes({found["atomic_mode"]}, table)
    if not any(k[:2] == (arch, compiler) and row["atomic_mode"] != "unobserved" for k, row in table.items()):
        print(f"inconclusive [warn] no qualified limits for {arch}/{compiler}")
    base = opts.base if opts.base and subprocess.run(
        ["git", "grep", "-q", "costgate_clock", opts.base, "--", "perf/connmem/src/cost_gate.rs"],
        cwd=ROOT, stderr=subprocess.DEVNULL
    ).returncode == 0 else None
    baseline = function_receipt(opts.budget_baseline) if opts.budget_baseline else None
    if baseline and (baseline["architecture"], baseline["atomic_mode"]) != (arch, found["atomic_mode"]):
        raise ValueError("function baseline needs the same architecture and atomic mode")
    budget_start = time.monotonic()
    for measured in found["rounds"]:
        failed |= budgets.check(opts.budget_rows, measured, N, compiler, arch=arch, quiet=opts.quiet,
                                baseline=baseline["rounds"][0] if baseline else None, base=base)
    print(f"function policy evaluation: {time.monotonic() - budget_start:.3f}s")
    for measured in found["rounds"]:
        failed |= check_round(arch, compiler, measured, table, profiles, quiet=opts.quiet, lowered=lowered,
                              overrides=ordered, base=base)
        if not opts.quiet:
            print(f"\nOperation costs per {N} (present / moving, moving is report-only):")
            for op in opts.operation or OPERATIONS:
                cases = [measured[f"{op}/{core}"] for core in CORES]
                print(op + ": " + ", ".join(f"{unit} {cases[0][0][unit]}/{cases[1][0][unit]}" for unit in UNITS))
                excluded = [sum(case[1]["report_only_ir"].values()) for case in cases]
                print(f"  report-only self instructions {excluded[0]}/{excluded[1]}")
    if opts.update and not failed:
        for k, (row, profile) in lowered.items():
            table[k] = row
            if profile is not None and row["level"] == "deny":
                profiles[profile_key(k)] = profile
        write_table(table, profiles)
    print(f"suite build + capture: {found['seconds']:.2f}s")
    return int(failed)


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (ValueError, KeyError, OSError, subprocess.SubprocessError) as error:
        raise SystemExit(f"inconclusive [deny] {error}") from error
