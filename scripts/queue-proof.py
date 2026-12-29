"""Exercise the optional slot as well as the default queue proof."""
from wrong_rules import refuse

WRONG = [
    ("drop the displaced wake", "self.movable.push_back(before);", "let _ = before;"),
    ("forget a pinned task", "self.pinned.push_back(task);", "let _ = task;"),
    ("discard a stolen prefix", "self.movable.extend(taken);", "let _ = taken;"),
    ("forget the group on refusal", "return None;\n        }\n        Some(self.keep", "group.clear(); return None;\n        }\n        Some(self.keep"),
    ("discard a drained group", "self.movable.extend(group.drain(..));", "group.clear();"),
    ("lose a popped candidate", "let task = q.pop_front();", "let _ = q.pop_front(); let task = q.pop_front();"),
    ("lose a surplus batch", "group.extend(self.drain(kept));", "let _ = self.drain(kept);"),
    ("tell the wrong seat", "Ok(self.enqueue(worker, task, pinned, false))", "Ok(self.enqueue(0, task, pinned, false))"),
]

if __name__ == "__main__":
    refuse("crates", "ritsu-core-proto/src/runtime/queue.rs", "ritsu-core-proto/proofs/queue.rs",
           WRONG, "--cfg", 'feature="wake-slot"',
           also=("ritsu-core-proto/src/publication.rs", "verus-memory/proofs/support/std_specs.rs"))
