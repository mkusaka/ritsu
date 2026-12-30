#!/usr/bin/env python3
"""Check the production statements projected by the future set proof.

The relay theorem checks a projection of driver and selection state.
These checks include disposal. See docs/future-service.md.
"""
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
        raise ValueError(f"expected one {signature} in the source, found {text.count(prefix)}")
    tail = text.split(prefix, 1)[1].split("{", 1)[1]
    depth = 1
    for i, char in enumerate(tail):
        depth += (char == "{") - (char == "}")
        if not depth:
            return tail[:i]
    raise ValueError(f"unclosed {signature}")


class Mismatch(ValueError):
    """A production body differs from the text that a proof was reviewed against."""


def exact(text, signature, expected):
    """Require the reviewed body and show where the source leaves it."""
    found, wanted = body(text, signature), compact(expected)
    if found != wanted:
        same = next((i for i, (a, b) in enumerate(zip(found, wanted)) if a != b), min(len(found), len(wanted)))
        start = max(0, same - 30)
        raise Mismatch(
            f"{signature} differs from its reviewed text at character {same}, ignoring whitespace\n"
            f"  reviewed: ...{wanted[start:same + 50]}\n"
            f"  source:   ...{found[start:same + 50]}"
        )


def ordered(text, *operations):
    for operation in operations:
        before, found, text = text.partition(compact(operation))
        if not found or "return" in before:
            raise ValueError(f"missing, bypassed or reordered: {operation}")


def check(child, shared, weak, gate):
    wake = body(child, "fn wake_by_ref(")
    poll = body(child, "fn poll_next_with_key(")
    publish = re.fullmatch(
        r"ifexchange_gate\(&self\.queued,true\)\{return;\}"
        r"letSome\(queue\)=self\.queue\.upgrade\(\)else\{return;\};"
        r"letparent=\{letmutwoken=queue\.0\.lock\(\)\.unwrap\(\);"
        r"queue_child\(&mutwoken\.children,self\.clone\(\)\);take_parent\(&mutwoken\.parent\)\};"
        r"ifletSome\(parent\)=parent\{parent\.wake\(\);\}", wake)
    if not publish or child.count("exchange_gate(") != 3:
        raise ValueError("child swap control flow changed")
    if body(gate, "fn exchange_gate(") != "cell.swap(publish,Ordering::AcqRel)":
        raise ValueError("child exchange must publish and observe prior writes")
    if ("gate_steps!(checked_exchange);" not in weak or
            "$target.swap($value,Ordering::$order,Tracked(vs),Tracked(rel),Tracked(pt))" not in weak):
        raise ValueError("review the weak-atomic projection")
    ordered(poll,
            "if self.is_empty() {self.queue.retain(&self.children);self.stale=0;return Poll::Ready(None);}",
            "self.queue.register(cx.waker()); let mut quota=self.len();",
            "while let Some(child)=self.queue.pop(){",
            "if !registry_live(&self.children,child.key.0){self.stale=self.stale.saturating_sub(1);continue;}",
            "if quota==0 {self.queue.unpop(child);cx.waker().wake_by_ref();return Poll::Pending;}",
            "let mut probe=Probe{queue:&self.queue,child:Some(child),};",
            "if crate::coop::poll_checkpoint(cx).is_pending(){return Poll::Pending;}",
            "let child=probe.child.take().unwrap();",
            "quota-=1;exchange_gate(&child.queued,false);",
            "let mut entry=registry_pull(&mut self.children,child.key.0).unwrap();",
            "let mut guard=InPoll{owner:self,child:Some(&child),};",
            "entry.future.0.as_mut().unwrap().as_mut().poll(&mut cx)",
            "guard.child=None;drop(guard);",
            "Poll::Pending=>{registry_put(&mut self.children,child.key.0,entry);}",
            "Poll::Ready(output)=>{let ready=Member(Some(output));self.retire(&child);"
            "drop(entry.future.release());return Poll::Ready(Some((child.key,ready.release())));}")
    if body(child, "impl Drop for Probe<'_>") != compact("""
        fn drop(&mut self) {
            if let Some(child) = self.child.take() {self.queue.unpop(child);}
        }
    """):
        raise ValueError("the budget guard must restore an unclaimed child")
    if body(child, "impl<F> Drop for InPoll<'_, F>") != compact("""
        fn drop(&mut self) {
            if let Some(child)=self.child {self.owner.retire(child);}
        }
    """):
        raise ValueError("unwind must retire before the removed entry is dropped")
    waiter = body(child, "Drop for ParentWait<'_, S, Q>")
    if waiter != compact("""
        fn drop(&mut self){
            if let Some(owner)=self.owner.take(){
                let old=take_parent(&mut (self.queue)(owner).0.lock().unwrap().parent);
                crate::primitives::retire_committed(old);
            }
        }
    """):
        raise ValueError("cancellation must retire the parent without consuming a child")
    ordered(body(child, "async fn wait_next<S, T>("),
            "let mut wait=ParentWait{owner:Some(owner),queue,};",
            "let result=poll_fn(|cx|poll(wait.owner.as_deref_mut().unwrap(),cx)).await;",
            "wait.owner=None;result")
    ordered(body(child, "fn register("),
            "if self.0.lock().unwrap().parent.as_ref().is_some_and(current){return;}",
            "let next=waker.clone();",
            "let old=register_parent(&mut self.0.lock().unwrap().parent, next);",
            "crate::primitives::retire_observer(old);")
    if body(child, "fn retain<E>(") != compact("""
        let mut woken=self.0.lock().unwrap();
        if active.is_empty(){woken.children.clear();}
        else{woken.children.retain(|child|registry_live(active,child.key.0));}
    """):
        raise ValueError("review the live key projection of deque compaction")
    ordered(body(child, "fn pop("), "pop_child(&mut self.0.lock().unwrap().children)")
    ordered(body(child, "fn unpop("), "restore_child(&mut self.0.lock().unwrap().children,child);")
    ordered(body(child, "fn push("),
            "let key=Key(registry_next(&mut self.next).expect(", "queued:AtomicBool::new(true)",
            "registry_put(&mut self.children,key.0,entry);",
            "queue_child(&mut self.queue.0.lock().unwrap().children,child);")
    ordered(body(child, "fn remove("),
            "let Entry{future,child,..}=registry_pull(&mut self.children,key.0)?;self.retire(&child);Some(future.release())")
    ordered(body(child, "fn retire("),
            "let queued=exchange_gate(&child.queued,true);",
            "if self.children.is_empty(){let old={let mut woken=self.queue.0.lock().unwrap();",
            "woken.children.clear();take_parent(&mutwoken.parent)};",
            "self.stale=0;crate::primitives::retire_committed(old);",
            "}else if queued{self.stale+=1;",
            "self.queue.retain(&self.children);")
    ordered(body(child, "impl<T> Drop for Member<T>"),
            "if let Some(value)=self.0.take(){let _=crate::blocking::isolated(||drop(value));}")
    # Keep the disposal order around publishing a shared completion.
    ordered(shared.split(compact("catch_unwind(AssertUnwindSafe(move || {"), 1)[-1],
            "let mut child=Member(Some(future));retire_observer(old);",
            "Poll::Ready(output)=>{let output=Member(Some(output));",
            "drop(child.release());Ok(Arc::new(output.release()))")
    ordered(shared.split(compact("core.publish(State::Done(output.clone()));"), 1)[-1],
            "Err(payload)=>{core.publish(State::Panicked);Err(payload)}",
            "Ok(output)=>{core.relay.wake_all(self.id);",
            "Err(payload)=>{let _=crate::blocking::isolated(||core.relay.wake_all(self.id));",
            "resume_unwind(payload)")



