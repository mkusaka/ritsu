#!/usr/bin/env python3
"""Check the three-clone selected-driver protocol including repeated withdrawals."""
import runpy
from collections import deque
from pathlib import Path
from typing import NamedTuple

ROOT = Path(__file__).resolve().parents[1]
helpers = runpy.run_path(str(ROOT / "scripts/future-cuts.py"))
body, compact, ordered = (helpers[k] for k in ("body", "compact", "ordered"))


def cuts(text):
    def exact(signature, expected):
        if body(text, signature) != compact(expected):
            raise ValueError(f"Shared relay changed at {signature}")

    exact("fn select(", """
        let id = match self.driver {
            Some(id) if self.waiting.contains_key(&id) => id,
            _ => *self.waiting.first_key_value()?.0,
        };
        self.selected = Some(id);
        relay_remove(&mut self.waiting, id)
    """)
    exact("fn register(", "relay_enroll(&mut self.0.lock().unwrap().waiting, id, waker)")
    exact("fn drive(", """
        let mut observers = self.0.lock().unwrap();
        let old = relay_enroll(&mut observers.waiting, id, waker);
        let notified = relay_swap(&mut observers.notified, false);
        if notified {
            observers.driver = Some(id);
            observers.selected = None;
        }
        (notified, old)
    """)
    exact("fn leave(", """
        let (old, next) = {
            let mut observers = self.0.lock().unwrap();
            let old = relay_remove(&mut observers.waiting, id);
            let owes = observers.notified && observers.selected == Some(id);
            let next = if owes {
                observers.selected = None;
                observers.select()
            } else { None };
            (old, next)
        };
        retire_observer(old);
        if let Some(next) = next {wake_selected(next);}
    """)
    exact("fn wake_by_ref(", """
        let next = {
            let mut observers = self.0.lock().unwrap();
            if relay_swap(&mut observers.notified, true) {return;}
            observers.select()
        };
        if let Some(next) = next {next.wake();}
    """)
    exact("fn wake_all(", """
        let batch = relay_swap(&mut self.0.lock().unwrap().waiting, BTreeMap::new());
        run_batch(batch, |(id, waker)| {if id != driver {waker.wake();}});
    """)
    exact("impl<F: Future> Drop for Shared<F>", "fn drop(&mut self){self.core.relay.leave(self.id);}")
    exact("impl<F: Future> Drop for Core<F>", """
        fn drop(&mut self) {
            if std::thread::panicking() {
                let state = self.state.get_mut().unwrap_or_else(|err| err.into_inner());
                let abandoned = std::mem::replace(state, State::Panicked);
                let _ = crate::blocking::isolated(|| drop(abandoned));
            }
        }
    """)
    ordered(body(text, "fn shared<"), "notified: true,", "id: relay.subscribe(),")
    poll = body(text, "fn poll(")
    before, tail = poll.split(compact("State::Polling =>"), 1)
    ordered(before, "let mut state = core.state.lock().unwrap();")
    ordered(tail,
            "(None, core.relay.register(self.id, waker)),",
            "let (notified, old) = core.relay.drive(self.id, waker);",
            "let future = if notified {match relay_swap(&mut *state, State::Polling)",
            "drop(state);let Some(future) = future else")
    ordered(tail.split(compact("let output = match attempt"), 1)[-1],
            "Ok(Err(future)) => {core.publish(State::Idle(future));return Poll::Pending;}",
            "core.publish(State::Done(output.clone()));",
            "core.publish(State::Panicked);",
            "Ok(output) => {core.relay.wake_all(self.id);",
            "Err(payload) => {let _ = crate::blocking::isolated(|| core.relay.wake_all(self.id));",
            "resume_unwind(payload)")


