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


def body(poll):
    source = (RITSU / "src/io/readiness.rs").read_text()
    if poll:
        _, method = source.split("    fn poll_retry<R>(")
        method, _ = method.split("\n}\n\nimpl<T: AsFd>", 1)
        _, code = method.split(") -> Poll<io::Result<R>> {")
    else:
        _, method = source.split("    async fn run<R>(")
        method, _ = method.split("    fn poll<R>(")
        _, code = method.split(") -> io::Result<R> {")
    return " ".join(re.sub(r"//[^\n]*", "", code).split())


def project(code, poll=False):
    if poll:
        # Slot is carried between calls. A Pending return corresponds
        # to the next trace attempt only after an external resumption.
        code = "let mut listener = None; " + code.replace("*slot", "listener")
        code = once(code, "retry_interest(slot,", "retry_interest(&mut listener,")
        code = once(code, "Some(mut wait)", "Some(wait)")
        code = once(code, "if Pin::new(&mut wait).poll(cx).is_pending() {",
                    "wait.await; if pending {")
        code = once(code, "return Poll::Pending;", "continue;")
        code = once(code, "Poll::Ready(result)", "result")
        code = once(code, "self.source.polls.subscribe()", "self.source.futures.listen()")
        code = once(code, "ready!(poll_budget(slot, cx, false)); loop {",
                    "coop::checkpoint().await; loop {")
        code = once(code, "continue; } ready!(poll_budget(slot, cx, false));",
                    "continue; } coop::checkpoint().await;")
    # An interruption may suspend earlier without a budget, but leaves the
    # same listener in place. The trace counts attempts, not scheduler polls.
    retry = "retry_interrupted(self.failure.get().copied())?; "
    checkpoint = "ready!(poll_budget(slot, cx, true));" if poll else "coop::retry_interrupted().await;"
    code = once(code, retry + checkpoint, retry + "coop::checkpoint().await;")
    code = once(code, "let mut listener = None;", "let mut listener = None::<usize>;")
    # Keep branches, listener moves and loop control. The trace supplies
    # operation outcomes and the failure observed at each retry check.
    loop = LOOP
    if poll:
        loop = once(loop, "{Some(index)} else {None}",
                    "{Some(index)} else if pending {expected} else {None}")
    else:
        # Each observation is a cut in one direction's modification order.
        # Charge reports during the syscall and enrollment to the earlier cut.
        loop = once(loop, "let mut cursor", "let mut word=initial_report; let mut cursor")
        loop = once(loop, "listener==expected,", """listener==expected,
            missed.is_some() ==> cursor>0 && expected==Some((cursor-1) as usize)
                && (trace@[cursor-1].reports==0 || missed.unwrap()<word || word==usize::MAX),""")
        feature = '#[cfg(feature = "retained-readiness")] '
        code = once(code, feature + "let mut missed = None;", "let mut missed = None::<usize>;")
        code = once(code, feature + "let seen =", "let seen =")
        code = once(code, feature + "let reuse =", "let reuse =")
        code = once(code, '#[cfg(not(feature = "retained-readiness"))] let reuse = false; ', "")
        code = once(code, feature + "{ missed = Some(seen); }", "missed = Some(seen);")
        code = once(code, "self.source.generation(listener.is_some())", "word")
        code = once(code, "match op(self.fd, reuse)", """if reuse {
            assert(index>0 && previous==Some((index-1) as usize));
            assert(trace@[index-1].kind==Kind::Blocked && trace@[index-1].reports==0);
            assert(seen < usize::MAX);
        }
        word=reports(word,attempt.reports);
        match op(self.fd)""")
    code = once(code, "loop {", loop)
    code = once(code, "match op(self.fd)", "match attempt.kind")
    code = once(code, "Err(e) if e.kind() == io::ErrorKind::Interrupted", "Kind::Interrupted")
    code = once(code, "Err(e) if e.kind() == io::ErrorKind::WouldBlock", "Kind::Blocked")
    code = once(code, "result => return result,", "Kind::Done => return End::Done(index),")
    code = once(code, "retry_interrupted(self.failure.get().copied())?;",
                "if retry_interrupted(attempt.failure).is_err() {return End::Failed(index);}")
    code = once(code, "retry_interest(&mut listener, self.failure.get().copied())?",
                "(match retry_interest(&mut listener,attempt.failure) {Ok(x)=>x,Err(_)=>return End::Failed(index)})")
    code = once(code, "self.source.futures.listen()", "index")
    code = once(code, "wait.await;", """assert(attempt.failure.is_none());
        assert(previous == Some(wait));
        assert(wait < index);
        assert(trace@[wait as int].kind == Kind::Blocked);
        assert(owed == Some(wait));
        queue=physical::settle(queue,attempt.after_poll,attempt.peer,wait,index,attempt.edits,false);
        proof { owed = None; }""")
    if code.count("coop::checkpoint().await;") != 3 or not code.endswith("} }"):
        raise ValueError("review suspension boundaries")
    code = code.replace("coop::checkpoint().await;", "")
    if poll:
        # An unresolved registration has no delivery witness yet.
        code = once(code, "queue=physical::settle(queue,attempt.after_poll,attempt.peer,wait,index,attempt.edits,false);",
                    "")
    # The retry helper leaves a retained listener in place on failure.
    # Drop it on either terminal path. Pending keeps the slot instead.
    terminal = """if let Some(ticket)=listener {
        assert(ticket<index);
        queue=physical::settle(queue,attempt.after_poll,attempt.peer,ticket,index,attempt.edits,true);
    }"""
    if code.count("End::Failed(index)") != 2:
        raise ValueError("review failure exits")
    for kind in ("Failed", "Done"):
        result = f"return End::{kind}(index)"
        code = code.replace(result, "{" + terminal + result + "}")
    if poll:
        code = once(code, "let mut queue=physical::initial();",
                    "let mut hand=physical::empty_hand();")
        code = once(code, "queue.fits(cursor),", "")
        code = once(code, "proof { queue.advance(index); }", "")
        code = once(code, "listener==expected,",
                    "listener==expected,hand.agrees(cursor,listener),")
        code = once(code, "let attempt=trace[index];", """let attempt=trace[index];
            hand=physical::defer_hand(hand,cursor,listener,attempt.deferred);
            hand=physical::delivered(hand,cursor,listener,attempt.delivered);
            let pending=attempt.pending && !hand.was_notified();
            proof { hand.idle(index,listener); }""")
        code = once(code, "listener = Some(index);",
                    "hand=physical::enroll(hand,index,attempt.peer); listener = Some(index);")
        code = once(code, "assert(previous == Some(wait));", """assert(previous == Some(wait));
            hand=physical::resume(hand,wait,index,attempt.peer,pending,false,attempt.edits);""")
        if code.count("assert(ticket<index);") != 3:
            raise ValueError("review poll retirement sites")
        code = code.replace("assert(ticket<index);", """assert(ticket<index);
            let _closed=physical::resume(hand,ticket,index,attempt.peer,false,true,attempt.edits);""")
        stale = "queue=physical::settle(queue,attempt.after_poll,attempt.peer,ticket,index,attempt.edits,true);"
        if code.count(stale) != 3:
            raise ValueError("review terminal hand history")
        code = code.replace(stale, "")
        if "queue=" in code or "physical::settle(" in code:
            raise ValueError("duplicate hand history")
    if not poll:
        # Placement belongs to the subscribing syscall.
        for key, retiring in (("wait", "false"), ("ticket", "true")):
            fallback = (f"queue=physical::settle(queue,attempt.after_poll,attempt.peer,"
                        f"{key},index,attempt.edits,{retiring});")
            if code.count(fallback) != (3 if retiring == "true" else 1):
                raise ValueError("review direct listener cuts")
            code = code.replace(fallback, f"""let origin:Attempt<'_>=trace[{key}];
                edge=embedded::apply(edge,origin.before);
                let slot=if use_inline {{embedded::available(&edge)}} else {{None}};
                if let Some(start)=slot {{
                    edge=embedded::settle(start,attempt.after_poll,{key},index,
                        attempt.direct_edits,{retiring});
                }} else {{
                    edge=embedded::apply(edge,attempt.direct_edits);
                    {fallback}
                }}""")
    return code[:-1] + "End::Prefix(listener) }"


