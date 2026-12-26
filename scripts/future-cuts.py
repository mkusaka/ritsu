#!/usr/bin/env python3
"""Check the production statements projected by the set and relay proofs."""
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def compact(text):
    return re.sub(r"\s+", "", re.sub(r"//[^\n]*", "", text))


def source(path):
    return compact((ROOT / path).read_text())


def body(text, signature):
    """Extract one method, including nested Rust blocks."""
    prefix = compact(signature)
    if text.count(prefix) != 1:
        raise ValueError(f"expected one {signature}")
    tail = text.split(prefix, 1)[1].split("{", 1)[1]
    depth = 1
    for i, char in enumerate(tail):
        depth += (char == "{") - (char == "}")
        if not depth:
            return tail[:i]
    raise ValueError(f"unclosed {signature}")


def ordered(text, *operations):
    for operation in operations:
        before, found, text = text.partition(compact(operation))
        if not found or "return" in before:
            raise ValueError(f"missing, bypassed or reordered: {operation}")


def check(child, relay, weak):
    wake = body(child, "fn wake_by_ref(")
    poll = body(child, "fn poll_next_with_key(")
    publish = re.fullmatch(
        r"ifself\.queued\.swap\((true,Ordering::\w+)\)\{return;\}"
        r"letSome\(queue\)=self\.queue\.upgrade\(\)else\{return;\};"
        r"letparent=\{letmutwoken=queue\.0\.lock\(\)\.unwrap\(\);"
        r"woken\.children\.push_back\(self\.clone\(\)\);woken\.parent\.take\(\)\};"
        r"ifletSome\(parent\)=parent\{parent\.wake\(\);\}", wake)
    claim = re.findall(r"child\.queued\.swap\((false,Ordering::\w+)\);", poll)
    if not publish or len(claim) != 1:
        raise ValueError("child swap control flow changed")
    swaps = re.findall(r"cell\.swap\(((?:true|false),Ordering::\w+),Tracked", weak)
    if swaps != [publish[1], claim[0]]:
        raise ValueError("production and weak-atomic swaps differ")
    ordered(poll,
            "if self.is_empty() {return Poll::Ready(None);}",
            "self.queue.register(cx.waker()); let mut quota=self.len();",
            "while let Some(child)=self.queue.pop(){",
            "if !registry_live(&self.children,child.key.0){continue;}",
            "if quota==0 {self.queue.unpop(child);cx.waker().wake_by_ref();return Poll::Pending;}",
            "let mut probe=Probe{queue:&self.queue,child:Some(child),};",
            "if crate::coop::poll_checkpoint(cx).is_pending(){return Poll::Pending;}",
            "let child=probe.child.take().unwrap();",
            f"quota-=1;child.queued.swap({claim[0]});",
            "let mut entry=registry_pull(&mut self.children,child.key.0).unwrap();",
            "entry.future.0.as_mut().unwrap().as_mut().poll(&mut cx)",
            "Poll::Pending=>{registry_put(&mut self.children,child.key.0,entry);}",
            "Poll::Ready(output)=>{let ready=Member(Some(output));"
            "drop(entry.future.release());return Poll::Ready(Some((child.key,ready.release())));}")
    if body(child, "impl Drop for Probe<'_>") != compact("""
        fn drop(&mut self) {
            if let Some(child) = self.child.take() {self.queue.unpop(child);}
        }
    """):
        raise ValueError("the budget guard must restore an unclaimed child")
    ordered(body(child, "fn pop("), "self.0.lock().unwrap().children.pop_front()")
    ordered(body(child, "fn unpop("), "self.0.lock().unwrap().children.push_front(child);")
    ordered(body(child, "fn push("),
            "let key=Key(registry_next(&mut self.next).expect(", "queued:AtomicBool::new(true)",
            "registry_put(&mut self.children,key.0,entry);",
            "self.queue.0.lock().unwrap().children.push_back(child);")
    ordered(body(relay, "fn wake_by_ref("),
            "self.0.lock().unwrap().notified=true;self.wake_all();")
    ordered(body(relay, "fn take_notified("),
            "std::mem::take(&mut self.0.lock().unwrap().notified)")
    ordered(body(relay, "fn is_notified("),
            "self.0.lock().unwrap().notified")
    ordered(body(relay, "fn register("),
            "self.0.lock().unwrap().waiting.insert(id,next)")
    ordered(body(child, "fn remove("),
            "registry_pull(&mut self.children,key.0).map(|entry|entry.future.release())")
    ordered(body(relay, "fn wake_all("),
            "let batch=std::mem::take(&mut self.0.lock().unwrap().waiting);",
            "wake_batch(batch.into_values());")
    ordered(body(child, "impl<T> Drop for Member<T>"),
            "if let Some(value)=self.0.take(){let _=crate::blocking::isolated(||drop(value));}")
    ordered(body(relay, "impl<F: Future> Drop for Attempt<'_, F>"),
            "if !self.settled {drop(Member(self.future.take()));",
            "self.core.publish(State::Panicked);self.core.relay.wake_all();")
    shared_poll = body(relay, "fn poll(")
    ordered(shared_poll.split("Poll::Ready(output)=>{", 1)[-1],
            "let output=Member(Some(output));drop(attempt.future.take());",
            "let output=Arc::new(output.release());core.publish(State::Done(output.clone()));",
            "attempt.settled=true;core.relay.unregister(self.id);core.relay.wake_all();")
    ordered(shared_poll,
            "core.relay.register(self.id,cx.waker());let mut state=core.state.lock().unwrap();",
            "State::Polling=>return Poll::Pending,")
    ordered(shared_poll.split("State::Idle(_)=>{", 1)[1],
            "if !core.relay.take_notified(){return Poll::Pending;}",
            "match std::mem::replace(&mut *state,State::Polling)",
            "drop(state);", "match future.poll(&mut Context::from_waker(&waker)){",
            "Poll::Pending=>{core.publish(State::Idle(attempt.future.take().unwrap()));",
            "attempt.settled=true;if core.relay.is_notified(){core.relay.wake_all();}Poll::Pending")


