"""Check the shared native subscription loop against finite attempt traces."""
import os
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
RITSU = ROOT / "crates/ritsu"
VERUS = os.getenv("VERUS", ".tools/verus-x86-linux/verus")


def once(code, pattern, value):
    if code.count(pattern) != 1:
        raise ValueError(f"review subscription projection at {pattern}")
    return code.replace(pattern, value)


def body(driver):
    source = (RITSU / f"src/io/{driver}.rs").read_text()
    _, method = source.split("    async fn perform<R>(")
    method, _ = method.split("    pub async fn read_with<R>(")
    _, code = method.split(") -> io::Result<R> {")
    return " ".join(re.sub(r"//[^\n]*", "", code).split())


def project(code):
    # Keep branches, listener moves and loop control. The trace supplies
    # operation outcomes and the failure observed at each retry check.
    code = once(code, "loop {", LOOP)
    code = once(code, "match op(&self.fd)", "match attempt.kind")
    code = once(code, "Err(e) if e.kind() == io::ErrorKind::Interrupted", "Kind::Interrupted")
    code = once(code, "Err(e) if e.kind() == io::ErrorKind::WouldBlock", "Kind::Blocked")
    code = once(code, "result => return result,", "Kind::Done => return End::Done(index),")
    code = once(code, "retry_interrupted(self.reactor.failure.get().copied())?;",
                "if retry_interrupted(attempt.failure).is_err() {return End::Failed(index);}")
    code = once(code, "retry_interest(&mut listener, self.reactor.failure.get().copied())?",
                "(match retry_interest(&mut listener,attempt.failure) {Ok(x)=>x,Err(_)=>return End::Failed(index)})")
    code = once(code, "source.listen()", "index")
    code = once(code, "wait.await;", """assert(attempt.failure.is_none());
        assert(previous == Some(wait));
        assert(wait < index);
        assert(trace@[wait as int].kind == Kind::Blocked);
        assert(owed == Some(wait));
        physical::settle(attempt.after_poll,attempt.peer,wait,index);
        proof { owed = None; }""")
    if code.count("crate::coop::checkpoint().await;") != 3 or not code.endswith("} }"):
        raise ValueError("review suspension boundaries")
    code = code.replace("crate::coop::checkpoint().await;", "")
    return code[:-1] + "End::Prefix(listener) }"


HEADER = '''
include!("readiness.rs");
verus! {
#[derive(Copy,Clone)]
enum Kind { Interrupted, Blocked, Done }
#[derive(Copy,Clone)]
struct Attempt { kind:Kind, failure:Option<u8>, after_poll:bool, peer:bool }
enum End { Done(usize), Failed(usize), Prefix(Option<usize>) }

fn run(trace:&Vec<Attempt>) -> (out:End)
    ensures match out {
        End::Done(i)=>i<trace@.len() && trace@[i as int].kind==Kind::Done,
        End::Failed(i)=>i<trace@.len() && trace@[i as int].failure.is_some()
            && trace@[i as int].kind!=Kind::Done,
        End::Prefix(_)=>forall|j:int| 0<=j<trace@.len() ==>
            #[trigger] trace@[j].failure.is_none() && trace@[j].kind!=Kind::Done,
    },
{
'''
LOOP = '''
    let mut cursor=0usize;
    let ghost mut expected=None::<usize>;
    let ghost mut owed=None::<usize>;
    while cursor<trace.len()
        invariant cursor<=trace@.len(),listener==expected,owed.is_none(),
            forall|j:int| 0<=j<cursor ==> #[trigger] trace@[j].failure.is_none() && trace@[j].kind!=Kind::Done,
            match expected { Some(k)=>k<cursor && trace@[k as int].kind==Kind::Blocked,None=>true },
        decreases trace@.len()-cursor,
    {
        let index=cursor;
        let attempt=trace[index];
        cursor+=1;
        let ghost previous=expected;
        proof {
            if attempt.kind==Kind::Blocked {
                owed=expected;
                expected=if expected.is_none() {Some(index)} else {None};
            }
        }
'''


def verify():
    code = body("linux")
    if code != body("kqueue"):
        raise ValueError("native drivers diverged")
    with tempfile.TemporaryDirectory(dir=ROOT / ".tools") as directory:
        path = Path(directory) / "subscription.rs"
        # Expand the nested includes relative to the original proof root.
        header = HEADER.replace('"readiness.rs"', '"' + str(RITSU / "proofs/readiness.rs") + '"')
        header = 'mod physical { include!("' + str(RITSU / "proofs/native_subscription.rs") + '"); }\n' + header
        path.write_text(header + project(code) + "\n}")
        subprocess.run([VERUS, path], check=True)
        for old, new, reason in [
            ("listener = Some(index);", "listener = None;", "invariant"),
            ("assert(attempt.failure.is_none());", "let wait=index; assert(attempt.failure.is_none());", "assertion failed"),
            ("retry_interest(&mut listener,attempt.failure)", "retry_interest(&mut listener,None::<u8>)", "assertion failed"),
        ]:
            mutant = once(project(code), old, new)
            path.write_text(header + mutant + "\n}")
            result = subprocess.run([VERUS, path], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            if result.returncode == 0 or reason not in result.stdout or "verification results::" not in result.stdout:
                raise RuntimeError(result.stdout)
            print("Rejected subscription mutation at", old)


if __name__ == "__main__":
    verify()
