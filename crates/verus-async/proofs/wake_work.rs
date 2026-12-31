// Signal::transition uses apply, including the extra idle-cancellation enqueue.
include!("lifecycle.rs");
#[path = "shared/work.rs"]
mod work;

verus! {
spec fn publications() -> work::Meter<State,Event> {
    work::Meter {
        per_find: 1, per_tick: 0, burst: 1,
        left: |s:State| if s == State::Queued || s == State::Terminal { 0 } else { 1 },
        work: |s:State,e:Event| if apply(s,e).2 { 1 } else { 0 },
        event: |s:State,e:Event| if e == Event::Begin && s == State::Queued {
            work::Event::Find
        } else { work::Event::Other },
    }
}

proof fn wake_bound(states:Seq<State>, events:Seq<Event>, n:nat)
    requires states.len() == events.len()+1, n <= events.len(),
        forall|i:int| 0 <= i < n ==> states[i+1] == apply(states[i],#[trigger] events[i]).0,
    ensures ({ let t = publications().total(states,events,n); t.work <= t.finds + 1 }),
{
    let m = publications();
    assert forall|i:int| 0 <= i < n implies m.step(states[i],#[trigger] events[i],states[i+1]) by {
        match states[i] {
            State::Queued => {}, State::Running => {}, State::Idle => {},
            State::Notified => {}, State::Cancelling => {}, State::Terminal => {},
        }
    }
    m.bound(states,events,n);
}
}
