"""Change the rights to a task to wrong rules. The proof has to refuse each one."""
from pathlib import Path
import runpy

ROOT = Path(__file__).resolve().parents[1]
refuse = runpy.run_path(str(ROOT / "scripts/wrong_rules.py"))["refuse"]

NOTIFY = """        if state::must_notify(old) {
            #[cfg(verus_only)]
            proof_with! { Tracked(purse.waker.tracked_take()), Tracked(None) }
            let own = Owned::new(&cells.waker);
            waker = Some(own);
        }
"""
WRONG = [
    ("the end does not call who waits", NOTIFY, ""),
    ("the end calls also if nobody waits", "if state::must_notify(old) {", "if true {"),
    ("the end forgets an output that nobody wants", "        if state::must_discard(old) {", "        if false {"),
    ("the end takes the output from the handle", "        if state::must_discard(old) {", "        if true {"),
    ("the handle waits without giving its waker away", "let old = cells.word.apply(Op::Join);", "let old = cells.word.apply(Op::Wake);"),
    ("the handle does not see that the end came first", "        if state::is_done(old) {\n            #[cfg(verus_only)]\n            proof_with! { Tracked(purse.stage.tracked_take()), Tracked(None) }\n            let stage = Owned::new(&cells.stage);", "        if false {\n            #[cfg(verus_only)]\n            proof_with! { Tracked(purse.stage.tracked_take()), Tracked(None) }\n            let stage = Owned::new(&cells.stage);"),
    ("the handle takes its waker while the end can", "if waiting && !state::is_done(old) {", "if false {"),
    ("a queued task is run by two", "while state::can_begin(old) {", "while true {"),
    ("the handle that goes away takes a waker that the end has", "if !(done && waiting) {", "if true {"),
]


if __name__ == "__main__":
    refuse("crates/ritsu-core-proto", "src/task/rights.rs", "proofs/task_rights.rs", WRONG, also=["src/state.rs"])
