"""Change src/duty.rs of the prototype to wrong rules. The proof has to refuse each one."""
from pathlib import Path
import os
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
CRATE = ROOT / "crates/ritsu-core-proto"
VERUS = os.getenv("VERUS", ".tools/verus-x86-linux/verus")

RELIEVE = """        if self.watched && self.marks.counted(me) == 0 {
            let deep = self.marks.deep(me);
            if deep != 0 {
                sleeper.note(Note::Relieves);
                if let Some(ring) = self.marks.relieve(me, deep.trailing_zeros() as usize) {
                    sleeper.ring(self.marks.find(ring));
                }
            }
        }
"""
REST = """        if self.marks.is_resting(me) {
            if let Some(resting) = self.marks.take_resting(me) {
                if let Some(ring) = self.marks.relieve(me, resting) {
                    sleeper.ring(self.marks.find(ring));
                }
            }
        }
"""
CLEAR = "        self.marks.clear_asleep(me);\n"
# The first three are like the versions that were in use before the proof.
WRONG = [
    ("nobody hands the limit on", RELIEVE, ""),
    ("only a worker that slept hands its duties on", """            self.rest(me, sleeper);
        }
        // Also after finding work at once.
        self.leave(me, sleeper);
""", """            self.rest(me, sleeper);
            self.leave(me, sleeper);
        }
"""),
    ("the last limit is given up for a moment", "            let left = self.leave_unless_last(me);\n", """            self.marks.uncount(me);
            let left = self.marks.counted(me) > 0;
            if !left {
                self.marks.count(me);
            }
"""),
    ("the last limit can be given up", "while seen > 1 {", "while seen > 0 {"),
    ("the watcher that rests is not told", REST, ""),
    ("the duties are handed on before the bit is cleared", CLEAR + REST + RELIEVE, REST + RELIEVE + CLEAR),
    ("a sleeper without a limit has no bit", "            self.marks.set_deep(me);\n            // A watcher", "            // A watcher"),
    ("the watcher is not looked for again after the bit", "let watched = self.marks.is_watched(me);", "let watched = true;"),
    ("a limit is not counted", "            self.marks.count(me);\n", ""),
    ("the count goes before the duty of the watcher", """                self.marks.end_watch(me);
                self.marks.uncount(me);
""", """                self.marks.uncount(me);
                self.marks.end_watch(me);
"""),
    ("the watcher keeps its number after it left", "                self.marks.end_watch(me);\n", ""),
    ("the watcher rests without a second look", "if self.marks.are_asleep(self.all, me) {", "if true {"),
    ("the watcher rests before it says so", "                self.marks.set_resting(me);\n", ""),
    ("the watcher rests although one is awake", "let all = u64::MAX >> (MOST - workers);", "let all = u64::MAX >> (MOST - workers) >> 1;"),
    ("a sleeper sleeps on although it could not leave", """            if left {
                self.park(me, sleeper, false, true);
            }
""", "            self.park(me, sleeper, false, true);\n"),
    ("a sleeper looks before its bit is set", """        self.enter(me);
        // Everything queued before the bit was visible is seen here.
        if !sleeper.ends() && !sleeper.has_work(me) && !self.others_wait(me, sleeper) {
""", """        let found = sleeper.has_work(me);
        self.enter(me);
        if !found {
"""),
    ("a worker sleeps although it found work", "!sleeper.ends() && !sleeper.has_work(me) && !self.others_wait(me, sleeper)", "!sleeper.ends() && !self.others_wait(me, sleeper)"),
    ("a worker sleeps again without a look", "if watched && self.is_over(me, sleeper) {", "if watched && false {"),
    ("the watcher sleeps again without a look", """                if self.is_over(me, sleeper) {
                    return;
                }
""", ""),
    ("a worker that ends sleeps without a look", """        if !sleeper.has_work(me) {
            // Others""", """        if true {
            // Others"""),
    ("a worker beyond the last is woken", "self.marks.aim(asleep.trailing_zeros() as usize)", "self.marks.aim(1 + asleep.trailing_zeros() as usize)"),
    ("a worker counts as searching while it sleeps", "        self.marks.set_asleep(me);\n        self.found(me);\n", "        self.marks.set_asleep(me);\n"),
    ("a worker stops to search before its bit is set", "        self.marks.set_asleep(me);\n        self.found(me);\n", "        self.found(me);\n        self.marks.set_asleep(me);\n"),
    ("a new source is ignored", "        self.marks.is_used(by)\n            && ", "        false && self.marks.is_used(by)\n            && "),
    ("a new source is noticed only while somebody waits", "            && !self.marks.is_waited_for(by)\n", "            && self.marks.is_waited_for(by)\n"),
    ("a call for events ends without a look at the sleepers", "        if self.marks.is_searched(by) {\n", "        if true {\n"),
    ("a call for events gives up although somebody sleeps", "            if asleep == 0 {\n", "            if asleep != 1 {\n"),
    ("a worker takes the role without a look at the sources", "        self.marks.has_use(me)\n            && !self", "        !self"),
    ("the watcher leaves the free role to others", "sleep_and_look(me, sleeper, true)", "sleep_and_look(me, sleeper, false)"),
    ("a worker leaves the free role without a look at the others", "|| self.marks.do_all_sleep(self.all, me))", "|| false)"),
    ("a new source is ignored although all sleep", "|| self.marks.is_all_asleep(self.all, by))", "|| false)"),
    ("a worker parks before it writes down where", """        self.marks.make_bed(me, in_queue);
        let waited = self.marks.try_park(me);
""", """        let waited = self.marks.try_park(me);
        self.marks.make_bed(me, in_queue);
"""),
    ("a worker writes down the wrong place", "self.marks.make_bed(me, in_queue);", "self.marks.make_bed(me, false);"),
    ("a worker waits although its token was set", "        if waited {\n", "        if true {\n"),
    ("the role ends before the token is taken", """        let woken = self.marks.take_token(me);
        if in_queue {
            self.marks.end_role(me);
""", """        if in_queue {
            self.marks.end_role(me);
        }
        let woken = self.marks.take_token(me);
        if in_queue {
"""),
    ("the role is kept after the wait", "        if in_queue {\n            self.marks.end_role(me);\n", "        if in_queue {\n"),
    ("the token is not taken", "let woken = self.marks.take_token(me);", "let woken = false;"),
    ("a worker sleeps without a look at the offers", " && !self.others_wait(me, sleeper) {", " {"),
    ("a worker looks at the offers before its bit is set", """        self.enter(me);
        // Everything queued before the bit was visible is seen here.
        if !sleeper.ends() && !sleeper.has_work(me) && !self.others_wait(me, sleeper) {
""", """        let others = self.others_wait(me, sleeper);
        self.enter(me);
        if !sleeper.ends() && !sleeper.has_work(me) && !others {
"""),
    ("a worker skips a queue with an offer", "            offers &= offers - 1;\n", "            offers &= offers - 1;\n            offers &= offers - (offers > 0) as u64;\n"),
    ("a worker believes an offer to be over without a look", "            if sleeper.waits_at(me, peer) {\n", "            if peer > 0 && sleeper.waits_at(me, peer) {\n"),
    ("spare work is shown by nothing", """            Err(pile) => Some(self.marks.offer(pile)),
""", """            Err(_) => None,
"""),
    ("no look into the queue after the look at the others", "        sleeper.patrol(me);\n        sleeper.has_work(me)\n", "        sleeper.patrol(me);\n        false\n"),
    ("a worker whose bit was taken sleeps on", "        sleeper.has_work(me) || !self.marks.sees_bit(me) || sleeper.ends()", "        sleeper.has_work(me) || sleeper.ends()"),
]


