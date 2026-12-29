"""Reject wrong rules in the production scope and child registries."""
from pathlib import Path
import runpy

refuse = runpy.run_path(str(Path(__file__).with_name("wrong_rules.py")))["refuse"]
CORE = "crates/ritsu-core-proto"

if __name__ == "__main__":
    refuse(CORE, "src/term/steps.rs", "proofs/term.rs", [
        ("admit after expiry", "if over {\n            return Err(member);", "if false {\n            return Err(member);"),
        ("retire a different task", "self.members.remove(&number)", "self.members.remove(&0)"),
        ("lose all expiry notifications", "std::mem::swap(&mut self.waiting, &mut batch);", ""),
        ("reuse a waiter ticket", "self.next += 1;", "self.next += 0;"),
        ("replace the newest waiter", "Some(id) => id,", "Some(_) => self.next,"),
        ("park after expiry", "if over {\n            return Err(waker);", "if false {\n            return Err(waker);"),
        ("cancel another waiter", "self.waiting.remove(&id)", "self.waiting.remove(&0)"),
        ("skip the next batch", "tasks.len() == most\n}", "tasks.len() > most\n}"),
        ("visit a batch twice", "*last = Some(task.0);", "*last = None;"),
    ])
