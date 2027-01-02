#!/usr/bin/env python3
"""Capture native profiles, check rules, and compare them against duplicate runs."""

import argparse
import fnmatch
import hashlib
import json
import math
import os
import platform
import re
import shlex
import shutil
import subprocess
import sys
import time
import xml.etree.ElementTree as ET
from collections import Counter, defaultdict
from pathlib import Path

from prof_decode import InstrumentsExport, perf_samples, samply_samples, xctrace_samples, xctrace_scheduler

ROOT = Path(__file__).resolve().parents[1]
BAD_LIMIT = 0.05
MIN_SAMPLES = 1000
LEVELS = ("allow", "warn", "deny")
RATE = 997
WORKLOADS = ("spawn", "wake", "channel", "timer", "echo", "h1", "h2", "ws")


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def cargo_binary(options, cwd=None, frame_pointers=False):
    env = dict(os.environ, CARGO_PROFILE_RELEASE_DEBUG="2", CARGO_PROFILE_RELEASE_STRIP="none")
    if frame_pointers:
        flags = env.get("CARGO_ENCODED_RUSTFLAGS")
        flags = flags.split("\x1f") if flags else shlex.split(env.get("RUSTFLAGS", ""))
        env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join([*flags, "-Cforce-frame-pointers=yes"])
    res = subprocess.run(["cargo", "+stable", "build", "--release", "--message-format=json-render-diagnostics", *options],
                         cwd=cwd, env=env, stdout=subprocess.PIPE, text=True)
    executables = []
    for line in res.stdout.splitlines():
        msg = json.loads(line)
        if msg["reason"] == "compiler-message" and msg["message"]["rendered"]:
            print(msg["message"]["rendered"], file=sys.stderr, end="")
        if msg["reason"] == "compiler-artifact" and msg.get("executable"):
            executables.append(msg["executable"])
    res.check_returncode()
    if len(executables) != 1:
        raise ValueError("select exactly one binary with --bin (and --package for an ambiguous target)")
    return Path(executables[0]).resolve(strict=True)


CALL_GRAPHS = {"none": None, "dwarf": "dwarf,16384", "dwarf-wide": "dwarf,32768", "fp": "fp", "lbr": "lbr"}


def choose_event(probe, requested):
    errors = []
    options = (requested, "cpu-clock") if requested == "cycles" else (requested,)
    for event in options:
        for suffix, scope in (("", "user+kernel"), (":u", "user-only")):
            selected = event + suffix
            ok, why = probe(["-e", selected])
            if ok:
                return selected, scope, errors
            errors.append(f"{selected}: {why.strip()}")
    return None, None, errors


def linux_capture(out, cmd, event, scheduler, graph):
    perf = os.environ.get("PROF_PERF", "perf")
    native = out / "perf.data"
    capture = [perf, "record", "-F", str(RATE)]
    if method := CALL_GRAPHS[graph]:
        capture += ["--call-graph", method]
    env = dict(os.environ, LC_ALL="C")

    def probe(opts):
        scratch = out / "probe.data"
        result = subprocess.run([*capture, *opts, "-o", str(scratch), "--", "/usr/bin/true"],
                                env=env, capture_output=True, text=True)
        if result.returncode == 0 and len(opts) == 2:
            # perf record can silently substitute task-clock even on a successful open.
            listing = subprocess.run([perf, "evlist", "-i", str(scratch)], env=env, capture_output=True, text=True)
            events = listing.stdout.split()
            if listing.returncode or opts[1] not in events:
                return False, f"perf did not record {opts[1]} (evlist: {listing.stdout.strip() or listing.stderr.strip()})"
        return result.returncode == 0, result.stderr

    requested = event
    event, scope, errors = choose_event(probe, requested)
    if errors:
        (out / "perf-probes.txt").write_text("\n".join(errors) + "\n")
        print("\n".join(errors), file=sys.stderr)
    if event is None:
        raise ValueError(f"perf cannot open a sampling event with {graph}; see perf-probes.txt for native errors")
    if requested == "cycles" and event.startswith("cpu-clock"):
        print("Hardware cycles unavailable; using CPU-clock alone (nanoseconds, not cycles).")
    opts = ["-e", event]
    off_cpu = wakes = False
    if scheduler:
        for option, flag in ((["--off-cpu"], "off-CPU BPF"),
                             (["-e", "sched:sched_wakeup/period=1/"], "wake tracepoint")):
            ok, why = probe([*opts, *option])
            if ok:
                opts += option
                if option[0] == "--off-cpu":
                    off_cpu = True
                else:
                    wakes = True
            else:
                print(f"{flag} unavailable: {why.strip()}", file=sys.stderr)
    (out / "probe.data").unlink(missing_ok=True)
    with (out / "perf-record.txt").open("w+") as log:
        result = subprocess.run([*capture, *opts, "-o", str(native), "--", *cmd], env=env, stderr=log)
        log.seek(0)
        diagnostics = log.read()
        if result.returncode:
            print(diagnostics, file=sys.stderr)
            result.check_returncode()
    fields = "comm,pid,tid,misc,time,period,event"
    decode = [perf, "script", "-i", str(native), "--show-lost-events", "--no-inline",
              "-F", fields + ",ip,sym,dso"]
    if wakes:
        decode += ["-F", "trace:" + fields + ",trace"]
    with (out / "perf-script.txt").open("w+") as export, (out / "perf-decode.txt").open("w+") as log:
        subprocess.run(decode, env=env, stdout=export, stderr=log, check=True)
        export.seek(0)
        data = perf_samples(export, event)
        log.seek(0)
        if re.search(r"\b(?:lost|drop(?:ped)?|throttl(?:e[ds]?|ing))\b", log.read() + diagnostics, re.I):
            data.lost = max(data.lost, 1)
    return data, scope, "cycles" if event.startswith("cycles") else "ns", native, off_cpu, wakes


