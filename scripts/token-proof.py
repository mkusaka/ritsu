"""Break the worker token operations, leaving the contracts intact."""
from wrong_rules import refuse

WRONG = [
    ("fail to register", "fetch_or(1 << worker", "fetch_or(0"),
    ("leave the bit set", "fetch_and(!(1 << worker)", "fetch_and(1 << worker"),
    ("ignore the sleeper", "fetch_and(!(1 << worker), SeqCst) & (1 << worker) != 0", "fetch_and(!(1 << worker), SeqCst) & (1 << worker) == 0"),
    ("park after losing the bit", "load(SeqCst) & (1 << worker) != 0", "load(SeqCst) & (1 << worker) == 0"),
    ("park over a notification", "compare_exchange(EMPTY,", "compare_exchange(NOTIFIED,"),
    ("leave the seat unarmed", "EMPTY, PARKED,", "EMPTY, EMPTY,"),
    ("forget a wake", "swap(NOTIFIED,", "swap(EMPTY,"),
    ("omit the ring for a parked worker", "== PARKED", "== EMPTY"),
    ("keep the token after take", "swap(EMPTY,", "swap(NOTIFIED,"),
    ("miss a consumed notification", "== NOTIFIED", "== PARKED"),
]

ROUTE = [
    ("tell another worker", "take_asleep(bits, mark.worker)", "take_asleep(bits, 0)"),
    ("lose the call", "was.then_some(Wake", "(!was).then_some(Wake"),
    ("omit a required ring", "was_parked.then_some(Ring", "(!was_parked).then_some(Ring"),
    ("record the wrong wait", "store(in_queue, SeqCst)", "store(!in_queue, SeqCst)"),
    ("ring another bell", "worker: ring.worker,", "worker: 0,"),
    ("confuse the event queue and bell", "in_queue: bed.load", "in_queue: !bed.load"),
]

if __name__ == "__main__":
    src = "ritsu-core-proto/src/"
    shared = (src + "publication.rs", src + "runtime/queue.rs", "verus-memory/proofs/support/std_specs.rs")
    root = "ritsu-core-proto/proofs/token.rs"
    refuse("crates", src + "publication.rs", root,
           [("retarget at unlock", "_guard: G) -> Self {\n        self", "_guard: G) -> Self {\n        Self::at(0)")],
           also=(*shared[1:], src + "sleep.rs", src + "token.rs"))
    refuse("crates", src + "token.rs", root, WRONG, also=(*shared, src + "sleep.rs"))
    refuse("crates", src + "sleep.rs", root, ROUTE, also=(*shared, src + "token.rs"))