def check_relay(shared):
    expected = {
        "fn publish(": """
            let old=relay_swap(&mut *self.state.lock().unwrap(),state);
            debug_assert!(matches!(old,State::Polling));
        """,
        "fn select(": """
            let id=match self.driver{
                Some(id) if self.waiting.contains_key(&id)=>id,
                _=>*self.waiting.first_key_value()?.0,
            };
            self.selected=Some(id); relay_remove(&mutself.waiting,id)
        """,
        "fn register(": "relay_enroll(&mutself.0.lock().unwrap().waiting,id,waker)",
        "fn drive(": """
            let mut observers=self.0.lock().unwrap();
            let old=relay_enroll(&mutobservers.waiting,id,waker);
            let notified=relay_swap(&mutobservers.notified,false);
            if notified{observers.driver=Some(id);observers.selected=None;}
            (notified,old)
        """,
        "fn leave(": """
            let (old,next)={
                let mut observers=self.0.lock().unwrap();
                let old=relay_remove(&mutobservers.waiting,id);
                let owes=observers.notified&&observers.selected==Some(id);
                let next=if owes{observers.selected=None;observers.select()}else{None};
                (old,next)
            };
            retire_observer(old);
            if let Some(next)=next{wake_selected(next);}
        """,
        "fn wake_all(": """
            let batch=relay_swap(&mutself.0.lock().unwrap().waiting,BTreeMap::new());
            run_batch(batch,|(id,waker)|{if id!=driver{waker.wake();}});
        """,
        "fn wake_by_ref(": """
            let next={
                let mut observers=self.0.lock().unwrap();
                if relay_swap(&mutobservers.notified,true){return;}
                observers.select()
            };
            if let Some(next)=next{next.wake();}
        """,
    }
    for signature, code in expected.items():
        if body(shared, signature) != compact(code):
            raise ValueError(f"review selected relay at {signature}")
    poll = body(shared, "fn poll(")
    for cut in (
        "let mut state=core.state.lock().unwrap();let(future,old)=match &*state{",
        "State::Polling=>(None,core.relay.register(self.id,waker)),",
        "State::Idle(_)=>{let(notified,old)=core.relay.drive(self.id,waker);",
        "match relay_swap(&mut *state,State::Polling){State::Idle(future)=>Some(future),",
        "Ok(Err(future))=>{core.publish(State::Idle(future));return Poll::Pending;}",
    ):
        if poll.count(compact(cut)) != 1:
            raise ValueError(f"review relay registration at {cut}")

if __name__ == "__main__":
    child = source("crates/ritsu/src/future/set.rs")
    weak = source("crates/verus-memory/irc11/future_gate.rs")
    shared = source("crates/ritsu/src/future/shared.rs")
    check_relay(shared)
    for mutation in ("relay_swap(&mut*state,State::Polling)",
                     "relay_swap(&mut*self.state.lock().unwrap(),state)",
                     "ifid!=driver", "relay_enroll(&mutself.0.lock().unwrap().waiting,id,waker)",
                     "observers.selected=None;observers.select()", "relay_remove(&mutself.waiting,id)",
                     "relay_swap(&mutobservers.notified,false)", "core.relay.register(self.id,waker)"):
        try:
            check_relay(shared.replace(mutation, "None"))
        except ValueError:
            continue
        raise ValueError(f"accepted relay mutation: {mutation}")
    print("Selected relay cuts matched, eight source mutations rejected")
    shared = body(shared, "fn poll(")
    gate = source("crates/ritsu/src/future/gate_steps.rs")
    check(child, shared, weak, gate)
    try:
        check(child, shared, weak, gate.replace("Ordering::AcqRel", "Ordering::Relaxed"))
    except ValueError:
        pass
    else:
        raise ValueError("accepted weakening the child gate")
    controls = [
        (child.replace("wait.owner=None;", ""), shared),
        (child.replace("take_parent(&mut(self.queue)(owner).0.lock().unwrap().parent)", "None"), shared),
        (child.replace("letqueued=exchange_gate(&child.queued,true);",
                       "letqueued=exchange_gate(&child.queued,false);"), shared),
        (child.replace("woken.children.clear();take_parent(&mutwoken.parent)", "None"), shared),
        (child.replace("crate::primitives::retire_committed(old);", "drop(old);"), shared),
        (child.replace("self.owner.retire(child);", ""), shared),
        (child.replace("guard.child=None;", ""), shared),
        (child.replace("exchange_gate(&child.queued,false)", "exchange_gate(&child.queued,true)"), shared),
        (child.replace("if!registry_live", "ifregistry_live"), shared),
        (child.replace("ifletSome(child)=self.child.take(){self.queue.unpop(child);}", ""), shared),
        (child.replace("pop_child(&mutself.0.lock().unwrap().children)", "None"), shared),
        (child.replace("registry_live(active,child.key.0)", "false"), shared),
        (child.replace("restore_child(", "queue_child("), shared),
        (child.replace("register_parent(", "take_parent("), shared),
        (child.replace("letchild=probe.child.take().unwrap();", ""), shared),
        (child, shared.replace("letmutchild=Member(Some(future));", "")),
        (child, shared.replace("letoutput=Member(Some(output));", "")),
    ]
    for changed, other in controls:
        try:
            check(changed, other, weak, gate)
        except ValueError:
            continue
        raise ValueError("source drift control unexpectedly succeeded")
    print(f"FutureSet and Shared disposal cuts matched, {len(controls)} source mutations rejected")


