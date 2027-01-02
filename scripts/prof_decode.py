"""Decode native profiler exports. Stacks run from sampled leaf to root."""

import gzip
import json
import re
import xml.etree.ElementTree as ET
from collections import Counter

UNKNOWN = re.compile(r"(?:\[?unknown\]?|\?+|0x[0-9a-f]+|[0-9a-f]{8,})", re.I)
TRUNCATED = re.compile(r"\[?truncated stack\]?", re.I)
HEADER = re.compile(r"^\s*(.*?)\s+(\d+/\d+)\s+([A-Za-z]*)\s*(\d+\.\d+):\s+(\d+)\s+(\S+):\s*(.*)$")
FRAME = re.compile(r"^\s*[0-9a-fA-F]+\s+(.+?)\s+\((?:/.*|\[[^]]+\]|[^\s()]+)(?: \(deleted\))?\)\s*$")


def symbol(name):
    if not name or UNKNOWN.fullmatch(name) or TRUNCATED.fullmatch(name):
        return ""
    return re.sub(r"::h[0-9a-f]{16}$", "", name)


class Samples:
    def __init__(self):
        self.rows = {}
        self.lost = 0
        self.off_cpu = Counter()
        self.wakes = Counter()

    def add(self, thread, mode, weight, frames, broken=False):
        frames = tuple(frames)
        key = thread, mode, frames, broken or len(frames) < 2 or len(frames) >= 127
        row = self.rows.setdefault(key, [0, 0])
        row[0] += 1
        row[1] += weight

    def records(self):
        return [[thread, mode, frames, broken, count, weight]
                for (thread, mode, frames, broken), (count, weight) in self.rows.items()]


def perf_samples(lines, event):
    data = Samples()
    sample, frames = None, []

    def flush():
        if sample is not None:
            data.add(*sample, frames)

    for line in lines:
        line = line.rstrip()
        if not line:
            flush()
            sample, frames = None, []
        elif "PERF_RECORD_LOST" in line:
            matches = re.findall(r"\blost:?\s+(\d+)", line, re.I)
            data.lost += int(matches[-1]) if matches else 1
        elif match := HEADER.fullmatch(line):
            flush()
            sample, frames = None, []
            comm, tid, misc, _, weight, name, rest = match.groups()
            thread = f"{comm} {tid}"
            if name == "offcpu-time":
                data.off_cpu[thread] += int(weight)
            elif name.split("/", 1)[0] == "sched:sched_wakeup":
                data.wakes[thread] += 1
            elif name == event:
                mode = {"U": "user", "K": "kernel"}.get(misc, "unclassified")
                sample = thread, mode, int(weight)
                if rest:
                    frame = FRAME.fullmatch(rest)
                    frames.append(symbol(frame[1]) if frame else "")
            else:
                raise ValueError(f"unexpected perf event {name!r}; check perf version and event settings")
        elif sample is not None:
            frame = FRAME.fullmatch(line)
            frames.append(symbol(frame[1]) if frame else "")
        elif line.startswith("#"):
            continue
        elif not line[:1].isspace():
            raise ValueError("unrecognized perf script record; use the native capture to check the decoder")
    flush()
    return data


def samply_samples(path):
    """Samply 0.13.1 Firefox profile and unstable presymbolication sidecar."""
    with gzip.open(path, "rt") as stream:
        profile = json.load(stream)
    symbols = json.loads(path.with_suffix(".syms.json").read_text())
    if profile["meta"]["sampleUnits"].get("threadCPUDelta") != "µs":
        raise ValueError("samply did not report thread CPU deltas in microseconds")
    libraries = {(lib["debug_name"], lib["debug_id"].replace("-", "").upper()): lib for lib in symbols["data"]}
    by_address = []
    for lib in profile["libs"]:
        matched = libraries.get((lib["debugName"], lib["breakpadId"][:32]), {})
        by_address.append({rva: symbols["string_table"][matched["symbol_table"][idx]["symbol"]]
                           for rva, idx in matched.get("known_addresses", [])})
    data = Samples()
    for thread in profile["threads"]:
        identity = f"{thread['name']} {thread['pid']}/{thread['tid']}"
        names, cuts = [], []
        frame, fun, res = (thread[key] for key in ("frameTable", "funcTable", "resourceTable"))
        for address, idx in zip(frame["address"], frame["func"], strict=True):
            resource = fun["resource"][idx]
            lib = res["lib"][resource] if resource >= 0 else None
            raw = thread["stringArray"][fun["name"][idx]]
            names.append(symbol(by_address[lib].get(address, raw) if lib is not None and lib >= 0 else raw))
            cuts.append(bool(TRUNCATED.fullmatch(raw)))
        stack = thread["stackTable"]
        stacks = []
        for idx, (leaf, caller) in enumerate(zip(stack["frame"], stack["prefix"], strict=True)):
            if caller is not None and not 0 <= caller < idx:
                raise ValueError("samply stack table has a non-ancestor prefix")
            parents, cut = stacks[caller] if caller is not None else ((), False)
            # Preserve a detectable cap without copying arbitrarily deep prefixes.
            stacks.append(((names[leaf],) + parents[:126], cut or cuts[leaf]))
        samples = thread["samples"]
        for idx, delta in zip(samples["stack"], samples["threadCPUDelta"], strict=True):
            if delta is not None and delta > 0:
                frames, cut = stacks[idx] if idx is not None else ((), True)
                data.add(identity, "unclassified", 1000 * delta, frames, cut)
    return data