HEADER = '''
include!("readiness.rs");
verus! {
#[derive(Copy,Clone)]
enum Kind { Interrupted, Blocked, Done }
#[derive(Copy,Clone)]
struct Attempt<'a> {
    reports:usize, before:&'a Vec<embedded::EdgeEdit>, direct_edits:&'a Vec<embedded::EdgeEdit>,
    delivered:Option<usize>, deferred:&'a Vec<usize>, edits:&'a Vec<physical::Edit>, kind:Kind, failure:Option<u8>, after_poll:bool, peer:bool, pending:bool }
enum End { Done(usize), Failed(usize), Prefix(Option<usize>) }

fn run(trace:&Vec<Attempt<'_>>,use_inline:bool,initial_report:usize) -> (out:End)
    ensures match out {
        End::Done(i)=>i<trace@.len() && trace@[i as int].kind==Kind::Done,
        End::Failed(i)=>i<trace@.len() && trace@[i as int].failure.is_some()
            && trace@[i as int].kind!=Kind::Done,
        End::Prefix(_)=>forall|j:int| 0<=j<trace@.len() ==>
            (#[trigger] trace@[j]).failure.is_none() && trace@[j].kind!=Kind::Done,
    },
{
'''
LOOP = '''
    let mut queue=physical::initial();
    let mut edge=embedded::initial();
    let mut cursor=0usize;
    let ghost mut expected=None::<usize>;
    let ghost mut owed=None::<usize>;
    while cursor<trace.len()
        invariant cursor<=trace@.len(),queue.fits(cursor),edge.valid(),listener==expected,owed.is_none(),
            forall|j:int| 0<=j<cursor ==> (#[trigger] trace@[j]).failure.is_none() && trace@[j].kind!=Kind::Done,
            match expected { Some(k)=>k<cursor && trace@[k as int].kind==Kind::Blocked,None=>true },
        decreases trace@.len()-cursor,
    {
        let index=cursor;
        proof { queue.advance(index); }
        let attempt=trace[index];
        cursor+=1;
        let ghost previous=expected;
        proof {
            assert(attempt==trace@[index as int]);
            if attempt.kind!=Kind::Done && attempt.failure.is_none() {
                assert forall|j:int| 0<=j<cursor implies
                    (#[trigger] trace@[j]).failure.is_none() && trace@[j].kind!=Kind::Done by {
                    if j>=index { assert(j==index); }
                }
            }
            if attempt.kind==Kind::Blocked {
                owed=expected;
                expected=if expected.is_none() {Some(index)} else {None};
            }
        }
'''