def check_retirement(runtime, future, stream, supervisor, reply, pair):
    """Check the sites that hand completed outputs to the verified loop."""
    submit = body(runtime, "fn submit<F, O: Observer>(")
    ordered(submit.split("foridintargets{")[-1],
            "let mut inbox=shard.lock().unwrap();",
            "if inbox.refusing||inbox.closed{continue;}",
            "shard.returns.drain(&mut inbox.live);",
            "if inbox.live==self.capacity{kind=SpawnErrorKind::Full;continue;}",
            "admit_live(&mut inbox.live);inbox.queue.push_back(Entry{movable,job},movable);")
    group = body(runtime, "impl<T: Send + 'static> TaskGroup<T>")
    if body(group, "fn spawn<F>(") != compact("""
        self.children.push_back(self.spawner.spawn(future)?);
        Ok(())
    """) or body(group, "fn spawn_wait<F>(") != compact("""
        crate::future::map(self.spawner.spawn_wait(future), |child| {
            self.children.push_back(child?);
            Ok(())
        })
    """):
        raise ValueError("review group admission and submission order")
    if body(group, "fn join_next(") != compact("""
        let child=self.children.front_mut()?;
        crate::coop::checkpoint().await;
        let result=child.wait().await;
        drop(verus_async::completion_queue::take_ready(&mut self.children,));
        Some(result)
    """):
        raise ValueError("review ordered child retirement against the group proof")
    # Abort requests disarm the worker without consuming the receipt.
    exact(group, "fn abort_all(", """
        for child in &self.children {child.abort();}
    """)
    if reply.count(compact("""
        pub fn abort(&self) {
            if let Some(handle)=self.0.as_ref() {handle.request();}
        }
    """)) != 1:
        raise ValueError("review abort dispatch to the current group receipt")
    exact(reply, "impl<T, O> Cancel for Mutex<Pair<T, O>>", """
        fn request(&self) {
            let waiter=disarm(&mut self.lock().unwrap().worker);
            if let Some(waker)=waiter {waker.wake();}
        }
    """)
    # The prefix proof assumes no suspension between a successful join and
    # its insertion into the guard, and removal before observer destruction.
    exact(group, "fn join_all(", """
        let mut results=Collected(Vec::with_capacity(self.len()));
        while let Some(result)=self.join_next().await {
            results.0.push(result);
        }
        results.into_vec()
    """)
    exact(reply, "fn wait(&mut self)", """
        let wait=Borrowed{child:self};
        (&mut *wait.child).await
    """)
    exact(reply, "impl<T> Drop for Borrowed<'_, T>", """
        fn drop(&mut self) {
            if let Some(handle)=self.child.0.as_ref() {
                let observer=verus_async::join::unregister(&mut handle.state().lock().unwrap().result);
                discard(observer);
            }
        }
    """)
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
    # An abandoned output has its own disposal, in each way to end a join.
    ordered(body(pair, "pub(super) struct Join<"), "b:Member<B>,a:Member<A>,")
    join = body(pair, "impl<L, R, A, B, E> Future for Join<L, R, A, B>")
    ordered(join, "this.a.0=Some(output)", "this.b.0=Some(output)",
            "*this.b=Member(None);*this.a=Member(None);")
    if join.count("this.a.0=") != 1 or join.count("this.b.0=") != 1 or not join.endswith(compact("""
        match (&mut this.a.0, &mut this.b.0) {
            (a @ Some(_), b @ Some(_)) => {
                Poll::Ready(Ok((a.take().expect("checked"), b.take().expect("checked"))))
            }
            _ => Poll::Pending,
        }}
    """)):
        raise ValueError("review the outputs of a join")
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
    if "last:Member<Result<(),Failure<E>>>," not in supervisor:
        raise ValueError("the last result needs separate disposal")
    ordered(body(supervisor, "fn record("),
            "drop(Member(self.last.0.replace(end.result)));")
    ordered(body(supervisor, "fn finish(mut self,"), "last:self.last.0.take(),")
    ordered(body(supervisor, "fn run("),
            "let mut reports=crate::runtime::Collected(Vec::new());",
            "reports.0.push((id,report))", "reports.into_vec()")
    if "ended:crate::runtime::Collected<(ChildId,Report<E>)>," not in supervisor:
        raise ValueError("undelivered reports need separate disposal")


if __name__ == "__main__":
    sites = [source(f"crates/ritsu/src/{name}.rs")
             for name in ("runtime", "future", "stream", "supervisor", "runtime/reply",
                          "future/pair")]
    check_retirement(*sites)
    for index, operation in [
        (0, "admit_live(&mutinbox.live);"),
        (0, "self.children.push_back(self.spawner.spawn(future)?);"),
        (0, "self.children.push_back(child?);"),
        (0, "results.0.push(result);"),
        (0, "child.abort();"),
        (4, "disarm(&mutself.lock().unwrap().worker)"),
        (4, "letwait=Borrowed{child:self};"),
        (4, "verus_async::join::unregister"),
        (0, "verus_async::completion_queue::take_ready(&mutself.children,)"),
        (0, "retire_collected(take_collected(&mutself.0),discard);"),
        (1, "results.0[key.0asusize]"),
        (1, "outputs.0[key.0asusize]"),
        (5, "*this.a=Member(None);"),
        (5, "this.b.0=Some(output)"),
        (2, "items:crate::runtime::Collected<S::Item>,"),
        (3, "drop(Member(Some(result)));"),
        (3, "drop(Member(self.last.0.replace(end.result)));"),
        (3, "reports.0.push((id,report))"),
    ]:
        mutated = sites.copy()
        mutated[index] = mutated[index].replace(operation, "", 1)
        try:
            check_retirement(*mutated)
        except ValueError:
            continue
        raise ValueError(f"retirement mutation unexpectedly succeeded: {operation}")
    print("Output retirement cuts matched, eighteen source mutations rejected")


