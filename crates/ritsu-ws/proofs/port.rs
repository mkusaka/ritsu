// Mutex serialization and invocation of Drop are premises. A successful
// partial write changes the chunk while the writer is exclusively held.
use vstd::prelude::*;
include!("../src/port_steps.rs");

macro_rules! checked_port {
    (fn take_port<P>($s:ident:&mut Option<P>)->Option<P> $take:block
     fn restore_port<P>($a:ident:&mut Option<P>,$b:ident:&mut Option<P>) $give:block) => {
        verus! {
            fn take_port<P>($s:&mut Option<P>)->(out:Option<P>)
                ensures out==*old($s), final($s).is_none(),
            $take
            fn restore_port<P>($a:&mut Option<P>,$b:&mut Option<P>)
                requires old($a).is_none(),old($b).is_some(),
                ensures *final($a)==*old($b),final($b).is_none(),
            $give
        }
    }
}
port_steps!(checked_port);

verus! {
fn cancelled<W,C>(writer:W,chunk:C,initial:usize,progress:usize,attempts:usize)
    ->(out:(W,C,usize))
    requires initial<=progress,
    ensures out==(writer,chunk,progress),
{
    let mut slot=Some((writer,chunk,initial));
    let (w,c,_)=take_port(&mut slot).unwrap();
    let mut remaining=attempts;
    while remaining!=0
        invariant slot.is_none(),
        decreases remaining,
    {
        let other=take_port(&mut slot);
        assert(other.is_none());
        remaining-=1;
    }
    let mut held=Some((w,c,progress));
    restore_port(&mut slot,&mut held);
    let resumed=take_port(&mut slot).unwrap();
    assert(held.is_none() && slot.is_none());
    resumed
}
}
fn main(){}
