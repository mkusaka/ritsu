"""Change children.rs, which JoinSet is made of, to wrong rules. The proof has to refuse each one."""
from pathlib import Path
import runpy

ROOT = Path(__file__).resolve().parents[1]
refuse = runpy.run_path(str(ROOT / "scripts/wrong_rules.py"))["refuse"]

REMOVE = """                #[cfg(verus_only)]
                proof_with! { Tracked(&mut hand) }
                self.tasks.remove(key);
"""
PUSH = """        #[cfg(verus_only)]
        proof_with! { Tracked(&mut hand) }
        self.ready.push(key);
"""
WRONG = [
    ("a new child is not in the queue", PUSH, ""),
    ("a new child is in the queue twice", PUSH, PUSH + PUSH),
    ("a joined child stays in the set", REMOVE, ""),
    ("a child whose output came is polled again", "                return Some((key, result));\n", """                #[cfg(verus_only)]
                proof! { hand.arrived(key); }
                continue;
"""),
    ("a child is removed before its output is there", "            if let Poll::Ready(result) = result {\n", """            if let Poll::Pending = &result {
                #[cfg(verus_only)]
                proof_with! { Tracked(&mut hand) }
                self.tasks.remove(key);
            }
            if let Poll::Ready(result) = result {
"""),
    ("a key is forgotten", "            // No suspension between removing", """            if key.index == 0 {
                continue;
            }
            // No suspension between removing"""),
    ("a second key is taken before the first is used", "            // No suspension between removing", """            #[cfg(verus_only)]
            proof_with! { Tracked(&mut hand) }
            let _second = self.ready.take();
            // No suspension between removing"""),
    ("a child signals for another one", "Ready::completion(&self.ready, key)", "Ready::completion(&self.ready, Key { index: 0, ..key })"),
    ("the set ends while children are left", "while !self.tasks.is_empty() {", "while self.tasks.is_empty() {"),
    ("the output comes with another key", "return Some((key, result));", "return Some((Key { index: 0, ..key }, result));"),
]


if __name__ == "__main__":
    refuse("crates/ritsu", "src/runtime/children.rs", "proofs/children.rs", WRONG)