def check_elastic(text):
    """Guard the lock and callback boundaries around the elastic FIFO proof."""
    if body(text, "pub fn spawn<T, F>(") != "spawn_in(Class::General,job)":
        raise ValueError("review general class dispatch")
    if body(text, "pub(crate) fn spawn_in<T, F>(") != compact("""
        let mut input = crate::channel::SendInput(Some(job));
        async move { pool(class).run(move || input.take()()).await }
    """):
        raise ValueError("review shared blocking input lifetime")
    if body(text, "fn admit(") != compact("""
        let mut state=self.state.lock().unwrap();
        let result=state.admit((job,place),|id| self.start(id));
        drop(state);
        if let Err((error,(job,place)))=result {
            drop(place);
            drop(job);
            return Err(error);
        }
        self.work.notify_one();
        Ok(())
    """):
        raise ValueError("review elastic admission ownership")
    if body(text, "fn serve(") != compact("""
        let mut state=self.state.lock().unwrap();
        let mut expired=false;
        loop {
            match state.next(expired) {
                Next::Run((job,place))=>{
                    drop(state);
                    let _=isolated(||drop(place));
                    job();
                    state=self.state.lock().unwrap();
                    state.returned();
                    expired=false;
                }
                Next::Wait=>{
                    let(next,wait)=self.work.wait_timeout(state,self.keep_alive).unwrap();
                    state=next;
                    expired=wait.timed_out();
                }
                Next::Exit=>return,
            }
        }
    """):
        raise ValueError("review elastic dispatch, permit disposal or idle retirement")
    if body(text, "fn limit(") != compact("""
        let mut state=self.state.lock().unwrap();
        state.resize(limit,|id|self.start(id));
        drop(state);
        self.work.notify_all();
    """):
        raise ValueError("review elastic resize and wake")
    if body(text, "async fn run<T, F>(") != compact("""
        let place=self.places.acquire().await;
        let (reply,result)=oneshot::channel();
        let job=Box::new(move||{
            let result=caught(job);
            let _=isolated(||drop(reply.send(result)));
        });
        self.admit(job,place).map_err(JobError::NoThread)?;
        result.await.expect("an admitted job always replies")
            .map_err(|payload|JobError::Panicked(JoinError::panic(payload)))
    """):
        raise ValueError("review elastic permit acquisition and reply")


if __name__ == "__main__":
    elastic = source("crates/ritsu/src/blocking/shared.rs")
    check_elastic(elastic)
    for cut in ("Class::General,job", "pool(class)", "input.take()", "returnErr(error);", "self.work.notify_one();", "drop(state);",
                "let_=isolated(||drop(place));", "state.next(expired)", "state.returned();", "wait.timed_out()",
                "self.work.notify_all();", "self.places.acquire().await", "reply.send(result)"):
        try:
            check_elastic(elastic.replace(cut, ""))
        except ValueError:
            continue
        raise ValueError(f"unnoticed elastic pool mutation: {cut}")
    print("Elastic worker cuts matched, thirteen mutations rejected")


def check_withdrawal(token, group):
    if body(token, "impl Drop for WaitCancelled<'_>") != compact("""
        fn drop(&mut self) {
            if let Some(ticket)=verus_async::waiter::claim(&mut self.ticket) {
                let old=self.flag.waiting.lock().unwrap().remove(ticket);
                crate::primitives::retire_observer(old);
            }
        }
    """):
        raise ValueError("review cancellation ticket disarm")
    if body(group, "impl Drop for Next<'_>") != compact("""
        fn drop(&mut self) {
            if self.registered {
                let observer=claim(&mut self.ready.0.lock().unwrap().waiter);
                discard(observer);
            }
        }
    """):
        raise ValueError("review JoinSet registration release")


if __name__ == "__main__":
    token = source("crates/ritsu/src/sync.rs")
    group = source("crates/ritsu/src/runtime/ready.rs")
    check_withdrawal(token, group)
    for changed in [(token.replace("claim(&mutself.ticket)", "None"), group),
                    (token, group.replace("ifself.registered", "iffalse"))]:
        try:
            check_withdrawal(*changed)
        except ValueError:
            continue
        raise ValueError("withdrawal mutation not detected")
    print("Cancellation and join registration withdrawal matched, two mutations rejected")


# Match the park projected by retained_observer in cancellation.rs. The
# tokens outlive the loop's waits but not the separate linger operation.
def check_h2_park(driver):
    run = body(driver, 'pub async fn run<H, F>')
    serving = body(run, 'let result =')
    ordered(serving, '''
        let mut shutdown = pin!(stop.cancelled());
        let mut abort = pin!(config.abort.cancelled());
        loop {
            let now = clock.ticks();
            if stop.is_cancelled() && grace.is_none()
    ''', 'if routes::expired(now, grace, config.abort.is_cancelled()) { break Err(Error::Cancel); }',
            'let turn = poll_fn(')
    ordered(body(serving, 'if now >= alarm || due < alarm'), 'timer.set(', 'listener = None;')
    wait = body(serving, 'let (joined, resumed) =')
    guard = 'if listener.as_ref().is_none_or(|w| !w.will_wake(cx.waker()))'
    refresh = body(wait, guard)
    if not wait.endswith(compact(guard) + '{' + refresh + '}Poll::Pending}).await'):
        raise ValueError('review HTTP/2 park after refresh')
    if not refresh.endswith(compact('''
        if abort.as_mut().poll(cx).is_ready()
            || (grace.is_none() && shutdown.as_mut().poll(cx).is_ready())
        { return Poll::Ready((None, false)); }
        listener = Some(cx.waker().clone());
    ''')):
        raise ValueError('review HTTP/2 cancellation refresh')