XCODE_FIELDS = {
    "time-profile": {"thread": (1, "thread"), "process": (2, "process"),
                     "weight": (5, "weight"), "stack": (6, "backtrace")},
    "cpu-profile": {"thread": (1, "thread"), "process": (2, "process"),
                    "weight": (5, "cycle-weight"), "stack": (6, "backtrace")},
    "thread-state": {"thread": (1, "thread"), "state": (2, "thread-state"),
                     "duration": (3, "duration"), "process": (4, "process")},
    "context-switch": {"thread": (1, "thread"), "event": (2, "sched-event"), "process": (3, "process")},
}


class InstrumentsExport:
    def __init__(self, path, tables):
        root = ET.parse(path).getroot()
        # In a multi-table export Xcode can omit later schemas and reuse XML IDs
        # across tables. The exact table number comes from the separately exported TOC.
        by_number = {i: name for i, name in enumerate(tables, 1)}
        self.nodes = {}
        for node in root.findall("node"):
            match = re.search(r"/table\[(\d+)\]$", node.attrib["xpath"])
            if match is None:
                raise ValueError("unknown Instruments export path")
            name = by_number[int(match[1])]
            if name in self.nodes:
                raise ValueError(f"duplicate Instruments table {name}")
            self.nodes[name] = node
        self.ids = {e.attrib["id"]: e for e in root.iter() if "id" in e.attrib}

    def resolve(self, element):
        return self.ids[element.attrib["ref"]] if "ref" in element.attrib else element

    def rows(self, name, columns):
        node = self.nodes[name]
        indices = {col.findtext("mnemonic"): idx for idx, col in enumerate(node.findall("schema/col"))}
        fields = XCODE_FIELDS[name]
        selected = [(indices.get(col, fields[col][0]), fields[col][1]) for col in columns]
        for row in node.iterfind("row"):
            values = [self.resolve(row[i]) for i, _ in selected]
            if any(value.tag not in (tag, "sentinel") for value, (_, tag) in zip(values, selected, strict=True)):
                raise ValueError(f"changed Instruments column layout in {name}")
            yield values


def target_thread(resolve, thread, process, pid):
    thread_id, process_id = thread.find("tid"), process.find("pid")
    if thread_id is not None and process_id is not None and resolve(process_id).text == pid:
        tid = resolve(thread_id).text
        # Thread labels in System Trace sometimes omit the Rust thread name.
        return f"{thread.get('fmt', 'thread').split(' (')[0]} [tid {tid}]"
    return None


def xctrace_samples(export, schema, pid):
    data = Samples()
    resolve = export.resolve
    stacks = {}
    for thread, process, weight, stack in export.rows(schema, ("thread", "process", "weight", "stack")):
        name = target_thread(resolve, thread, process, pid)
        if name is None:
            continue
        if stack not in stacks:
            stacks[stack] = tuple(symbol(resolve(f).get("name")) for f in stack if f.tag == "frame")
        # Stock templates export a user backtrace, not the sampled privilege level.
        data.add(name, "unclassified", int(weight.text), stacks[stack],
                 any(e.tag != "frame" for e in stack))
    return data


def xctrace_scheduler(export, pid, data):
    resolve = export.resolve
    seen_states = seen_switches = False
    for thread, process, state, duration in export.rows("thread-state", ("thread", "process", "state", "duration")):
        name = target_thread(resolve, thread, process, pid)
        if name:
            seen_states = True
            if state.text in ("Runnable", "Blocked", "Preempted"):
                data.off_cpu[name] += int(duration.text)
    for thread, process, event in export.rows("context-switch", ("thread", "process", "event")):
        name = target_thread(resolve, thread, process, pid)
        if name:
            seen_switches = True
            if event.text == "Runnable":
                data.wakes[name] += 1
    return seen_states, seen_switches