def verify(folder, text):
    (folder / "src/duty.rs").write_text(text)
    # The rules and the shared memory do not change, and proofs/watch.rs is checked on its own.
    command = [VERUS, folder / "proofs/watch.rs", "--verify-only-module", "duty"]
    return subprocess.run(command, cwd=ROOT, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)


def check_pushes():
    """Tasks are added to a queue in one place, which says so to the caller."""
    text = (CRATE / "src/runtime.rs").read_text()
    begin = text.index("impl Locked<'_> {")
    end = text.index("\n}\n", begin)
    outside = text[:begin] + text[end:]
    for adds in ("Queued::at(", "queue.movable.push", "queue.movable.extend", "queue.pinned.push", "queue.latest.replace", "queue.push"):
        if adds in outside:
            raise SystemExit(f"runtime.rs adds a task outside of Locked: {adds}")


def main():
    check_pushes()
    source = (CRATE / "src/duty.rs").read_text()
    with tempfile.TemporaryDirectory(dir=ROOT / ".tools") as folder:
        folder = Path(folder)
        for name in ("src", "proofs"):
            (folder / name).mkdir()
        (folder / "proofs/watch.rs").write_text((CRATE / "proofs/watch.rs").read_text())
        result = verify(folder, source)
        if result.returncode:
            raise SystemExit(result.stdout)
        for reason, old, new in WRONG:
            if source.count(old) != 1:
                raise SystemExit(f"review the text of: {reason}")
            result = verify(folder, source.replace(old, new))
            # A wrong rule and not a program that does not compile.
            refused = "precondition not satisfied", "postcondition not satisfied", "invariant not satisfied"
            if result.returncode == 0 or not any(r in result.stdout for r in refused) or "verification results::" not in result.stdout:
                raise SystemExit(f"not refused: {reason}\n{result.stdout}")
            print("Rejected:", reason)
    print(f"Rejected {len(WRONG)} wrong rules")


if __name__ == "__main__":
    main()