def proof_cuts(source, proof):
    """Map the same production statements to the executable Verus clients."""
    steps = compact((ROOT / "crates/ritsu/src/future/shared_steps.rs").read_text())
    for signature, expected in [
        ("fn relay_enroll<W>(", "waiting.insert(id,waker)"),
        ("fn relay_remove<W>(", "waiting.remove(&id)"),
        ("fn relay_swap<T>(", "let mut value=next;std::mem::swap(slot,&mut value);value"),
    ]:
        if body(steps, signature) != compact(expected):
            raise ValueError(f"relay step changed at {signature}")

    def rust(name):
        code = body(source, "fn " + name + "(")
        for receiver in ("self", "observers", "self.0.lock().unwrap()"):
            queue = receiver + ".waiting"
            code = code.replace(f"relay_remove(&mut{queue},id)", f"{queue}.remove(&id)")
            code = code.replace(f"relay_enroll(&mut{queue},id,waker)", f"{queue}.insert(id,waker)")
        return code

    def checked(name, expected):
        # Extract executable bodies only. Contracts contain Rust blocks too.
        item = proof.split("\n    fn " + name + "(")
        if len(item) != 2:
            raise ValueError(f"expected one checked {name}")
        actual = item[1].split("\n    {\n", 1)[-1].split("\n    }\n", 1)[0]
        if compact(actual) != compact(expected):
            raise ValueError(f"relay proof drift in {name}")

    # Use the checked ordered-key iterator for the library minimum.
    # The verifier receives the effectful map lookup before the guard.
    priority = "self.waiting.contains_key(&id)"
    cached = "let registered=match self.driver {Some(id)=>" + priority + ",None=>false,};"
    selector = rust("select").replace(priority, "registered")
    selector = selector.replace("*self.waiting.first_key_value()?.0",
                                "match minimum(&self.waiting) {Some(k)=>k,None=>return None}")
    checked("select", cached + selector)
    lock = "letmutobservers=self.0.lock().unwrap();"
    subscribe = rust("subscribe").split(lock)[1]
    subscribe = subscribe.replace("observers.next", "*next")
    subscribe = subscribe.replace('.expect("observeridentityexhausted")', '.unwrap()')
    temporal = (ROOT / "crates/verus-async/temporal/shared_driver.rs").read_text()
    prefix, returned = subscribe.rsplit(";", 1)
    ordered(compact(temporal).split("fnsubscribe(", 1)[1],
            prefix + ";", "(" + returned + ",Ghost(t))")
    checked("register", rust("register").replace("self.0.lock().unwrap().", "self."))
    drive = rust("drive").split(lock)[1].replace("observers.", "self.")
    drive = drive.replace("old", "old_waker").replace("relay_swap(&mutself.notified,false)",
                                                     "swap_bit(&mutself.notified,false)")
    checked("drive", drive)
    wake = rust("wake_by_ref").split(lock)[1].split("};ifletSome(next)")[0]
    wake = wake.replace("return;", "returnNone;").replace("observers.", "self.")
    wake = wake.replace("relay_swap(&mutself.notified,true)", "swap_bit(&mutself.notified,true)")
    checked("signal", wake)
    leave = rust("leave").split(lock)[1].split("};retire_observer")[0]
    leave = leave.replace("old", "removed").replace("observers.", "self.")
    checked("leave", leave)
    drain = rust("wake_all").split("run_batch(batch,")[0]
    checked("detach", drain.replace("letbatch=relay_swap(&mutself.0.lock().unwrap().waiting,BTreeMap::new());",
                                   "letmutbatch=BTreeMap::new();std::mem::swap(&mutself.waiting,&mutbatch);batch"))


class State(NamedTuple):
    live: int
    waiting: int
    due: int  # Selected callback or scheduled parent, consumed on poll or drop.
    notified: bool
    driver: int
    selected: int
    polling: bool


def select(s, fault):
    if not s.waiting:
        return s
    first = s.waiting & -s.waiting
    chosen = s.driver if s.waiting & s.driver and fault != "ignore-driver" else first
    return s._replace(selected=chosen, waiting=s.waiting ^ chosen, due=s.due | chosen)


def leave(s, bit, fault):
    s = s._replace(live=s.live & ~bit, waiting=s.waiting & ~bit, due=s.due & ~bit)
    if s.notified and s.selected == bit:
        s = s._replace(selected=0)
        if fault != "forget-handoff":
            s = select(s, fault)
    return s


def steps(s, fault):
    if not s.notified:
        yield "wake", select(s._replace(notified=True), fault)
    if s.polling:
        yield "pending", s._replace(polling=False)
        # Publication makes future polls terminal. At this cut callbacks
        # already taken out of waiting must be covered separately.
        others = (s.waiting | s.due) & ~s.driver
        batch = 0 if fault == "skip-batch" else s.waiting & ~s.driver
        if others & ~(batch | s.due):
            raise ValueError(f"missing terminal delivery at {s}")
    for bit in (1, 2, 4):
        if not (s.live & bit) or (s.polling and bit == s.driver):
            continue
        yield f"drop {bit}", leave(s, bit, fault)
        registered = s._replace(waiting=s.waiting | bit, due=s.due & ~bit)
        if s.notified and not s.polling:
            registered = registered._replace(driver=bit, selected=0, notified=False, polling=True)
        yield f"poll {bit}", registered


def explore(fault=None):
    initial = State(7, 0, 0, True, 0, 0, False)
    traces = {initial: ()}
    todo = deque([initial])
    while todo:
        s = todo.popleft()
        if ((s.waiting | s.due) & ~s.live
                or s.selected & ~s.due
                or s.selected & s.waiting
                or (s.selected and not s.notified)
                or (s.notified and s.waiting and not s.selected)
                or (s.polling and s.notified and s.selected != s.driver)):
            raise ValueError(f"lost driver at {s} after {traces[s]}")
        for op, after in steps(s, fault):
            if after not in traces:
                traces[after] = traces[s] + (op,)
                todo.append(after)
    return len(traces)


if __name__ == "__main__":
    source = compact((ROOT / "crates/ritsu/src/future/shared.rs").read_text())
    cuts(source)
    proof = (ROOT / 'crates/verus-async/proofs/shared_driver.rs').read_text()
    proof_cuts(source, proof)
    try:
        proof_cuts(source, proof.replace('self.selected=Some(id);', ''))
    except ValueError:
        pass
    else:
        raise ValueError('missing checked selection escaped comparison')
    for cut in ("observers.select()", "observers.selected=None;", "core.relay.drive(self.id,waker)",
                "run_batch(batch,", "isolated(||core.relay.wake_all", "isolated(||drop(abandoned)"):
        try:
            cuts(source.replace(cut, ""))
        except ValueError:
            continue
        raise ValueError(f"unnoticed source change: {cut}")
    count = explore()
    for broken in ("ignore-driver", "forget-handoff", "skip-batch"):
        try:
            explore(broken)
        except ValueError:
            continue
        raise ValueError(f"surviving mutation: {broken}")
    print(f"Shared selected driver: {count} states, ten mutations rejected")