if __name__ == "__main__":
    child = source("crates/ritsu/src/future/set.rs")
    relay = source("crates/ritsu/src/future/shared.rs")
    weak = source("crates/verus-memory/irc11/future_gate.rs")
    check(child, relay, weak)
    for changed, other in [
        (child.replace("Ordering::AcqRel", "Ordering::Relaxed"), relay),
        (child.replace("!registry_live", "registry_live"), relay),
        (child.replace("ifletSome(child)=self.child.take(){self.queue.unpop(child);}", ""), relay),
        (child.replace("children.pop_front()", "children.pop_back()"), relay),
        (child.replace("letchild=probe.child.take().unwrap();", ""), relay),
        (child, relay.replace("ifcore.relay.is_notified()", "iffalse")),
        (child, relay.replace("drop(Member(self.future.take()))", "drop(self.future.take())")),
        (child, relay.replace("letoutput=Member(Some(output));", "")),
    ]:
        try:
            check(changed, other, weak)
        except ValueError:
            continue
        raise ValueError("source drift control unexpectedly succeeded")
    print("FutureSet and Shared cuts matched, eight source mutations rejected")


def check_retirement(runtime, future, stream, supervisor):
    """Check the sites that hand completed outputs to the verified loop."""
    ordered(body(runtime, "impl<T> Drop for Collected<T>"),
            "retire_collected(take_collected(&mut self.0), discard);")
    ordered(body(runtime, "impl<T> Collected<T>"),
            "take_collected(&mut self.0)")
    ordered(body(runtime, "fn discard<T>("), "let _=isolated(||drop(value));")
    ordered(body(future, "fn buffered<"),
            "let mut results=crate::runtime::Collected(Vec::new());",
            "let key=active.push(next);",
            "results.0.push(None);",
            "let Some((key,value))=active.next_with_key().await",
            "assert!(store_result(&mut results.0[key.0 as usize],value));",
            "results.into_vec().into_iter().map(Option::unwrap).collect()")
    ordered(body(future, "fn try_join_all<"),
            "let mut outputs=crate::runtime::Collected((0..children.len()).map(|_|None).collect());",
            "while let Some((key,output))=children.next_with_key().await{",
            "assert!(store_result(&mut outputs.0[key.0 as usize],output?));",
            "Ok(outputs.into_vec().into_iter().map(Option::unwrap).collect())")
    ordered(body(future, "fn try_join<"),
            "let (mut a,mut b)=(Member(None),Member(None));",
            "a.0=Some(out?);", "b.0=Some(out?);",
            "Poll::Ready(Ok((a.0.take().unwrap(),b.0.take().unwrap())))")
    for signature in ("impl<S: Stream> Future for Collect<S>",
                      "impl<S: Stream> Stream for Chunks<S>"):
        method = body(stream, signature)
        if ("Some(item)=>this.items.0.push(item)," not in method or
                method.count("std::mem::take(&mutthis.items.0)") != 1):
            raise ValueError(f"untracked stream retirement: {signature}")
    if stream.count("items:crate::runtime::Collected<S::Item>,") != 2:
        raise ValueError("partial stream results need separate disposal")
    ordered(body(supervisor, "fn contained<"),
            "let mut child=Member(Some(child));",
            "drop(child.release())", "drop(Member(Some(result)));",
            "Err(Failure::Panic(payload))")
    ordered(body(supervisor, "fn supervise<"),
            "let mut last=Member(None);", "drop(Member(last.0.replace(result)));",
            "report.last=last.0.take();")
    ordered(body(supervisor, "fn run("),
            "let mut reports=crate::runtime::Collected(Vec::with_capacity(self.children.len()));",
            "return reports.into_vec();", "reports.0.push((key,report));",
            "if failed{self.token.cancel();}")


if __name__ == "__main__":
    sites = [source(f"crates/ritsu/src/{name}.rs")
             for name in ("runtime", "future", "stream", "supervisor")]
    check_retirement(*sites)
    for index, operation in [
        (0, "retire_collected(take_collected(&mutself.0),discard);"),
        (1, "results.0[key.0asusize]"),
        (1, "outputs.0[key.0asusize]"),
        (1, "Member(None)"),
        (2, "items:crate::runtime::Collected<S::Item>,"),
        (3, "drop(Member(Some(result)));"),
        (3, "drop(Member(last.0.replace(result)));"),
        (3, "reports.0.push((key,report));"),
    ]:
        mutated = sites.copy()
        mutated[index] = mutated[index].replace(operation, "", 1)
        try:
            check_retirement(*mutated)
        except ValueError:
            continue
        raise ValueError(f"retirement mutation unexpectedly succeeded: {operation}")
    print("Output retirement cuts matched, eight source mutations rejected")
