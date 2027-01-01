"""Verify the shared-core retirement/join composition using production storage cuts."""
from pathlib import Path
import re
import subprocess
import sys
import tempfile

from rust_source import Source
from wrong_rules import ROOT, VERUS

CORE = ROOT / "crates/ritsu/src/core"
TEMPORAL = ROOT / "crates/verus-async/temporal"


def function(file, name, signature="", *, anchor=""):
    path = CORE / file
    code = path.read_text()
    bodies = [code[a:b] for n, start, a, b, _ in Source(path).functions
              if n == name and signature in code[start:a] and anchor in code[a:b]]
    if len(bodies) != 1:
        raise ValueError(f"review the definition of {file}:{name}")
    return bodies[0]


def projection(code, old, new):
    if code.count(old) != 1:
        raise ValueError(f"review the projection of {old}")
    return code.replace(old, new)


def ordered(code, *steps):
    for step in steps:
        _, token, code = code.partition(step)
        if not token:
            raise ValueError(f"review retirement sequence at {step}")


def main(args):
    clear = projection(function("task.rs", "clear_future"), "self.with(|stage| *stage = Stage::Empty);",
                       "*stage = Stage::Empty;")
    take = projection(function("task.rs", "take"), "stage.with(|stage| mem::replace(stage, Stage::Empty))",
                      "mem::replace(stage, Stage::Empty)")
    end = function("task/rights.rs", "end", "output: S")
    start, stop = "self.stage.set(output);", "let Finished { waker, stage } = self.finish();"
    ordered(end, start, "let retired = self.retired();", "finished(retired);", stop)
    publish = "{" + end[end.index(start):end.index(stop)] + "let _ = self.finish();}"
    publish = projection(publish, start, "self.stage = output;")
    publish = projection(publish, "finished(retired);", "self.unlist(retired);")
    ordered(function("task.rs", "finish", "mut running:"), "running.clear_future()",
            "running.end(Stage::Output(result), store)", "call(waker)", "later.run()", "discard(take(stage))")
    ordered(function("task/rights.rs", "finish"), "cells.word.apply(Op::Finish)", "state::must_notify(old)", "state::must_discard(old)")
    ordered(function("task/rights.rs", "wait"), "self.reclaim(side)", "Waited::Ready(stage, None, left)",
            "own.arm()", "Waited::Ready(stage, old, left)")
    ordered(function("task.rs", "join", "Poll<Result<F::Output, JoinError>>"), "self.cells.wait(side, same, clone)",
            "Waited::Ready(stage, old, left)", "Poll::Ready(output(stage))")
    ordered(function("task.rs", "detach", "side: Side<Option<Waker>>"), "self.cells.detach(side)", "discard(take(stage))")
    ordered(function("runtime.rs", "finished", "retired: Retired"), "self.home.leave_seat()", "self.unlist(retired)")
    ordered(function("runtime.rs", "retire"), "None if done => break", "self.exits.leave(me,")
    ordered(function("runtime.rs", "finish", "deadline: Option<Instant>"), "shared.exits.workers(",
            "!stuck.contains(one)", "closing::join(ended.collect(), deadline)", "stuck")
    ordered(function("runtime.rs", "end", "deadline: Option<Instant>"), "self.finish(deadline)",
            "closing::wait(shared, &shared.bell, deadline)", "closing::account(shared, &workers)")
    ordered(function("closing.rs", "join"), "thread.join()", "else {\n        return all(threads);", "wait.recv_timeout(")
    ordered(function("runtime.rs", "drop", anchor="self.threads.is_empty()"),
            "self.spawner.shared().close();", "self.finish(None);")

    root = (TEMPORAL / "core_delivery.rs").read_text()
    root = re.sub(r'(path = |include!\()"([^"]+)"',
                  lambda m: f'{m[1]}"{(TEMPORAL / m[2]).resolve()}"', root)
    body = (ROOT / "crates/ritsu-core-proto/proofs/support/retire_join.rs").read_text()
    for name, code in [("CLEAR", clear), ("TAKE", take), ("PUBLISH", publish)]:
        body = projection(body, f"/* {name} */", code)
    with tempfile.TemporaryDirectory(dir=ROOT / ".tools") as folder:
        folder = Path(folder)
        main = folder / "core_delivery.rs"
        main.write_text(root + "\nmod retire_join;\n")
        part = folder / "retire_join.rs"
        part.write_text(body)
        command = [VERUS, *args, main, "--verify-only-module", "retire_join"]
        subprocess.run(command, check=True)
        for old, new, diagnostic, name in [
            ("self.unlist(retired);\n        let _ = self.finish();",
             "let _ = self.finish();\n        self.unlist(retired);", "precondition not satisfied",
             "publishing a join result before the retirement callback"),
            ("mem::replace(stage, Stage::Empty)", "Stage::Output", "postcondition not satisfied",
             "returning a result without emptying the task cell"),
        ]:
            part.write_text(projection(body, old, new))
            refused = subprocess.run(command, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            if refused.returncode != 1 or "verification results::" not in refused.stdout or diagnostic not in refused.stdout:
                raise SystemExit(refused.stdout)
            print(f"Rejected {name}.")


if __name__ == "__main__":
    main(sys.argv[1:])