if __name__ == '__main__':
    driver = source('crates/ritsu-http/src/h2/driver.rs')
    check_h2_park(driver)
    for wrong in ('!w.will_wake(cx.waker())', 'grace.is_none()&&shutdown.as_mut().poll(cx).is_ready()',
                  'config.abort.is_cancelled()', 'routes::expired(now,grace,',
                  'letmutshutdown=pin!(stop.cancelled());'):
        try:
            check_h2_park(driver.replace(wrong, 'false'))
        except ValueError:
            continue
        raise ValueError(f'HTTP/2 park mutation not detected: {wrong}')
    print('HTTP/2 retained cancellation waits matched, five mutations rejected')


def check_rate(rate):
    charge = body(rate, "fn take(")
    ordered(charge, "arrival.saturating_sub(bucket.since)",
            "elapsed.as_nanos()/self.period.as_nanos()",
            "let(tokens,full)=refill(bucket.tokens,self.capacity.get(),gained);",
            "bucket.tokens=tokens;", "if full{bucket.since=bucket.since.max(arrival);}",
            "else{bucket.since+=self.period*gained as u32;}",
            "let needed=match charge(tokens,n){Ok(left)=>{bucket.tokens=left;return Ok(());}",
            "Err(deficit)=>deficit,};",
            "let deadline=self.period.checked_mul(needed).and_then(|span|bucket.since.checked_add(span));",
            "let due=matured(deadline,deadline.is_some_and(|end|now>=end))?;",
            "bucket.tokens=0;bucket.since=due;Ok(())")
    fast = body(rate, "fn try_acquire(")
    # Each reading of the clock passes through observe under the lock.
    ordered(fast, "if n>self.capacity.get(){return Err(Limited::ExceedsCapacity);}",
            "let now=self.clock.now();",
            "let mut bucket=self.bucket.lock().unwrap();", "let now=bucket.observe(now);",
            "if !uncontended(bucket.waiting){return Err(Limited::Queued);}",
            "self.take(&mut bucket,n,now,now)")
    wait = body(rate, "fn acquire(")
    ordered(wait, "if n>self.capacity.get(){return Err(ExceedsCapacity);}",
            "crate::coop::checkpoint().await;", "let arrival=self.clock.now();",
            "let mut place=std::pin::pin!(crate::coop::unconstrained(self.turn.lock()));",
            "let mut bucket=self.bucket.lock().unwrap();",
            "bucket.observe(arrival);",
            "let first=uncontended(bucket.waiting);",
            "if first && self.take(&mut bucket,n,arrival,arrival).is_ok(){return Ok(());}",
            "bucket.waiting+=1;",
            # Under the lock of the count, or a later call can overtake.
            "if let Poll::Ready(guard)=place.as_mut().poll(&mut cx){turn=Some(guard);}}",
            "let _turn;let _waiting=Waiting(self);",
            "_turn=match turn{Some(guard)=>guard,None=>place.await,};", "loop{let now=self.clock.now();",
            "let taken={let mut bucket=self.bucket.lock().unwrap();",
            "let now=bucket.observe(now);self.take(&mut bucket,n,arrival,now)};",
            "match taken{Ok(())=>return Ok(()),",
            "Err(Some(due))=>drop(self.clock.sleep_until(due).await),",
            "Err(None)=>return std::future::pending().await,")
    ordered(body(rate, "fn observe("),
            "self.seen=observed(self.seen,now,now>self.seen);self.seen")
    if body(rate, "Drop for Waiting<'_, C>") != compact("""
        fn drop(&mut self) {
            let mut leave=Leave(&self.0.bucket,Duration::ZERO);
            leave.1=self.0.clock.now();
        }
    """) or body(rate, "impl Drop for Leave<'_>") != compact("""
        fn drop(&mut self) {
            let mut bucket=self.0.lock().unwrap();
            bucket.observe(self.1);
            bucket.waiting-=1;
        }
    """):
        raise ValueError("review rate waiter cancellation")


if __name__ == "__main__":
    rate = source("crates/ritsu/src/time/rate.rs")
    check_rate(rate)
    for cut in ("checked_mul", "checked_add", "now>=end", "first&&",
                "bucket.waiting+=1;", "waiting-=1;", "bucket.tokens=left;",
                "place.as_mut()", "letnow=bucket.observe(now);if", "letnow=bucket.observe(now);self",
                "bucket.observe(arrival);", "bucket.observe(self.1);",
                "leave.1=self.0.clock.now();", "now>self.seen"):
        if cut not in rate:
            raise ValueError(f"no such text: {cut}")
        try:
            check_rate(rate.replace(cut, ""))
        except ValueError:
            continue
        raise ValueError(f"unnoticed rate mutation: {cut}")
    print("Rate limiter cuts matched, 14 mutations rejected")


def check_sim(sim, clock):
    ordered(body(sim, "fn register("), "let mut state=self.0.lock().unwrap();",
            "let key=(deadline(state.now),state.serial);",
            'state.serial=new_stamp(state.serial).expect("timer ID exhausted");',
            "let due=elapsed(key.0,state.now);",
            "let(old,ready)=update_timer(&mut state.timers,key,tx,due);",
            "drop(state);", "if let Some(tx)=ready{let _=tx.send(());}",
            "Sleep{clock:self.clone(),key,rx:Some(rx),}")
    ordered(body(sim, "fn advance("), "let mut state=self.0.lock().unwrap();",
            "state.now=state.now.saturating_add(ticks);", "let now=state.now;",
            "while let(_,Some(tx))=check_clock(&mut state.timers,now){expired.push(tx);}",
            "drop(state);for tx in expired{let _=tx.send(());}")
    ordered(body(sim, "impl Drop for Sleep"), "if let Some(rx)=unregister(&mut self.rx){",
            "let entry=remove_timer(&mut self.clock.0.lock().unwrap().timers,self.key);",
            "drop(rx);drop(entry);")
    ordered(body(clock, "impl Clock for crate::sim::Clock"),
            "match u64::try_from(deadline.as_nanos()){",
            "Ok(tick)=>crate::sim::Clock::sleep_until(self,tick),",
            "Err(_)=>self.dormant(),")