def mac_capture(out, cmd, event, scheduler):
    samply = shutil.which("samply") if event == "cpu-clock" and not scheduler else None
    if samply:
        version = subprocess.run([samply, "--version"], capture_output=True, text=True)
        if version.returncode == 0 and version.stdout.strip() == "samply 0.13.1":
            native = out / "profile.json.gz"
            subprocess.run([samply, "record", "--save-only", "--unstable-presymbolicate", "-o", str(native), "--", *cmd], check=True)
            return samply_samples(native), "unclassified", "ns", native, False, False
    template, schema = ("CPU Profiler", "cpu-profile") if event == "cycles" else ("Time Profiler", "time-profile")
    trace = out / "profile.trace"
    instrument = ["--instrument", "Thread State Trace"] if scheduler else []
    subprocess.run(["xctrace", "record", "--no-prompt", "--template", template, *instrument, "--output", str(trace),
                    "--target-stdout", "-", "--launch", "--", *cmd], check=True)
    toc = out / "toc.xml"
    export = ["xctrace", "export", "--input", str(trace)]
    subprocess.run([*export, "--toc", "--output", str(toc)], check=True)
    root = ET.parse(toc).getroot()
    info = root.find("./run/info/target/process")
    if info is None or info.get("return-exit-status") != "0" or not info.get("pid"):
        raise ValueError("Instruments did not record a successful target exit; inspect toc.xml")
    pid = info.attrib["pid"]

    tables = [t.attrib["schema"] for t in root.findall("./run/data/table")]
    wanted = [schema] + (["thread-state", "context-switch"] if scheduler else [])
    predicate = " or ".join(f"@schema='{name}'" for name in wanted if name in tables)
    xml = out / "tables.xml"
    xpath = f"/trace-toc/run[@number='1']/data/table[{predicate}]"
    subprocess.run([*export, "--xpath", xpath, "--output", str(xml)], check=True)
    decoded = InstrumentsExport(xml, tables)
    data = xctrace_samples(decoded, schema, pid)
    off_cpu = wakes = False
    if scheduler:
        try:
            off_cpu, wakes = xctrace_scheduler(decoded, pid, data)
        except (ValueError, KeyError, subprocess.CalledProcessError) as err:
            print(f"scheduler data unavailable: {err}", file=sys.stderr)
    return data, "unclassified", "cycles" if event == "cycles" else "ns", trace, off_cpu, wakes


