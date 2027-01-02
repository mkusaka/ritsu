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
    ("the handle waits without a waker", "old = own.waker.replace(Some(new)),", "old = own.waker.replace(None),"),
    ("a waker that is not there will do", "if !own.waker.holds(same) {", "if own.waker.holds(same) {"),
    ("the end does not return the waker", "                let waker = own.replace(None);\n                #[cfg(verus_only)]\n                proof! { assert(waker is Some); }", "                let waker = None::<K>;\n                #[cfg(verus_only)]\n                proof! { assert(waker is Some); }"),
    ("a task retires before its output has replaced the future", "        self.stage.set(output);\n        let retired = self.retired();\n", "        let retired = self.retired();\n        self.stage.set(output);\n"),
    ("the end does not store the output", "        self.stage.set(output);\n", ""),
    ("who asks whether the task is done hears so too early", "        let done = state::is_done(old);\n        #[cfg(verus_only)]\n        proof_decl! { let tracked ended", "        let done = true;\n        #[cfg(verus_only)]\n        proof_decl! { let tracked ended"),
    ("the handle that knows of the end waits", "        if state::is_done(old) {\n            #[cfg(verus_only)]\n            proof_with! { Tracked(purse.stage.tracked_take()), Tracked(None) }\n            let stage = Owned::new(&self.stage);", "        if false {\n            #[cfg(verus_only)]\n            proof_with! { Tracked(purse.stage.tracked_take()), Tracked(None) }\n            let stage = Owned::new(&self.stage);"),
    ("a handle that comes too late leaves its waker behind", "            let own = Owned::new(&cells.waker);\n            let waker = Some(own);\n            return", "            let own = Owned::new(&cells.waker);\n            let waker = None;\n            return"),
    ("a handle that finds the end leaves its waker behind", "            if !waiting {\n", "            if false {\n"),
    ("a handle that finds the end takes the waker of the end", "            if !waiting {\n", "            if true {\n"),
    ("the waker that comes back is forgotten", "Some(mut own) => (stage, own.replace(None)),", "Some(_own) => (stage, None),"),
    ("the handle that goes away takes a waker that the end has", "if !(done && waiting) {", "if true {"),
]


def receiver_controls():
    for routine, wrong in [
        ("detach", [("late detach loses the output", "if done {", "if false {")]),
        ("finish", [("finish takes but loses a detached output", "let own = Owned::new(&cells.stage);\n            stage = Some(own);", "let _own = Owned::new(&cells.stage);\n            stage = None;")]),
        ("wait", [
            ("pending loses the receiver", "*slot = Some(side);", ""),
            ("clone panic loses the receiver", "*slot = Some(own.keep());\n                    return", "return"),
        ]),
        ("forget", [
            ("abandoned join loses the receiver", "*slot = Some(own.keep());\n                Ok(waker)", "Ok(waker)"),
            ("abandoned join discards a raced result", "Err(missed) => Err(missed.open()),", "Err(_) => Ok(None),"),
        ]),
    ]:
        refuse("crates/ritsu-core-proto", "src/task/rights.rs", "proofs/task_rights.rs", wrong,
               "--verify-only-module", "rights", "--verify-function", f"*{routine}", also=["src/state.rs"])


if __name__ == "__main__":
    receiver_controls()
    refuse("crates/ritsu-core-proto", "proofs/poll_waker.rs", "proofs/poll_waker.rs", [
        ("borrow an escaping clone", "strong: self.strong+1, clones:", "strong: self.strong, clones:"),
        ("drop a borrowed wake", "Op::WakeByRef(false) => self,", "Op::WakeByRef(false) => Self { strong: (self.strong-1) as nat, ..self },"),
    ], expected=("postcondition not satisfied",))
    refuse("crates/ritsu-core-proto", "src/task/rights.rs", "proofs/task_rights.rs", WRONG, also=["src/state.rs"])
