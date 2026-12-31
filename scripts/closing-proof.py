"""Reject wrong admission, drain and last-wake rules in the shared roll bodies."""
from pathlib import Path
import runpy

ROOT = Path(__file__).resolve().parents[1]
refuse = runpy.run_path(str(ROOT / "scripts/wrong_rules.py"))["refuse"]

WRONG = [
    ("let refusal outrank immediate stop", "    Refusing,\n    /// Stop polling and finish refusing admission before cancelling.\n    Stopping,", "    Stopping,\n    Refusing,"),
    ("decode immediate stop as grace", "2 => Stage::Stopping,", "2 => Stage::Refusing,"),
    ("poll again during immediate refusal", "Self::Stopping | Self::Ending", "Self::Ending"),
    ("park before cancellation", "self.stops_polling() ||", "matches!(self, Self::Ending) ||"),
    ("stop polling during grace", "Self::Stopping | Self::Ending", "Self::Refusing | Self::Stopping | Self::Ending"),
    ("accept a task after refusal", "if self.ending || kind == Kind::Task {", "if self.ending {"),
    ("remove a different roll member", "self.live.remove(place)", "self.live.remove(0)"),
    ("return another member's slot", "Ok(slot)", "Ok(0)"),
    ("forget a sweep during grace", "self.left += 1;", "self.left += 0;"),
    ("skip a live member in the recount", "count += 1;", "count += 0;"),
    ("pass a nonempty roll", "&& self.left == 0", "&& self.left <= 1"),
    ("pass before pinned retirement", "self.refusing && self.pinned_gone &&", "self.refusing &&"),
    ("reuse another closer's number", "self.next += 1;", "self.next += 0;"),
    ("replace the newest closer instead", "Some(id) => id,", "Some(_) => self.next,"),
    ("leave the wake batch behind", "std::mem::swap(&mut self.wakers, &mut batch);", ""),
    ("stop before worker one", "while *passed < rolls.count()", "while *passed < rolls.count() && *passed != 1"),
    ("report an unfinished scan as ready", "if !observed(rolls, *passed) {\n            return false;",
     "if !observed(rolls, *passed) {\n            return true;"),
    ("accept work of the runtime after the end", "if self.ending || kind == Kind::Task {", "if kind == Kind::Task {"),
    ("report success with the tasks of all rolls but the last", "left = left.saturating_add(listed(rolls, at));", "left = listed(rolls, at);"),
    ("report success without a look at the last roll", "while at < rolls.count() {", "while at + 1 < rolls.count() {"),
    ("lose the refusal wake", "self.left = self.count();\n        }\n        self.toll()",
     "self.left = self.count();\n        }\n        Toll(false)"),
    ("lose the last removal wake", "return (member, self.toll());", "return (member, Toll(false));"),
    ("lose the last pinned wake", "self.pinned_gone = true;\n        self.toll()",
     "self.pinned_gone = true;\n        Toll(false)"),
]


if __name__ == "__main__":
    refuse("crates/ritsu-core-proto", "src/closing_steps.rs", "proofs/closing.rs", WRONG,
           also=("proofs/slab.rs", "src/slab.rs"))