if __name__ == "__main__":
    sim = source("crates/ritsu/src/sim.rs")
    clock = source("crates/ritsu/src/time.rs")
    check_sim(sim, clock)
    for cut in ("new_stamp", "update_timer", "check_clock", "remove_timer",
                "drop(rx);", "drop(state);", "self.dormant()"):
        try:
            check_sim(sim.replace(cut, ""), clock.replace(cut, ""))
        except ValueError:
            continue
        raise ValueError(f"unnoticed virtual clock mutation: {cut}")
    print("Virtual timer cuts matched, seven mutations rejected")


def check_detached_values(fifo, priority, fanout):
    ordered(body(fifo, "fn close(&self,kind:CloseKind)"),
            "let(batch,discarded)=close_channel!(", "drop(state);",
            "close_observers(readers.into_values().chain(writers.into_values()),guarded);",
            "if let Some(values)=discarded{crate::primitives::run_batch(values,drop);}")
    ordered(body(priority, "fn close(&self,discard:bool)"),
            "let retired=discard.then(||detach(&mut state.queue));",
            "drop(state);", "if changed{self.notify_closed();}",
            "if let Some(values)=retired{crate::primitives::run_batch(values.into_values(),drop);}")
    cursor = body(fanout, "impl<T> Drop for Cursor<T>")
    ordered(cursor, "if self.shared.watch{return;}", "if state.receivers==0{", "let old=std::mem::take(&mut state.history);",
            "drop(state);crate::primitives::run_batch(old,drop);return;}")
    ordered(cursor.split("return;}", 2)[-1],
            "let State{history,first,..}=&mut *state;let retired=release_prefix(history,first);",
            "drop(state);crate::primitives::run_batch(retired,drop);")


if __name__ == "__main__":
    groups = [source(f"crates/ritsu/src/{name}.rs")
              for name in ("channel", "channel/priority", "channel/fanout")]
    check_detached_values(*groups)
    for i, cut in [(0, "run_batch(values,"), (1, "run_batch(values.into_values(),"),
                   (2, "run_batch(old,"), (2, "run_batch(retired,")]:
        changed = groups.copy()
        changed[i] = changed[i].replace(cut, "")
        try:
            check_detached_values(*changed)
        except ValueError:
            continue
        raise ValueError(f"unnoticed value retirement mutation: {cut}")
    print("Detached channel retirement matched, four mutations rejected")


def check_input(streams):
    ordered(body(streams, "async fn read(&'static self"),
            "if dst.is_empty(){return Ok(0);}", "loop{crate::coop::checkpoint().await;",
            "let arrived={let mut buffer=self.lock();let start=buffer.consumed;",
            "match input_action(start,buffer.bytes.len(),dst.len(),buffer.end.is_some(),buffer.reading,){",
            "InputAction::Bytes(count)=>{let stop=start+count;",
            "dst[..count].copy_from_slice(&buffer.bytes[start..stop]);",
            "buffer.consumed=stop;return Ok(count);}",
            "InputAction::Terminal=>return buffer.end.take().unwrap().map(|()|0),",
            "InputAction::Start=>{self.pool.submit(||self.fill()).map_err(rejected)?;",
            "buffer.reading=true;}InputAction::Wait=>{}}",
            "self.arrived.listen()};arrived.await;")
    ordered(body(streams, "fn fill(&self)"), "crate::blocking::isolated(||loop{",
            "match(self.source)(&mut bytes){", "io::ErrorKind::Interrupted=>continue,",
            "let(count,end)=input_result(result);bytes.truncate(count);",
            "{let mut buffer=self.lock();buffer.end=end;buffer.bytes=bytes;",
            "buffer.consumed=0;buffer.reading=false;}self.arrived.notify_guarded();")


if __name__ == "__main__":
    streams = source("crates/ritsu/src/stdio.rs")
    check_input(streams)
    for cut in ("copy_from_slice", "buffer.consumed=stop;", "buffer.reading=true;",
                "buffer.reading=false;", "isolated", "buffer.end.take()", "notify_guarded"):
        try:
            check_input(streams.replace(cut, ""))
        except ValueError:
            continue
        raise ValueError(f"unnoticed standard input mutation: {cut}")
    print("Standard input cuts matched, seven mutations rejected")


def check_private_drop(fifo, rendezvous):
    ordered(body(fifo, "fn abandon_input<T>"),
            "let(retire,wake,last)=withdrawal::plan(old,forward);",
            "let actions=retire.into_iter().chain(wake).chain(std::iter::once(last));",
            "crate::primitives::run_batch(actions,|action|match action{",
            "Action::Retire(waker)=>drop(waker),Action::Wake(waker)=>waker.wake(),",
            "Action::Discard=>drop(input.take()),")
    ordered(body(fifo, "impl<T,P,const SEND:bool,const ONE:bool> Drop for Subscription"),
            "if self.pending.role.ticket.is_none(){",
            "if SEND && std::mem::needs_drop::<P>() && self.pending.payload.is_some(){",
            "abandon_input(None,None,&mut self.pending.payload);}return;}",
            "let(old,forward)=cancel_retry!(", "drop(state);",
            "if SEND && std::mem::needs_drop::<P>(){",
            "abandon_input(old,forward,&mut self.pending.payload);return;}")
    ordered(body(rendezvous, "impl<T> Drop for Offer"),
            "let Some(id)=self.ticket else{return};",
            "let observer=withdraw(&mut state.writers,id);",
            "let mut value=withdraw(&mut state.offers,id);",
            "drop(state);super::abandon_input(observer,None,&mut value);")


if __name__ == "__main__":
    offers = source("crates/ritsu/src/channel/rendezvous.rs")
    check_private_drop(groups[0], offers)
    for cut in ("withdrawal::plan(old,forward)", "chain(wake)",
                "Action::Discard=>drop(input.take())", "run_batch(actions,",
                "abandon_input(None,None,", "abandon_input(old,forward,",
                "abandon_input(observer,None,"):
        try:
            check_private_drop(groups[0].replace(cut, ""), offers.replace(cut, ""))
        except ValueError:
            continue
        raise ValueError(f"unnoticed private input mutation: {cut}")
    print("Private payload retirement matched, seven mutations rejected")


