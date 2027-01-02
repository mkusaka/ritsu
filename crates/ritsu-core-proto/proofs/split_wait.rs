//! Abstract projection for one driver. The wake step includes delivery of the
//! ring owed by the token protocol. Linux isolation and eventual delivery are
//! assumptions, not proved here. Other drivers stutter in this projection.
use vstd::prelude::*;
fn main() {}

verus! {
struct Driver {
    parked: bool,
    token: bool,
    bell: bool,
    ready: nat,
    taken: nat,
    scanning: bool,
    stopped: bool,
}

enum Step { Park, Ring, Return, Arrive, Begin, Pop, Release, Stop }

spec fn safe(d: Driver, arrivals: nat) -> bool {
    &&& d.parked && d.token ==> d.bell
    &&& d.stopped ==> !d.scanning
    &&& d.ready + d.taken == arrivals
}

spec fn enabled(d: Driver, step: Step) -> bool {
    match step {
        Step::Park => !d.parked && !d.token,
        Step::Return => if d.parked { d.bell || d.ready > 0 } else { d.token },
        Step::Begin => !d.scanning && !d.stopped,
        Step::Pop => d.scanning && d.ready > 0,
        Step::Release => d.scanning,
        Step::Stop => !d.scanning,
        _ => true,
    }
}

spec fn advance(d: Driver, step: Step) -> Driver {
    match step {
        Step::Park => Driver { parked: true, ..d },
        Step::Ring => Driver { token: true, bell: d.bell || d.parked, ..d },
        Step::Return => Driver { parked: false, token: false, bell: false, ..d },
        Step::Arrive => Driver { ready: d.ready + 1, ..d },
        Step::Begin => Driver { scanning: true, ..d },
        Step::Pop => Driver { ready: (d.ready - 1) as nat, taken: d.taken + 1, ..d },
        Step::Release => Driver { scanning: false, ..d },
        Step::Stop => Driver { stopped: true, ..d },
    }
}

proof fn start()
    ensures safe(Driver { parked: false, token: false, bell: false, ready: 0,
                          taken: 0, scanning: false, stopped: false }, 0),
{}

proof fn preserve(d: Driver, n: nat, step: Step)
    requires safe(d, n), enabled(d, step),
    ensures
        safe(advance(d, step), if step is Arrive { n + 1 } else { n }),
        d.stopped ==> advance(d, step).taken == d.taken,
        step is Pop && d.parked && (d.token || d.ready > 1) ==>
            enabled(advance(d, step), Step::Return),
        step is Release ==> enabled(advance(d, step), Step::Stop),
{
    match step {
        Step::Park => {}, Step::Ring => {}, Step::Return => {}, Step::Arrive => {},
        Step::Begin => {}, Step::Pop => {}, Step::Release => {}, Step::Stop => {},
    }
}
}
