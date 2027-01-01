"""Change the choice of the queue to wrong rules. The proof has to refuse each one."""
from pathlib import Path
import runpy

ROOT = Path(__file__).resolve().parents[1]
refuse = runpy.run_path(str(ROOT / "scripts/wrong_rules.py"))["refuse"]

WRONG = [
    ("discard a drained candidate", "self.assign(target, lengths, groups, task);", "let _ = task;"),
    ("overwrite a group instead of appending", "groups[self.place(home, lengths)].push(task);", "let i = self.place(home, lengths); groups[i].clear(); groups[i].push(task);"),
    ("a stuck worker gets tasks", "!(asleep | stuck)", "!asleep"),
    ("a sleeping worker gets tasks", "!(asleep | stuck)", "!stuck"),
    ("the worker itself cannot take part", " | (1 << me);", ";"),
    ("a task is not counted", "        lengths[chosen] = lengths[chosen].saturating_add(1);\n", ""),
    ("the shortest queue is not looked for again", "if chosen == self.shortest {", "if false {"),
    ("a sleeping home is woken", "} else if has(self.asleep, home) {\n            self.me", "} else if has(self.asleep, home) {\n            home"),
    ("a stuck home sends its tasks to the worker itself", "} else if has(self.asleep, home) {", "} else if true {"),
    ("a home gets tasks without a limit", '        if self\n            .limits\n            .is_too_long(lengths[wanted], lengths[self.shortest])\n        {', "        if false {"),
    ("the limit is compared the other way round", "is_too_long(lengths[wanted], lengths[self.shortest])", "is_too_long(lengths[self.shortest], lengths[wanted])"),
    ("the slack is not scaled", "+ slack * den", "+ slack"),
    ("the last of equal queues wins", "lengths[worker] < lengths[best]", "lengths[worker] <= lengths[best]"),
    ("one worker is left out of the search", "    let mut step = 1;\n", "    let mut step = 2;\n"),
]


if __name__ == "__main__":
    refuse("crates/ritsu-core-proto", "../ritsu/src/core/place.rs", "proofs/place.rs", WRONG)
