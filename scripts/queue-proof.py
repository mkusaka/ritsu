"""Exercise the optional slot as well as the default queue proof."""
from wrong_rules import refuse

WRONG = [
    ("drop the displaced wake", "self.movable.push_back(before);", "let _ = before;"),
    ("forget a pinned task", "self.pinned.push_back(task);", "let _ = task;"),
    ("discard a stolen prefix", "self.movable.extend(taken);", "let _ = taken;"),
    ("discard a collected prefix", "taken.extend(self.movable.drain(..from_queue));", "let _ = self.movable.drain(..from_queue);"),
    ("forget the group on refusal", "return None;\n        }\n        Some(self.keep", "group.clear(); return None;\n        }\n        Some(self.keep"),
    ("discard a drained group", "self.movable.extend(group.drain(..));", "group.clear();"),
    ("lose a popped candidate", "let task = q.pop_front();", "let _ = q.pop_front(); let task = q.pop_front();"),
    ("lose a surplus batch", "group.extend(self.drain(kept));", "let _ = self.drain(kept);"),
    ("tell the wrong seat", "Ok(self.enqueue(worker, task, pinned, false))", "Ok(self.enqueue(0, task, pinned, false))"),
]

RETIRE = [
    ("drop a local candidate during retirement", "Some(task) => Some(task),", "Some(_) => None,"),
    ("close with a live pinned owner", "next.is_none() && live == 0", "next.is_none()"),
]

ORDER = [
    ("rotate the delivered queue without changing its bag", "self.movable.extend(taken);",
     "self.movable.extend(taken); if let Some(x) = self.movable.pop_front() { self.movable.push_back(x); }"),
]

KEEP_END = "proof! { assert(self.movable@ =~= old(self).free() + old(group)@); }\n        Queued::at(worker)"
KEEP_ORDER = [
    ("rotate the retained buffer without changing its bag", KEEP_END,
     KEEP_END.replace("Queued::at(worker)",
                      "if let Some(x) = self.movable.pop_front() { self.movable.push_back(x); } Queued::at(worker)")),
]

COLLECT = [("lose the slot in transit", "taken.push(task);", "let _ = task;")]


def check(changes, *options, **kwargs):
    refuse("crates", "ritsu-core-proto/src/runtime/queue.rs", "ritsu-core-proto/proofs/queue.rs",
           changes, "--cfg", 'feature="wake-slot"', *options,
           also=("ritsu-core-proto/src/publication.rs", "verus-memory/proofs/support/std_specs.rs"), **kwargs)


if __name__ == "__main__":
    check(WRONG)
    for routine, changes in [("retire_one", RETIRE), ("haul", ORDER), ("keep", KEEP_ORDER), ("take_into", COLLECT)]:
        check(changes, "--verify-only-module", "queue", "--verify-function", f"*{routine}",
              expected=("postcondition not satisfied",))
