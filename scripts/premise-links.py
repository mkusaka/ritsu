#!/usr/bin/env python3
"""Check production bodies through the native-effect adapters in the proof templates."""
from pathlib import Path
import argparse
import os
import subprocess
import tempfile

from rust_source import Source, blank, close
from wrong_rules import REFUSED, ROOT

CRATE = ROOT / "crates/ritsu-core-proto"


def replace(text, before, after):
    if text.count(before) != 1:
        raise ValueError(f"review the projection of {before!r}")
    return text.replace(before, after)


def block(file, signature):
    path = CRATE / "src" / file
    text = path.read_text()
    source = Source(path)
    matches = [(begin, end) for _, start, begin, end, _ in source.functions
               if " ".join(text[start:begin].split()) == signature]
    if len(matches) != 1:
        raise ValueError(f"expected one body for {file}: {signature}")
    begin, end = matches[0]
    return text[begin:end]


def group_after(text, head):
    if text.count(head) != 1 or not head.endswith("{"):
        raise ValueError(f"review the boundary at {head!r}")
    start = text.index(head) + len(head) - 1
    return text[start + 1:close(blank(text), start) - 1]


def verify(kind, parts, controls):
    layout = (CRATE / "proofs/support" / f"link_{kind}.rs").read_text()
    for name, code in parts.items():
        layout = replace(layout, "/* " + name + " */", code)
    with tempfile.TemporaryDirectory(dir=ROOT / ".tools") as folder:
        folder = Path(folder)
        (folder / "crates").symlink_to(ROOT / "crates", target_is_directory=True)
        path = folder / f"link_{kind}.rs"
        verus = os.getenv("VERUS", ".tools/verus-x86-linux/verus")
        path.write_text(layout)
        subprocess.run([verus, path], check=True)
        for name, before, after in controls:
            path.write_text(replace(layout, before, after))
            result = subprocess.run([verus, path], text=True, stdout=subprocess.PIPE,
                                    stderr=subprocess.STDOUT)
            if result.returncode != 1 or "verification results::" not in result.stdout or not any(
                    message in result.stdout for message in REFUSED):
                raise SystemExit(f"not refused: {name}\n{result.stdout}")
            print(f"Rejected: {name}", flush=True)


def watch():
    look = block("runtime/lookout.rs", "fn keep_watch(&self)")
    owned = group_after(look, "Action::Wait | Action::Collect if owned => {")
    mixed_arm = "Action::Wait if adaptive && gate.sleepers > 0 && gate.sleepers < now.len() => {"
    mixed = group_after(look, mixed_arm)
    mixed_step = group_after(mixed, "for worker in &self.workers {")
    config = (CRATE / "src/runtime.rs").read_text()
    builder = "let (duty, places) = Duty::new("
    if config.count(builder) != 1:
        raise ValueError("review the candidate's Duty construction")
    args = config[config.index(builder) + len(builder):].split(");", 1)[0]
    watched = replace(args, "self.workers,", "").strip().removesuffix(",")
    watched = replace(replace(watched, "lookout_watches(self.watch)", "lookout_watches(watch, adaptive)"),
                      "self.watch", "watch")
    mode = replace(block("runtime.rs", "fn lookout_watches(watch: Option<Duration>) -> bool"),
                   'cfg!(all(feature = "adaptive-lookout", not(ritsu_model)))', "adaptive")
    # Keep the real loop index and wake mask. One projected iteration returns
    # on `continue`; the caller holds the gate and supplies the selected driver.
    step = group_after(owned, "for (w, driver) in self.shards.iter().enumerate() {")
    if step.count("continue;") != 2:
        raise ValueError("review the per-owner continuation boundaries")
    step = step.replace("continue;", "return (help, retry, driver.requested);")
    parts = {
        "HAS_OFFER": block("runtime.rs", "fn has_offer(&mut self, duty: &Duty) -> bool"),
        "PILE": block("runtime.rs", "fn pile(&self) -> Pile"),
        "GROWN": block("marks.rs", "fn grown(worker: usize, movable: usize) -> Self"),
        "BEHIND": block("marks.rs", "fn behind(worker: usize, movable: usize) -> Self"),
        "WATCHED": "{" + watched + "}",
        "LOOKOUT_MODE": mode,
        "MIXED": replace(mixed_step, "let bit = 1 << w;",
                         "let bit = 1 << w; assert(0u64 | bit == bit) by(bit_vector);"),
        "OWNED_LOOP": replace(replace(step,
            "let batch = scratch.get_or_insert_with(|| Scratch::new(self.batch));\n"
            "                            driver.rescue(batch);", "driver.rescue();"),
            "let bit = 1 << w;", "let bit = 1 << w; assert(0u64 | bit == bit) by(bit_vector);"),
    }
    if owned.count("let asleep = parked_owners.load(Relaxed);") != 1:
        raise ValueError("review the owner mask observation")
    sample = "for (turn, worker) in now.iter_mut().zip(&self.workers) { *turn = worker.turns.load(Relaxed); } let action = gate.look(&before, &now);"
    if " ".join(look.split()).count(sample) != 1 or look.count("std::mem::swap(&mut before, &mut now);") != 2:
        raise ValueError("review the mapping of worker words to the two sample arrays")
    for name, lock in [("lock", "Locks, Count::Contended"), ("lock_for_push", "Pushes, Count::PushesContended")]:
        held = " ".join(block("runtime.rs", f"fn {name}(&self) -> Locked<'_>").split())
        if held != "{ Locked { queue: lock_counted(&self.queue, Count::" + lock + "), worker: self, } }":
            raise ValueError(f"review the worker and its guard in {name}")
    verify("watch", parts, [
        ("apply the watched-duty theorem to the adaptive candidate", "&& !lookout_watches(watch, adaptive)", "&& true"),
        ("withdraw while this queue still holds a movable task", "if !found {", "if true {"),
        ("withdraw the wrong worker's offer", "Empty::seen(self.worker.number,", "Empty::seen(0,"),
        ("offer another worker's pile", "Pile::grown(self.worker.number,", "Pile::grown(0,"),
        ("count a lone freshly queued task as spare", "let spare = movable >= 2;", "let spare = movable >= 1;"),
        ("ignore the owner already parked", "if asleep & bit != 0 {", "if false {"),
        ("treat the first sample as a confirmation", "if first || before[w] != now[w] {", "if before[w] != now[w] {"),
        ("skip the eligible singleton", "if movable {\n                            help |= bit;", "if false {\n                            help |= bit;"),
        ("forget rescue of a used queue", "driver.rescue();", "let _ = &driver;"),
        ("help a sleeper in the mixed shared sample", "let available = asleep & bit == 0 &&", "let available ="),
    ])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cuts", choices=["watch"], nargs="*", default=None)
    options = parser.parse_args()
    for cut in options.cuts or ["watch"]:
        globals()[cut]()
