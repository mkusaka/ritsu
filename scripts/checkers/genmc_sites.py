"""One writer, one reader, no retry or wrap. Reuse the release-cut selectors."""

import atomics
from herd import CORE, R, op


def sites():
    worker = R / "io/worker.rs"
    bits = R / "runtime.rs"
    driver = CORE / "driver.rs"
    probe = CORE / "probe.rs"
    # Replace one ordering only at the publishing or acquiring operation.
    for name, kind, initial, send, read in [
        (
            "depart",
            "Bool",
            "true",
            op(worker, "attended.store(false", "FLAG"),
            op(worker, "attended.load(", "FLAG"),
        ),
        (
            "claim",
            "Usize",
            "0",
            op(bits, "].fetch_or(", "FLAG", **{"1 << (id % WORD)": "1"}),
            op(bits, "].fetch_and(", "FLAG", bit="1"),
        ),
        (
            "closed",
            "Bool",
            "false",
            op(driver, "closed.store(", "FLAG"),
            op(driver, "closed.load(", "FLAG", "is_closed"),
        ),
        (
            "idle",
            "Usize",
            "1",
            op(probe, "busy.fetch_sub(", "FLAG"),
            op(probe, "busy.load(", "FLAG"),
        ),
    ]:
        changed = {"true": "false", "false": "true", "0": "1", "1": "0"}[initial]
        body = f"""
            static FLAG: Atomic{kind} = Atomic{kind}::new({initial});
            static DATA: AtomicU8 = AtomicU8::new(0);
            pub fn send() {{ DATA.store(7, Relaxed); {send}; }}
            pub fn observe() {{
                if {read} == {changed} {{ check(DATA.load(Relaxed) == 7, c"stale {name}"); }}
            }}
        """
        yield name, body, read, read.replace("SeqCst", "Relaxed"), f"stale {name}"

    # Rotation needs atomicity, not synchronization. Two visitors must not
    # both get ticket zero. Lose the increment, not an already relaxed edge.
    ticket = op(bits, "cursor.fetch_add(", "CURSOR")
    body = f"""
        static CURSOR: AtomicUsize = AtomicUsize::new(0);
        static FIRST: AtomicBool = AtomicBool::new(false);
        pub fn send() {{
            if {ticket} == 0 {{ check(!FIRST.swap(true, Relaxed), c"duplicate cursor"); }}
        }}
        pub fn observe() {{ send(); }}
    """
    yield "cursor", body, ticket, ticket.replace("(1,", "(0,"), "duplicate cursor"

    # A completed transfer, not an assertion about a racy diagnostic sample.
    # No concurrent overwrite. The control removes the assumed release.
    runtime = CORE / "runtime.rs"
    inspect = CORE / "runtime/inspect.rs"
    metrics = CORE / "metrics.rs"
    source = CORE / "source.rs"
    turns = op(runtime, "turns.store(turn,", "DATA", **{"turn,": "7,"})
    for name, kind, send, read in [
        (
            "queued",
            "Usize",
            op(runtime, "queued.store(", "DATA", **{"self.queue.len()": "7"}),
            op(inspect, "queued.load(", "DATA"),
        ),
        (
            "pinned",
            "Usize",
            op(runtime, "count.store(pinned.len()", "DATA", **{"pinned.len()": "7"}),
            op(inspect, "pinned.load(", "DATA"),
        ),
        ("report", "U32", turns, op(inspect, "turns.load(", "DATA")),
        ("turns", "U32", turns, op(inspect, "turn.load(", "DATA")),
        (
            "count",
            "U64",
            op(metrics, "slot.store(", "DATA", **{"slot.load": "DATA.load", "by": "7"}),
            op(metrics, "block.0[i].load(", "DATA"),
        ),
        (
            "publisher",
            "U64",
            op(metrics, "self.publisher.store(", "DATA", publisher="7"),
            op(metrics, "self.publisher.load(", "DATA"),
        ),
        (
            "ready",
            "U64",
            op(metrics, "self.ready.store(", "DATA", ready="7"),
            op(metrics, "self.ready.load(", "DATA"),
        ),
        (
            "promotion",
            "Bool",
            op(source, "promoted.store(", "DATA"),
            op(source, "promoted.load(", "DATA", "unregister"),
        ),
    ]:
        initial, wanted = ("false", "true") if kind == "Bool" else ("0", "7")
        yield handoff(name, kind, initial, wanted, send, read)

    # Test counters and fault flags: one representative transition per typed
    # operation and ordering, not the callbacks or polling loops around it.
    for (kind, method, order), count in atomics.check().items():
        name = f"test_{kind}_{method}_{order}"
        print(f"{name}: {count} test sites", flush=True)
        initial, wanted = ("false", "true") if kind == "Bool" else ("0", "1")
        if method in ("swap", "fetch_sub"):
            initial, wanted = wanted, initial
        if method == "load":
            send = f"DATA.store({wanted}, Relaxed)"
            read = f"DATA.load({order})"
        else:
            operand = "1" if method.startswith("fetch_") else wanted
            send = f"DATA.{method}({operand}, {order})"
            read = "DATA.load(Relaxed)"
        yield handoff(name, kind, initial, wanted, send, read)


def handoff(name, kind, initial, wanted, send, read):
    body = f"""
        static DATA: Atomic{kind} = Atomic{kind}::new({initial});
        static DONE: AtomicBool = AtomicBool::new(false);
        pub fn send() {{ {send}; DONE.store(true, Release); }}
        pub fn observe() {{
            if DONE.load(Acquire) {{ check({read} == {wanted}, c"stale {name}"); }}
        }}
    """
    return (
        name,
        body,
        "DONE.store(true, Release)",
        "DONE.store(true, Relaxed)",
        f"stale {name}",
    )