def capture(args, target_args):
    system = platform.system()
    if system != "Linux" and args.call_graph != "none":
        raise ValueError("--call-graph is only supported on Linux")
    fp = args.call_graph == "fp"
    if args.action == "run":
        binary = args.binary.resolve(strict=True)
        name = binary.name
    elif args.action == "workload":
        name = f"cost-work/{args.name}"
        if len(target_args) > 1 or (target_args and int(target_args[0]) <= 0):
            raise ValueError("a named workload takes one positive operation count after --")
        target_args = [args.core, args.name, *(target_args or ["100000"])]
        binary = cargo_binary(["--manifest-path", "perf/connmem/Cargo.toml", "--locked", "--no-default-features",
                               "--features", "cost-map", "--bin", "cost-work"], ROOT, frame_pointers=fp)
    else:
        name = args.bin
        opts = ["--bin", args.bin]
        for key in ("package", "features", "manifest_path"):
            if (value := getattr(args, key)) is not None:
                opts.extend((f"--{key.replace('_', '-')}", value))
        if args.no_default_features:
            opts.append("--no-default-features")
        binary = cargo_binary(opts + (["--locked"] if args.locked else []), frame_pointers=fp)
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=False)
    backend = {"Darwin": mac_capture, "Linux": linux_capture}.get(system)
    if backend is None:
        raise ValueError("capture requires Linux perf or macOS Xcode Instruments")
    exe = digest(binary)
    started = time.monotonic()
    opts = [args.call_graph] if system == "Linux" else []
    data, scope, unit, native, off_cpu, wakes = backend(out, [str(binary), *target_args], args.event, args.scheduler, *opts)
    event = "cycles" if unit == "cycles" else "cpu-clock"
    print(f"Event: {event} ({unit}); collector: {args.call_graph if system == 'Linux' else native.suffix}")
    if digest(binary) != exe:
        raise ValueError("binary changed during capture; keep a separate build directory per revision")
    rows = data.records()
    demangler = shutil.which("rustfilt")
    if demangler:
        names = sorted({name for _, _, stack, _, _, _ in rows for name in stack if name.startswith(("_R", "_ZN"))})
        if names:
            translated = subprocess.run([demangler], input="\n".join(names) + "\n", text=True,
                                        capture_output=True, check=True).stdout.splitlines()
            symbols = dict(zip(names, translated, strict=True))
            for row in rows:
                row[2] = [symbols.get(frame, frame) for frame in row[2]]
    profile = dict(version=1, workload=[name, *target_args], sha256=exe,
                   settings=[system, platform.machine(), event, args.scheduler, scope, unit,
                             RATE if system == "Linux" else None, bool(demangler), native.suffix,
                             (args.call_graph, "physical-symbols") if system == "Linux" else None],
                   host=hashlib.sha256(platform.node().encode()).hexdigest(), lost=data.lost, rows=rows)
    (out / "profile.json").write_text(json.dumps(profile) + "\n")
    print(f"Viewer: {native} | capture and decode: {time.monotonic() - started:.2f}s")
    if scope != "user+kernel":
        print(f"Privilege coverage: {scope}; {'kernel samples unavailable' if scope == 'user-only' else 'user/kernel split unavailable'}")
    for label, available, values in (
        ("off-CPU ns (BPF blocked time on Linux; blocked/runnable/preempted on macOS)", off_cpu, data.off_cpu),
        ("wakes (waker-side sched_wakeup on Linux; target Runnable transitions on macOS)", wakes, data.wakes),
    ):
        print(f"{label}: {dict(values) if available and not data.lost else 'unavailable'}")
    return report(profile)


def quality(rows, lost=0, *, callers=False):
    total = bad = unresolved = broken = weight = bad_weight = 0
    for _, _, frames, cut, n, w in rows:
        missing = not frames or (not all(frames) if callers else not frames[0])
        total += n
        weight += w
        unresolved += n if missing else 0
        broken += n if cut else 0
        if missing or (callers and cut):
            bad += n
            bad_weight += w
    ok = total > 0 and weight > 0 and not lost and max(bad / total, bad_weight / weight) <= BAD_LIMIT
    return ok, total, unresolved, broken, bad, weight, bad_weight


def report(p):
    ok, n, missing, cut, bad, w, bad_w = quality(p["rows"], p["lost"])
    stack_ok, _, _, _, stack_bad, _, _ = quality(p["rows"], p["lost"], callers=True)
    print(f"Self quality: {n} samples; unresolved leaves {missing} "
          f"({bad / max(1, n):.2%} samples, {bad_w / max(1, w):.2%} weight); "
          f"loss reported {p['lost']}; limit {BAD_LIMIT:.0%}")
    print(f"Caller quality: {'usable' if stack_ok else 'inconclusive'}; {cut} broken, "
          f"{stack_bad} missing or broken stacks (includes captures without stacks)")
    if not ok:
        print("Inconclusive: no ranking; inspect the native capture, load matching symbols or run a longer workload.")
        return 2
    top = defaultdict(Counter)
    for thread, mode, frames, _, _, weight in p["rows"]:
        top[mode, thread][(frames[0] if frames else "") or "[unattributed]"] += weight
    for (mode, thread), totals in sorted(top.items()):
        print(f"{mode} | {thread} | {totals.total():,} {p['settings'][5]}")
        for name, weight in totals.most_common(10):
            print(f"  {100 * weight / max(1, totals.total()):6.2f}% {name}")
    return 0