def check_budget(source):
    _, rest = source.split("fn poll_budget(")
    code, _ = rest.split("\n}\n", 1)
    body = " ".join(re.sub(r"//[^\n]*", "", code).split())
    if body != ("slot: &mut Option<Listener>, cx: &mut Context<'_>, interrupted: bool) -> Poll<()> { "
                "let budget = if interrupted { coop::poll_retry_interrupted(cx) } "
                "else { coop::poll_checkpoint(cx) }; "
                "if budget.is_ready() { return Poll::Ready(()); } "
                "if let Some(wait) = slot { let _ = Pin::new(wait).poll(cx); } Poll::Pending"):
        raise ValueError("review deferred refresh")


def check_release(source):
    _, rest = source.split("    fn poll<R>(")
    method, _ = rest.split("    fn poll_retry<R>(")
    _, code = method.split(") -> Poll<io::Result<R>> {")
    body = " ".join(re.sub(r"//[^\n]*", "", code).split())
    if body != ("let result = ready!(self.poll_retry(slot, cx, op)); "
                "if let Some(wait) = slot.take() { "
                "let _ = crate::blocking::isolated(|| drop(wait)); } Poll::Ready(result) }"):
        raise ValueError("review terminal listener release")


def check_broadcast(source):
    # Guard the ordered-map projection and callback lock scopes.
    def compact(text):
        return re.sub(r"\s+", "", re.sub(r"//[^\n]*", "", text))

    code = compact(source)
    for expected in [
        """fn notify_guarded(state: &Mutex<Self>) -> usize {
        let (head, tail) = {
            let mut queue = state.lock().unwrap();
            if empty_event(&queue.head, &queue.tail) {
                return 0;
            }
            queue.batch()
        };
        let count = usize::from(head.is_some()) + tail.len();
        if let Some((_, Some(waker))) = head {
            wake_committed(waker);
        }
        for waker in tail.into_values().flatten() {
            wake_committed(waker);
        }
        count
    }""",
        """fn batch(&mut self) -> (Head<Option<Waker>>, Tail<Option<Waker>>) {
        detach_event(&mut self.head, &mut self.tail)
    }""",
        """fn wake_committed(waker: Waker) {
    let _ = crate::blocking::isolated(|| waker.wake());
}""",
        """let this = self.get_mut();
        if !listening(this.ticket) {
            return Poll::Ready(());
        }
        let next = cx.waker().clone();
        let mut queue = this.queue.lock().unwrap();
        let EventQueue { head, tail, .. } = &mut *queue;
        let replacement = refresh_event(head, tail, &mut this.ticket, Some(next));
        drop(queue);
        match replacement {
            Ok(old) => {
                retire_observer(old);
                Poll::Pending
            }
            Err(unused) => {
                retire_observer(unused);
                Poll::Ready(())
            }
        }
    }""",
        """if listening(self.ticket) {
            let old = {
                let mut queue = self.queue.lock().unwrap();
                let EventQueue { head, tail, .. } = &mut *queue;
                cancel_event(head, tail, self.ticket)
            };
            retire_observer(old.flatten());
        }""",
    ]:
        if code.count(compact(expected)) != 1:
            raise ValueError("review event dispatch at " + expected.splitlines()[0])


