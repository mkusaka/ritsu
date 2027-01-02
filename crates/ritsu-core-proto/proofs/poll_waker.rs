//! Count model, not a proof of Arc internals or of pointer provenance.
use vstd::prelude::*;
fn main() {}
verus! {
struct Refs { strong: nat, other: nat, clones: nat, polling: bool }
enum Op { Begin, Copy, WakeByRef(bool), Consume(bool), End(bool), Release }
impl Refs {
    spec fn valid(self) -> bool {
        self.strong == self.other + self.clones + if self.polling { 1nat } else { 0nat }
    }
    spec fn enabled(self, op:Op) -> bool {
        match op {
            Op::Begin => self.other > 0 && !self.polling,
            Op::Copy | Op::WakeByRef(_) => self.polling || self.clones > 0,
            Op::Consume(_) => self.clones > 0,
            Op::End(_) => self.polling,
            Op::Release => self.other > 0,
        }
    }
    // A wake that schedules transfers the consumed owner or clones the
    // borrowed one. A retained poll reference becomes a runnable again.
    spec fn next(self, op:Op) -> Self {
        match op {
            Op::Begin => Self { other: (self.other-1) as nat, polling: true, ..self },
            Op::Copy => Self { strong: self.strong+1, clones: self.clones+1, ..self },
            Op::WakeByRef(true) => Self { strong: self.strong+1, other: self.other+1, ..self },
            Op::WakeByRef(false) => self,
            Op::Consume(send) => Self { clones: (self.clones-1) as nat,
                strong: if send { self.strong } else { (self.strong-1) as nat },
                other: if send { self.other+1 } else { self.other }, ..self },
            Op::End(keep) => Self { polling:false,
                strong: if keep { self.strong } else { (self.strong-1) as nat },
                other: if keep { self.other+1 } else { self.other }, ..self },
            Op::Release => Self { strong: (self.strong-1) as nat, other: (self.other-1) as nat, ..self },
        }
    }
}
proof fn initial(n:nat)
    ensures (Refs {strong:n, other:n, clones:0, polling:false}).valid(),
{}
proof fn step(r:Refs, op:Op)
    requires r.valid(), r.enabled(op),
    ensures r.strong > 0, r.next(op).valid(),
        r.next(op).strong == 0 ==> !r.next(op).polling && r.next(op).clones == 0,
        op is Begin ==> r.next(op).strong == r.strong,
        op is End ==> r.next(op).clones == r.clones,
{}
}