def check_waiting_value(fifo, priority, mailbox):
    exact(fifo, "fn wait_with_input<T,F>", """
    struct Waiting<F, T>(Option<F>, Option<T>);
    impl<F, T> Drop for Waiting<F, T> {
        fn drop(&mut self) {
            if self.1.is_some() {
                crate::primitives::run_batch([true, false], |observer| {
                    drop(wait_input::visit(&mut self.0, &mut self.1, observer));
                });
            }
        }
    }

    let mut waiting = Waiting(Some(listener), Some(value));
    wait_for_retry(waiting.0.as_mut().unwrap()).await;
    waiting.1.take().unwrap()
    """)
    if "value=super::wait_with_input(value,listener).await;" not in priority:
        raise ValueError("review priority listener cancellation")
    if "value=crate::channel::wait_with_input(value,wait).await;" not in mailbox:
        raise ValueError("review mailbox listener cancellation")
    ordered(body(mailbox, "impl<T> Drop for Receiver<T>"), "self.close();",
            "let discarded=retire(&mut self.inner.slots.lock().unwrap().values);",
            "crate::primitives::run_batch(discarded,drop);")


if __name__ == "__main__":
    waiting = [groups[0], groups[1], source("crates/ritsu/src/mailbox.rs")]
    check_waiting_value(*waiting)
    for i, cut in [(0, "true,false"), (0, "wait_input::visit"), (0, "wait_for_retry"),
                   (1, "wait_with_input"), (2, "wait_with_input"), (2, "run_batch")]:
        changed = waiting.copy()
        changed[i] = changed[i].replace(cut, "")
        try:
            check_waiting_value(*changed)
        except ValueError:
            continue
        raise ValueError(f"unnoticed listener cleanup mutation: {cut}")
    print("Value-bearing waits and mailbox cleanup matched, six mutations rejected")


def check_actor_input(actor):
    exact(actor, "pub fn tell(", """
        let send=self.0.send((message,None));
        async move {send.await.map_err(|e|SendError(e.0.0))}
    """)
    exact(actor, "pub fn request(", """
        let mut input=super::SendInput(Some(message));
        async move {
            let (reply,receipt)=oneshot::channel();
            let send=self.0.send((input.take(),Some(reply)));
            drop(input);
            let result=send.await.map_err(|e|e.0);
            admitted(result,receipt).map_err(SendError)
        }
    """)
    exact(actor, "pub fn ask(", """
        let request=self.request(message);
        async move {
            let receipt=request.await.map_err(|e|AskError::Closed(e.0))?;
            receipt.await.map_err(|_|AskError::Abandoned)
        }
    """)


if __name__ == "__main__":
    actor = source("crates/ritsu/src/channel/actor.rs")
    check_actor_input(actor)
    for cut in ("letsend=self.0.send((message,None));", "input.take()",
                "admitted(result,receipt)", "letrequest=self.request(message);"):
        try:
            check_actor_input(actor.replace(cut, ""))
        except Mismatch:
            continue
        raise ValueError(f"unnoticed actor message mutation: {cut}")
    print("Actor message guards and admission matched, four mutations rejected")


def check_set_input(cell):
    exact(cell, "pub fn set(&self, value: T)", """
        let mut input=crate::channel::SendInput(Some(value));
        async move {
            match self.turn().await {
                Ok(turn) => {
                    self.publish(input.take(),turn);
                    Ok(())
                }
                Err(_) => Err(input.take()),
            }
        }
    """)
    exact(cell, "fn publish(&self,", """
        assert!(self.value.set(value).is_ok(),"duplicate initialization");
        let observer=publish_observers(&mut self.signals().published.lock().unwrap());
        if let Some(observer)=observer {
            observer.cancel();
        }
        drop(turn);
        self.get().unwrap()
    """)


if __name__ == "__main__":
    cell = source("crates/ritsu/src/sync/initialization.rs")
    check_set_input(cell)
    for cut in ("crate::channel::SendInput(Some(value))", "self.turn().await",
                "self.publish(input.take(),turn);", "Err(input.take())", "observer.cancel();"):
        try:
            check_set_input(cell.replace(cut, ""))
        except Mismatch:
            continue
        raise ValueError(f"unnoticed OnceCell input mutation: {cut}")
    print("OnceCell private input and publication matched, five mutations rejected")


def check_init_input(cell):
    exact(cell, "pub fn get_or_init<", """
        let input=crate::channel::SendInput(Some(init));
        async move {
            if let Some(value)=self.get(){return value;}
            self.initialize(input).await
        }
    """)
    exact(cell, "async fn initialize<", """
        let permit=self.signals().turn.lock().await;
        let existing=self.get();
        if let Init::Read=init_step(existing.is_some(),true){
            return existing.unwrap();
        }
        let work=start_work(init.take());
        self.publish(Running{work}.await,permit)
    """)
    exact(cell, "pub fn get_or_try_init<", """
        let mut init=crate::channel::SendInput(Some(init));
        async move {
            let permit=match self.turn().await {
                Ok(turn)=>turn,
                Err(value)=>return Ok(value),
            };
            let work=start_work(init.take());
            Ok(self.publish(Running{work}.await?,permit))
        }
    """)
    exact(cell, "impl<F> PinnedDrop for Running<F>", """
        fn drop(this: Pin<&mut Self>) {
            if std::mem::needs_drop::<F>() && std::thread::panicking() {
                let _=crate::blocking::isolated(||this.project().work.set(None));
            }
        }
    """)
    exact(cell, "impl<F:Future> Future for Running<F>", """
        type Output=F::Output;
        fn poll(self:Pin<&mut Self>,cx:&mut Context<'_>)->Poll<Self::Output> {
            let mut work = self.project().work;
            let result = work.as_mut().as_pin_mut().unwrap().poll(cx);
            if !std::mem::needs_drop::<F>() {
                return result;
            }
            let Poll::Ready(value) = result else {
                return Poll::Pending;
            };
            Poll::Ready(completion_steps::retire_ready(value, || work.set(None)))
        }
    """)


if __name__ == "__main__":
    check_init_input(cell)
    for cut in ("start_work(init.take())", "returnOk(value)", "std::thread::panicking()",
                "work.set(None)", "work.as_mut().as_pin_mut()", "crate::blocking::isolated",
                "completion_steps::retire_ready(", "work.set(None)))", "SendInput(Some(init))"):
        try:
            check_init_input(cell.replace(cut, ""))
        except Mismatch:
            continue
        raise ValueError(f"unnoticed initializer mutation: {cut}")
    print("Initializer transfer and pinned retirement matched, nine mutations rejected")


