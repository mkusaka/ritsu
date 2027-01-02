"""Reject wrong rules in the production scope and child registries."""
from pathlib import Path
import runpy

refuse = runpy.run_path(str(Path(__file__).with_name("wrong_rules.py")))["refuse"]
CORE = "crates/ritsu-core-proto"


def supervisor_controls():
    for routine, wrong in [
        ("begin", [("start over an outstanding run", "_ => return None,", "_ => {}")]),
        ("stop", [("leave a cancelled run eligible", "let mut previous = Self::Stopping;",
                   "let Self::Running { since, .. } = *self else { return None }; let mut previous = Self::Waiting(since);")]),
        ("finish", [("ignore shutdown after a stop", "return Err(reason);", "return Ok(None);")]),
        ("charge", [
            ("exceed the restart limit", "recent.len() >= max", "recent.len() > max"),
            ("forget the newest restart", "recent.push_back(now);", ""),
            ("expire a live restart", "!expired(recent[0])", "expired(recent[0])"),
        ]),
    ]:
        refuse("crates/ritsu", "src/supervisor/restarts.rs", "proofs/supervisor_runs.rs", wrong,
               "--verify-only-module", "restarts", "--verify-function", f"*{routine}")


if __name__ == "__main__":
    supervisor_controls()
    refuse(CORE, "../ritsu/src/core/term/steps.rs", "proofs/term.rs", [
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
    refuse(CORE, "../ritsu/src/core/group/ordered.rs", "proofs/ordered_group.rs", [
        ("prepend a new child", "children.push_back(task);", "children.push_front(task);"),
        ("pass a nonempty group", "if children.len() == 0", "if children.len() <= 1"),
        ("remove the newest child", "children.pop_front();", "children.pop_back();"),
        ("lose a joined result", "results.0.push(result);", ""),
        ("reverse result order", "results.0.push(result);", "results.0.insert(0, result);"),
        ("drop all joined results", "std::mem::swap(&mut results.0, &mut out);", ""),
    ])
    refuse(CORE, "../ritsu/src/core/scope/places.rs", "proofs/scope_places.rs", [
        ("overwrite a newer alarm", "(false, Some(_)) = (again, &*place)", "(true, Some(_)) = (again, &*place)"),
        ("offer a refused future to the runtime", "Some(_) => Err(future),", "Some(_) => start(future),"),
        ("ignore expiry while waiting", "Poll::Ready(error) => Poll::Ready(Err(error)),", "Poll::Ready(_) => Poll::Pending,"),
        ("lose a granted seat", "ready => ready,", "ready => Poll::Pending,"),
        ("abandon the scope on refusal", "let seat = seat?;\n    *held = None;", "*held = None;\n    let seat = seat?;"),
        ("leave two cleanup owners", "*held = None;", ""),
        ("forget the pair on drop", "pair.take()", "None"),
    ])
    refuse(CORE, "../ritsu/src/core/slab.rs", "proofs/slab.rs", [
        ("grow past the last place", "self.places() < limit", "self.places() <= limit"),
        ("issue index zero on growth", 'return u32::try_from(self.entries.len() - 1).expect("too many entries");', 'return 0;'),
        ("offer the live slot again", "self.free = next;", "self.free = Some(slot);"),
        ("forget the rest of the free stack", "self.free = next;", "self.free = None;"),
        ("free a different slot", "self.free = Some(slot);", "self.free = Some(0);"),
        ("borrow the wrong payload", "match self.entries.get_mut(slot as usize)", "match self.entries.get_mut(0)"),
    ])