def load(path):
    path = Path(path)
    p = json.loads((path / "profile.json").read_text())
    if p["version"] != 1:
        raise ValueError(f"unsupported profile version in {path}")
    if type(p["lost"]) is not int or p["lost"] < 0:
        raise ValueError(f"invalid lost-sample count in {path}")
    for thread, mode, frames, cut, count, weight in p["rows"]:
        if (not isinstance(thread, str) or mode not in ("user", "kernel", "unclassified")
                or not isinstance(frames, list) or not all(isinstance(f, str) for f in frames) or type(cut) is not bool
                or type(count) is not int or count <= 0 or type(weight) is not int or weight < 0):
            raise ValueError(f"invalid sample row in {path}")
    return p


def eligible(profile, mode):
    rows = [r for r in profile["rows"] if r[1] == mode]
    classified = mode == "unclassified" or not any(r[1] == "unclassified" for r in profile["rows"])
    return rows, (classified and quality(rows, profile["lost"])[0]
                  and sum(r[4] for r in rows) >= MIN_SAMPLES)


def shares(rows):
    total, known = 0, Counter()
    for _, _, frames, _, _, w in rows:
        total += w
        if frames and frames[0]:
            known[frames[0]] += w
    return {name: 100 * count / total for name, count in known.items()}, 100 * (total - known.total()) / total


def compatible(a, b):
    if a["settings"] != b["settings"] or a["workload"] != b["workload"]:
        raise ValueError("profiles must have the same workload, arguments, event, privilege coverage and settings")


def controls(profile, pairs, mode):
    result = []
    for left, right in pairs or []:
        if Path(left).resolve() == Path(right).resolve():
            raise ValueError("a control pair needs two independently recorded profiles")
        a, b = load(left), load(right)
        compatible(profile, a)
        compatible(a, b)
        if a["sha256"] != b["sha256"] or a["host"] != b["host"]:
            raise ValueError("each control pair must be independently started on the same host with the same executable hash")
        x, qx = eligible(a, mode)
        y, qy = eligible(b, mode)
        if not qx or not qy:
            raise ValueError(f"control needs {MIN_SAMPLES} {mode} samples per arm and a passing quality gate")
        result.append((shares(x), shares(y)))
    return result


def bound(table, pattern):
    leaves, unknown = table
    lower = sum(value for name, value in leaves.items() if fnmatch.fnmatchcase(name, pattern))
    return lower, min(100, lower + unknown)


def noise(pairs, pattern):
    # Use the larger possible difference when either arm has unknown weight.
    spread = []
    for a, b in pairs:
        lo, hi = bound(a, pattern)
        left, right = bound(b, pattern)
        spread.append(max(hi - left, right - lo))
    return max(spread, default=None)


def differential(args):
    a, b = load(args.base), load(args.head)
    compatible(a, b)
    if a["host"] != b["host"]:
        raise ValueError("record both revisions on the same host")
    mode = args.mode or ("unclassified" if a["settings"][4] == "unclassified" else "user")
    pairs = controls(a, args.control, mode)
    x, qx = eligible(a, mode)
    y, qy = eligible(b, mode)
    if not qx or not qy or not pairs:
        raise ValueError(f"diff needs matched duplicate controls and {MIN_SAMPLES} valid {mode} samples in each arm")
    before, bx = shares(x)
    after, by = shares(y)
    seen = sorted(before.keys() | after.keys(), key=lambda name: -abs(after.get(name, 0) - before.get(name, 0)))
    print(f"{mode} self share | before -> after | change | same-binary spread bound")
    changed = 0
    for name in seen:
        # Exact name here, even if the symbol contains glob syntax (e.g. an array type).
        base, head = before.get(name, 0), after.get(name, 0)
        delta = head - base
        spread = max(max(a[0].get(name, 0) + a[1] - b[0].get(name, 0),
                         b[0].get(name, 0) + b[1] - a[0].get(name, 0)) for a, b in pairs)
        if delta > spread + bx or -delta > spread + by:
            changed += 1
            print(f"{name}: {base:.2f}% -> {head:.2f}% | {delta:+.2f} pp | {spread:.2f} pp")
    print(f"{changed} of {len(seen)} functions beyond spread ({len(pairs)} control pairs)")
    return 0


