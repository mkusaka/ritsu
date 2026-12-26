#!/usr/bin/env python3
"""Guard the lock and callback boundaries of the observer and listener proofs."""
import runpy
import sys
from pathlib import Path

helpers = runpy.run_path(str(Path(__file__).with_name("future-cuts.py")))
compact, body = helpers["compact"], helpers["body"]


def exact(source, signature, expected):
    if body(source, signature) != compact(expected):
        raise ValueError(f"observer protocol changed in {signature}")


def check(source, registration):
    slot = body(registration, "impl AtomicWaker")
    exact(slot, "fn register(", """
        let next = observer.clone();
        let old = register(&mut *self.0.lock().unwrap(), next);
        super::retire_observer(old);
    """)
    exact(slot, "fn take(", "claim(&mut *self.0.lock().unwrap())")
    exact(slot, "fn wake(", "if let Some(waker)=self.take(){super::wake_selected(waker);}")
    exact(registration, "impl Drop for AtomicWaker", """
        fn drop(&mut self) {
            let slot=self.0.get_mut().unwrap_or_else(|poisoned|poisoned.into_inner());
            super::retire_observer(claim(slot));
        }
    """)
    exact(source, "fn wake_selected(", "finish_observer(waker,Waker::wake);")
    exact(source, "fn retire_observer(", """
        if let Some(waker)=waker {finish_observer(waker,drop);}
    """)
    exact(source, "fn finish_observer(", """
        finish_one((waker,finish),std::thread::panicking(),
            |(waker,finish)|{let _=crate::blocking::isolated(||finish(waker));},
            |(waker,finish)|finish(waker),);
    """)

    queue = body(registration, "impl WaitQueue")
    exact(queue, "fn register(", "self.0.listen()")
    exact(queue, "fn wake_one(", """
        let queue=&self.0;
        let next=queue.0.lock().unwrap().select();
        if let Some((_,waker))=next{
            if let Some(w)=waker{super::wake_selected(w);}
            true
        } else {false}
    """)
    exact(queue, "fn wake_all(", "self.0.notify_all()")
    storage = body(source, "impl EventQueue")
    exact(storage, "fn subscribe(", """
        let mut queue=state.lock().unwrap();
        let EventQueue{next,head,tail}=&mut *queue;
        subscribe_event(head,tail,next,None)
    """)
    exact(storage, "fn select(", "select_event(&mut self.head,&mut self.tail)")
    exact(storage, "fn batch(", "detach_event(&mut self.head,&mut self.tail)")
    event = body(source.partition("pubstructEvent(")[2], "impl Event")
    exact(event, "fn listen(", "Listener(Enrollment{ticket:self.subscribe(),queue:self.0.clone(),})")
    exact(event, "fn subscribe(", "EventQueue::subscribe(&self.0)")
    exact(event, "fn notify_all(", """
        let (head,tail)=self.0.lock().unwrap().batch();
        let count=usize::from(head.is_some())+tail.len();
        if tail.is_empty(){
            if let Some((_,Some(waker)))=head{wake_selected(waker);}
        } else {
            wake_batch(head.into_iter().map(|(_,w)|w).chain(tail.into_values()).flatten(),);
        }
        count
    """)
    exact(body(source, "Future for Enrollment<Q>"), "fn poll(", """
        let this=self.get_mut();
        if !listening(this.ticket){return Poll::Ready(());}
        let next=cx.waker().clone();
        let mut queue=this.queue.lock().unwrap();
        let EventQueue{head,tail,..}=&mut *queue;
        let replacement=refresh_event(head,tail,&mut this.ticket,Some(next));
        drop(queue);
        if replacement.is_ok(){Poll::Pending}else{Poll::Ready(())}
    """)
    exact(body(source, "Drop for Enrollment<Q>"), "fn drop(", """
        if listening(self.ticket){
            let old={
                let mut queue=self.queue.lock().unwrap();
                let EventQueue{head,tail,..}=&mut *queue;
                cancel_event(head,tail,self.ticket)
            };
            retire_observer(old.flatten());
        }
    """)
    exact(source, "fn wake_batch(", "run_batch(observers,Waker::wake);")
    exact(source, "fn run_batch<T>(", """
        let failure=visit_all(items,|item|{
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(||run(item)))
                .err().map(|payload|(payload,std::thread::panicking()))
        },|discard|{let _=crate::blocking::isolated(||drop(discard));},);
        if let Some(payload)=failure{std::panic::resume_unwind(payload);}
    """)


def check_park(word, public):
    parker = body(public, "impl Parker")
    exact(parker, "fn park(", "self.0.park();")
    exact(parker, "fn park_timeout(", """
        if self.0.claim(){return true;}
        let guard=self.0.sleeping.lock().unwrap();
        let (_guard,_)=self.0.changed.wait_timeout_while(guard,duration,|_|self.0.waiting()).unwrap();
        self.0.finish()
    """)
    exact(body(public, "impl Unparker"), "fn unpark(", "self.0.wake();")
    state = body(word, "impl ParkState")
    exact(state, "fn park(", """
        if self.claim(){return;}
        let mut guard=self.sleeping.lock().unwrap();
        while self.waiting(){guard=self.changed.wait(guard).unwrap();}
        let ready=self.finish();
        debug_assert!(ready);
    """)
    exact(state, "fn wake(", "if self.advertise(){self.notify_registered();}")
    exact(state, "fn notify_registered(", """
        let _guard=self.sleeping.lock().unwrap();
        self.changed.notify_one();
    """)


def main(root):
    src = root / "crates/ritsu/src"
    sources = [compact((src / file).read_text()) for file in
               ("primitives.rs", "primitives/registration.rs")]
    check(*sources)
    controls = [
        (1, "super::retire_observer(old);"), (1, "super::retire_observer(claim(slot));"),
        (1, "super::wake_selected(waker);"), (1, "queue.0.lock().unwrap().select()"),
        (0, "std::thread::panicking()"), (0, "finish_observer(waker,drop);"),
        (0, "ticket:self.subscribe()"), (0, "refresh_event(head,tail,&mutthis.ticket,Some(next))"),
        (0, "drop(queue);ifreplacement.is_ok()"), (0, "cancel_event(head,tail,self.ticket)"),
        (0, "self.0.lock().unwrap().batch()"), (0, ".chain(tail.into_values())"),
        (0, "run_batch(observers,Waker::wake);"), (0, "std::panic::resume_unwind(payload);"),
    ]
    for index, operation in controls:
        changed = sources.copy()
        changed[index] = changed[index].replace(operation, "")
        try:
            check(*changed)
        except ValueError:
            continue
        raise ValueError(f"missed observer mutation: {operation}")
    print(f"Observer and listener cuts matched, {len(controls)} source mutations rejected")
    park = [compact((src / "primitives" / name).read_text()) for name in ("park.rs", "signals.rs")]
    check_park(*park)
    for index, operation in [
        (0, "let_guard=self.sleeping.lock().unwrap();"), (0, "self.advertise()"),
        (0, "whileself.waiting()"), (1, "self.0.claim()"), (1, "self.0.waiting()"),
        (1, "self.0.finish()"),
    ]:
        changed = park.copy()
        changed[index] = changed[index].replace(operation, "")
        try:
            check_park(*changed)
        except ValueError:
            continue
        raise ValueError(f"missed park mutation: {operation}")
    print("Parker cuts matched, six source mutations rejected")


if __name__ == "__main__":
    main(Path(sys.argv[1]) if len(sys.argv) > 1 else Path(__file__).resolve().parents[1])
