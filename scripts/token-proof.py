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
    src = "ritsu/src/core/"
    proofs = "ritsu-core-proto/proofs/"
    client = proofs + "support/delivery.rs"
    common = ("ritsu-core-proto/src/runtime/queue.rs", "verus-memory/proofs/support/std_specs.rs",
              proofs + "task_state.rs", src + "state.rs", proofs + "closing.rs", src + "closing_steps.rs",
              proofs + "slab.rs", src + "slab.rs")
    root = proofs + "token.rs"
    refuse("crates", src + "seat.rs", root, [
        ("park a new seat before its first look", "AtomicU8::new(EMPTY)", "AtomicU8::new(PARKED)"),
        ("wake the first seat instead of the chosen worker", "&seats[worker]", "&seats[0]"),
        ("treat an armed seat as awake", "load(SeqCst) == PARKED", "load(SeqCst) == EMPTY"),
    ], "--verify-only-module", "seat", also=(*common, client, src + "publication.rs", src + "sleep.rs", src + "token.rs"))
    common = (*common, src + "seat.rs")
    shared = (src + "publication.rs", client, *common)
    refuse("crates", client, root, [
        ("forget the publisher on an idle wake", "if send {", "if false {"),
        ("forget a refused hand", "Err(x) => Some(x)", "Err(_) => None"),
        ("omit the credit after enqueue", "f.hands.push(mark.after_unlock(()));", ""),
        ("discard an in-poll wake", "if again {", "if false {"),
        ("run a dropped ticket", "!dropping && !task_state", "!task_state"),
        ("unlist another task after cancellation", "r.leave(receipt.slot)", "r.leave(0)"),
        ("skip the last close callback", "if last { close(); }", ""),
        ("ignore a foreign holder", "closing::account(rolls,&[])", "Ok(())"),
    ], "--verify-root", also=(*common, src + "publication.rs", src + "sleep.rs", src + "token.rs"))
    refuse("crates", src + "publication.rs", root,
           [("retarget at unlock", "_guard: G) -> Self {\n        self", "_guard: G) -> Self {\n        Self::at(0)")],
           also=(*shared[1:], src + "sleep.rs", src + "token.rs"))
    refuse("crates", src + "token.rs", root, WRONG, also=(*shared, src + "sleep.rs"))
    refuse("crates", src + "sleep.rs", root, ROUTE, also=(*shared, src + "token.rs"))