def number(value):
    if type(value) not in (float, int) or not math.isfinite(value) or value < 0:
        raise ValueError(f"expected a finite nonnegative number, got {value!r}")
    return value


def evaluate(rule, profile, pairs, counts):
    kind = rule["kind"]
    if kind == "count":
        limit = number(rule["max"])
        raw = counts.get("counts", {}).get(rule["metric"])
        operations = counts.get("operations")
        source = counts.get("source")
        if (type(raw) is not int or raw < 0 or type(operations) is not int or operations <= 0
                or not isinstance(source, str) or not source.strip()):
            return "inconclusive", f"value unavailable; limit {limit:g}/op; spread n/a; supply a sourced exact count and completed operations"
        value = raw / operations
        return ("over" if value > limit else "pass",
                f"{value:.6g}/op ({raw}/{operations}); limit {limit:g}/op; spread n/a; {counts['source']}")
    pat = rule["symbol"]
    if kind == "share":
        limit = number(rule["max"])
        margin = number(rule.get("margin", 0))
        rows, good = eligible(profile, "user")
        spread = noise(pairs, pat)
        note = (f"limit {limit:g}%; margin {margin:g} pp; measured spread "
                + ("unavailable" if spread is None else f"≤{spread:.3f} pp"))
        if profile["settings"][2] != "cycles" or not good:
            return "inconclusive", f"value unavailable; {note}; need {MIN_SAMPLES} classified user cycle samples and resolved leaves"
        table = shares(rows)
        lo, hi = bound(table, pat)
        note = f"value {lo:.3f}–{hi:.3f}% user cycles; {note}"
        if not any(fnmatch.fnmatchcase(name, pat) for name in table[0]):
            return "not found", f"{pat}: {note}; check the symbol spelling, inlining and debug info"
        if spread is None or spread > margin:
            return "inconclusive", f"{pat}: {note}; collect matched controls or justify the margin before gating"
        if lo - margin > limit:
            return "over", f"{pat}: {note}; inspect the leaf in the viewer"
        if hi + margin <= limit:
            return "pass", f"{pat}: {note}"
        return "inconclusive", f"{pat}: {note}; the uncertainty overlaps the limit"
    if kind != "below":
        raise ValueError(f"unknown assertion kind {kind!r}")
    parent = rule["parent"]
    desc = f"{pat} below {parent}; limit 0 observed stacks; spread n/a"
    ok, n, _, _, bad, _, _ = quality(profile["rows"], profile["lost"], callers=True)
    if not ok or n < MIN_SAMPLES or profile["settings"][4] != "user+kernel" or not any(r[1] == "kernel" for r in profile["rows"]):
        return "inconclusive", f"value unavailable; {desc}; need {MIN_SAMPLES} samples, good stacks and kernel coverage"
    found = violations = 0
    for _, _, frames, cut, count, _ in profile["rows"]:
        if cut or not all(frames):
            continue
        have_child = False
        for frame in frames:
            if fnmatch.fnmatchcase(frame, parent):
                found += count
                if have_child:
                    violations += count
                    break
            have_child |= fnmatch.fnmatchcase(frame, pat)
    if violations:
        return "over", f"{violations} sampled stacks; {desc}; inspect the caller path in the viewer"
    if bad or any(r[1] == "unclassified" for r in profile["rows"]):
        return "inconclusive", f"0 observed, {bad} incomplete; {desc}; need fully resolved and classified stacks for a negative claim"
    if not found:
        return "not found", f"parent not sampled; {desc}; check the symbol spelling, inlining and debug info"
    return "pass", f"0 observed; {desc}"


def levels(specs):
    result = {}
    for spec in specs:
        name, sep, level = spec.rpartition("=")
        if level not in LEVELS or (sep and not name):
            raise ValueError(f"invalid level {spec!r}; expected [RULE=]allow|warn|deny")
        result[name] = level
    return result


