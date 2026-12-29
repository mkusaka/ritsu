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

if __name__ == "__main__":
    refuse("crates/ritsu-core-proto", "src/token.rs", "proofs/token.rs", WRONG)