def check_condition(cell):
    exact(cell, "pub fn wait_while<", """
        let mut predicate = crate::channel::SendInput(Some(predicate));
        async move {
            while predicate.0.as_mut().unwrap()(&mut *guard) {
                guard = self.wait(guard).await;
            }
            guard
        }
    """)
    exact(cell, "pub async fn wait<'a, T>(", """
        let lock = guard.source();
        let ticket = self.0.lock().unwrap().waits.insert(None);
        let mut wake = WakeRight {
            condition: self,
            ticket: Some(ticket),
        };
        drop(guard);
        std::future::poll_fn(|cx| {
            let observer = cx.waker().clone();
            let mut registration = wake.ticket;
            let (ready, retired) =
                self.0
                    .lock()
                    .unwrap()
                    .waits
                    .poll_retry(&mut registration, Some(observer), true);
            crate::primitives::retire_observer(retired.flatten());
            if ready {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;
        let result = lock.lock().await;
        wake.ticket = None;
        finish_single(&mut self.0.lock().unwrap().single, ticket, 0);
        result
    """)
    exact(cell, "impl Drop for WakeRight<'_>", """
    fn drop(&mut self) {
        let Some(id) = self.ticket else { return };
        let mut state = self.condition.0.lock().unwrap();
        let (old, selected) = state.waits.abandon(&mut self.ticket);
        let end = state.broadcast_end;
        let end = finish_single(&mut state.single, id, end);
        let wake = if redirect(selected, id, end) {
            state.waits.select()
        } else {
            None
        };
        grant_single(&mut state.single, &wake);
        drop(state);
        crate::primitives::retire_observer(old.flatten());
        if let Some((_, Some(wake))) = wake {
            crate::primitives::wake_selected(wake);
        }
    }
    """)


if __name__ == "__main__":
    check_condition(cell)
    for cut in ("SendInput(Some(predicate))", "guard=self.wait(guard).await;",
                "ticket:Some(ticket)", "drop(guard);", "lock.lock().await;",
                "wake.ticket=None;", "finish_single(", "grant_single(", "drop(state);"):
        try:
            check_condition(cell.replace(cut, ""))
        except Mismatch:
            continue
        raise ValueError(f"unnoticed condition mutation: {cut}")
    print("Predicate, reentry and notification forwarding matched, nine mutations rejected")


def check_classes(elastic, fs):
    """Check the concrete slots and public call sites around the verified selector."""
    exact(elastic, "fn pool(class: Class)", """
        static GENERAL: OnceLock<Arc<Elastic>> = OnceLock::new();
        static FILE: OnceLock<Arc<Elastic>> = OnceLock::new();
        static RESOLVER: OnceLock<Arc<Elastic>> = OnceLock::new();
        let (slot, threads, places) = route(
            class,
            (&GENERAL, MAX_THREADS, QUEUE),
            (&FILE, 32, 256),
            (&RESOLVER, 8, 64),
        );
        slot.get_or_init(|| Elastic::new(threads, places, KEEP_ALIVE))
    """)
    exact(fs, "async fn job<R: Send + 'static>(", """
        self.job_in(blocking::Class::File, work).await
    """)
    exact(fs, "async fn job_in<R: Send + 'static>(", """
        let lost = io::Error::from(io::ErrorKind::BrokenPipe);
        match &self.0 {
            Threads::Own(pool) => match pool.submit_wait(work).await {
                Ok(reply) => reply.await.map_err(|_| lost),
                Err(_) => Err(lost),
            },
            Threads::Shared => blocking::spawn_in(class, work)
                .await
                .map_err(|error| match error {
                    JobError::NoThread(error) => error,
                    _ => lost,
                }),
        }
    """)
    exact(fs, "pub async fn resolve(", """
        let host = host.into();
        if let Ok(address) = host.parse::<IpAddr>() {
            return Ok(vec![(address, port).into()]);
        }
        self.look_up(LOOKUP, move || {
            Ok((host.as_str(), port).to_socket_addrs()?.collect())
        })
        .await
    """)
    exact(fs, "async fn look_up<R: Send + 'static>(", """
        let deadline = Instant::now().checked_add(limit);
        let caller = Arc::new(());
        let waiting = Arc::downgrade(&caller);
        let job = self.job_in(blocking::Class::Resolver, move || {
            let expired = || deadline.is_some_and(|due| Instant::now() >= due);
            if waiting.strong_count() == 0 || expired() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            let result = work();
            if expired() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            result
        });
        let result = either(job, Timer::system_at(deadline)).await;
        drop(caller);
        match result {
            Either::Left(result) => result?,
            Either::Right(_) => Err(io::ErrorKind::TimedOut.into()),
        }
    """)


if __name__ == "__main__":
    fs = source("crates/ritsu/src/fs.rs")
    check_classes(elastic, fs)
    for before, after in (("&FILE,", "&GENERAL,"), ("&RESOLVER,", "&FILE,"),
                          ("Class::File,", "Class::Resolver,"),
                          ("Class::Resolver,", "Class::General,"),
                          ("spawn_in(class,", "spawn_in(Class::General,"),
                          ("pool.submit_wait(work)", "blocking::spawn(work)"),
                          ("||expired()", ""), ("ifexpired()", "iffalse")):
        try:
            check_classes(elastic.replace(before, after), fs.replace(before, after))
        except Mismatch:
            continue
        raise ValueError(f"unnoticed blocking class mutation: {before}")
    print("Shared pool slots, private dispatch and resolver deadline matched, eight mutations rejected")


def check_result_retirement(steps):
    exact(steps, "fn retire_ready<", """
        let mut output=SendInput(Some(value));
        clear();
        output.take()
    """)


if __name__ == "__main__":
    steps = source("crates/ritsu/src/sync/completion_steps.rs")
    check_result_retirement(steps)
    try:
        check_result_retirement(steps.replace("clear();", ""))
    except Mismatch:
        print("Completed initializer retirement matched, missing clear rejected")
    else:
        raise ValueError("unnoticed missing initializer retirement")