def check(args):
    p = load(args.profile)
    rules = json.loads(args.rules.read_text())
    counts = json.loads(args.counts.read_text()) if args.counts else {}
    names = {r["name"] for r in rules}
    if not rules or len(names) != len(rules) or "" in names:
        raise ValueError("supply at least one assertion, with distinct nonempty names")
    env = levels(os.environ.get("PROF_ASSERT_LEVEL", "").split(",") if os.environ.get("PROF_ASSERT_LEVEL") else [])
    cli = levels(args.level or [])
    if unknown := ((env.keys() | cli.keys()) - names - {""}):
        raise ValueError(f"level override for unknown rule: {', '.join(sorted(unknown))}")
    calibration_error = None
    try:
        pairs = controls(p, args.control, "user")
    except ValueError as error:
        if not any(r["kind"] == "share" for r in rules):
            raise
        pairs, calibration_error = [], str(error)
    fail = False
    for rule in rules:
        name = rule["name"]
        fallback = "deny" if rule["kind"] == "count" else "warn"
        level = cli.get(name, cli.get("", env.get(name, env.get("", rule.get("level", fallback)))))
        if level not in LEVELS or (level == "deny" and rule["kind"] != "count"):
            raise ValueError(f"invalid level for {name}: {level!r}; sampled rules use allow or warn")
        status, message = evaluate(rule, p, pairs, counts)
        if calibration_error and rule["kind"] == "share":
            message += f"; controls rejected: {calibration_error}"
        unknown = status in ("inconclusive", "not found")
        fails = level == "deny" and (status == "over" or (unknown and args.unknown == "fail"))
        fail |= fails
        if level == "allow" and status == "over":
            continue
        text = f"{status} [{level}] {name}: {message}"
        if status != "pass":
            command = shlex.join(["python3", *sys.argv])
            if override := os.environ.get("PROF_ASSERT_LEVEL"):
                command = f"PROF_ASSERT_LEVEL={shlex.quote(override)} {command}"
            text += f"; rerun: {command}"
        print(text.replace("\r", "\\r").replace("\n", "\\n"))
        if os.environ.get("GITHUB_ACTIONS") == "true" and (fails or (level != "allow" and status != "pass")):
            escaped = text.replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
            print(f"::{'error' if fails else 'warning'}::{escaped}")
    return int(fail)


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    actions = parser.add_subparsers(dest="action", required=True)
    for action in ("workload", "cargo", "run"):
        sub = actions.add_parser(action)
        sub.add_argument("--out", type=Path, required=True, help="new output directory")
        sub.add_argument("--event", choices=("cycles", "cpu-clock"), default="cpu-clock")
        sub.add_argument("--scheduler", action="store_true", help="also ask for off-CPU and wakes (slow mode on macOS)")
        sub.add_argument("--call-graph", choices=CALL_GRAPHS, default="none", help="Linux unwind method for caller rules; fp enables frame pointers for Cargo builds")
    actions.choices["workload"].add_argument("name", choices=WORKLOADS)
    actions.choices["workload"].add_argument("--core", choices=("ritsu", "proto-lazy"), default="ritsu")
    actions.choices["run"].add_argument("binary", type=Path)
    cargo = actions.choices["cargo"]
    for option in ("bin", "package", "features", "manifest-path"):
        cargo.add_argument(f"--{option}", required=option == "bin")
    cargo.add_argument("--no-default-features", action="store_true")
    cargo.add_argument("--locked", action="store_true")
    inspect = actions.add_parser("report")
    inspect.add_argument("profile", type=Path)
    lint = actions.add_parser("check")
    lint.add_argument("profile", type=Path)
    lint.add_argument("--rules", type=Path, required=True)
    lint.add_argument("--counts", type=Path)
    lint.add_argument("--level", action="append", metavar="[RULE=]LEVEL")
    lint.add_argument("--unknown", choices=("fail", "report"), default="fail")
    diff = actions.add_parser("diff")
    diff.add_argument("base", type=Path)
    diff.add_argument("head", type=Path)
    diff.add_argument("--mode", choices=("user", "kernel", "unclassified"))
    for sub in (lint, diff):
        sub.add_argument("--control", nargs=2, action="append", metavar=("BASE", "DUPLICATE"))
    split = argv.index("--") if "--" in argv else len(argv)
    args = parser.parse_args(argv[:split])
    try:
        if args.action in ("run", "cargo", "workload"):
            return capture(args, argv[split + 1:])
        if split < len(argv):
            parser.error("only capture commands accept arguments after --")
        if args.action == "report":
            return report(load(args.profile))
        return check(args) if args.action == "check" else differential(args)
    except (OSError, ValueError, TypeError, KeyError, IndexError, ET.ParseError, subprocess.CalledProcessError) as error:
        print(f"Inconclusive: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