def check_generation(source):
    # The trace supplies placement errors and operation outcomes, not the
    # decision to skip a call. observer-cuts.py guards publication before detach.
    code = re.sub(r"\s+", "", re.sub(r"//[^\n]*", "", source))
    for fragment in [
        '''#[cfg(feature = "retained-readiness")]
        fn generation(&self, enrolled: bool) -> usize {
            if cfg!(feature = "inline-readiness") && enrolled {
                return self.reports.fetch_add(0, Ordering::AcqRel);
            }
            self.reports.load(Ordering::Acquire)
        }''',
        '''move |fd, reuse| {
            if std::mem::replace(&mut subscribed, true) { home.settle(fd.as_fd(), interest)?; }
            if reuse { return Err(io::ErrorKind::WouldBlock.into()); } op(fd) }''',
        '#[cfg(feature = "retained-readiness")] let seen = self.source.generation(listener.is_some()); '
        '#[cfg(feature = "retained-readiness")] let reuse = unchanged(missed.take(), seen); '
        '#[cfg(not(feature = "retained-readiness"))] let reuse = false; match op(self.fd, reuse) {',
    ]:
        if code.count(re.sub(r"\s+", "", fragment)) != 1:
            raise ValueError("review report ordering at " + fragment.splitlines()[0])


def verify_broadcast():
    source = (RITSU / "src/primitives.rs").read_text()
    check_broadcast(source)
    for old, new in [
        ("queue.batch()", "queue.batch_reversed()"),
        ("tail.into_values().flatten()", "tail.into_values().rev().flatten()"),
        ("wake_committed(waker);", "drop(waker);"),
        ("isolated(|| waker.wake())", "isolated(|| drop(waker))"),
        ("drop(queue);", "let _locked = queue;"),
        ("retire_observer(unused);", "drop(unused);"),
        ("cancel_event(head, tail, self.ticket)", "cancel_event(head, tail, 0)"),
    ]:
        try:
            check_broadcast(source.replace(old, new))
        except ValueError:
            continue
        raise RuntimeError("missed event mutation at " + old)


def verify():
    verify_broadcast()
    source = (RITSU / "src/io/readiness.rs").read_text()
    check_budget(source)
    check_release(source)
    check_generation(source)
    for old, new, reason in [
        ("if let Some(wait) = slot.take()", "if let Some(wait) = slot.as_ref()", "retained listener"),
        ("let _ = crate::blocking::isolated(|| drop(wait));", "drop(wait);", "unprotected release"),
    ]:
        try:
            check_release(once(source, old, new))
        except ValueError as error:
            if str(error) != "review terminal listener release":
                raise
            print("Rejected", reason)
        else:
            raise RuntimeError(f"accepted {reason}")
    try:
        check_budget(once(source, "let _ = Pin::new(wait).poll(cx);", ""))
    except ValueError as error:
        if str(error) != "review deferred refresh":
            raise
        print("Rejected missing deferred refresh")
    else:
        raise RuntimeError("accepted a stale waker")
    code = body(False)
    poll = project(body(True), True)
    with tempfile.TemporaryDirectory(dir=ROOT / ".tools") as directory:
        path = Path(directory) / "subscription.rs"
        # Expand the nested includes relative to the original proof root.
        header = HEADER.replace('"readiness.rs"', '"' + str(RITSU / "proofs/readiness.rs") + '"')
        header = 'mod physical { include!("' + str(RITSU / "proofs/native_subscription.rs") + '"); }\n' + header
        header = 'mod embedded { include!("' + str(RITSU / "proofs/edge.rs") + '"); }\n' + header
        path.write_text(header + project(code) + "\n}")
        subprocess.run([VERUS, path], check=True)
        path.write_text(header + poll + "\n}")
        subprocess.run([VERUS, path], check=True)
        for old, new, reason in [
            ("unchanged(missed.take(), seen)", "missed.take().is_some()", "assertion failed"),
            ("missed = Some(seen);", "missed = Some(word);", "invariant"),
            ("word=reports(word,attempt.reports);", "word=reports(word,attempt.reports); word=seen;", "invariant"),
            ("listener = Some(wait);", "listener = None;", "invariant"),
            ("listener = Some(index);", "listener = None;", "invariant"),
            ("assert(attempt.failure.is_none());", "let wait=index; assert(attempt.failure.is_none());", "assertion failed"),
            ("retry_interest(&mut listener,attempt.failure)", "retry_interest(&mut listener,None::<u8>)", "assertion failed"),
        ]:
            mutant = once(poll if "Some(wait)" in old else project(code), old, new)
            path.write_text(header + mutant + "\n}")
            result = subprocess.run([VERUS, path], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            if result.returncode == 0 or reason not in result.stdout or "verification results::" not in result.stdout:
                raise RuntimeError(result.stdout)
            print("Rejected subscription mutation at", old)


if __name__ == "__main__":
    verify()
