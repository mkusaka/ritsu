// SC atomic permissions check operand effects. The model orders are
// obligations on the shared instruction bodies. Visibility is checked
// separately by the iRC11 client.
use vstd::atomic::PermissionU8;
include!("../../ritsu/src/primitives/park_atomic.rs");
verus! {
enum Ordering { Acquire, Release, Relaxed }
struct Word {
    cell:PAtomicU8,
    perm:Tracked<PermissionU8>,
}
impl Word {
    spec fn inv(&self)->bool {self.cell.id()==self.perm@.id()}
    spec fn value(&self)->u8 {self.perm@.value()}
    fn new()->(out:Self)
        ensures out.inv(),out.value()==IDLE,
    {
        let (cell,perm)=PAtomicU8::new(IDLE);
        Self{cell,perm}
    }
    fn fetch_sub(&mut self,n:u8,order:Ordering)->(out:u8)
        requires old(self).inv(),n==1,order==Ordering::Acquire,
            old(self).value()==IDLE || old(self).value()==SIGNAL,
        ensures final(self).inv(),final(self).cell.id()==old(self).cell.id(),
            out==old(self).value(),final(self).value()==if out==IDLE {WAITING} else {IDLE},
    {
        self.cell.fetch_sub_wrapping(Tracked(self.perm.borrow_mut()),n)
    }
    fn load(&self,order:Ordering)->(out:u8)
        requires self.inv(),order==Ordering::Acquire,
        ensures out==self.value(),
    {
        self.cell.load(Tracked(self.perm.borrow()))
    }
    fn swap(&mut self,v:u8,order:Ordering)->(out:u8)
        requires old(self).inv(),
            (v==IDLE && order==Ordering::Acquire) || (v==SIGNAL && order==Ordering::Release),
        ensures final(self).inv(),final(self).cell.id()==old(self).cell.id(),
            out==old(self).value(),final(self).value()==v,
    {
        self.cell.swap(Tracked(self.perm.borrow_mut()),v)
    }
}
}

macro_rules! checked_atomics {
    (fn claim($c:ident) $claim:block
     fn waiting($w:ident) $waiting:block
     fn finish($f:ident) $finish:block
     fn advertise($a:ident) $advertise:block) => {
        verus! {
            fn claim_cut($c:&mut Word)->(got:bool)
                requires old($c).inv(),old($c).value()==IDLE || old($c).value()==SIGNAL,
                ensures final($c).inv(),final($c).cell.id()==old($c).cell.id(),
                    got==(old($c).value()==SIGNAL),final($c).value()==if got {IDLE} else {WAITING},
            $claim
            fn waiting_word($w:&Word)->(wait:bool)
                requires $w.inv(),
                ensures wait==($w.value()==WAITING),
            $waiting
            fn finish_word($f:&mut Word)->(got:bool)
                requires old($f).inv(),
                ensures final($f).inv(),final($f).cell.id()==old($f).cell.id(),
                    got==(old($f).value()==SIGNAL),final($f).value()==IDLE,
            $finish
            fn advertise_word($a:&mut Word)->(notify:bool)
                requires old($a).inv(),
                ensures final($a).inv(),final($a).cell.id()==old($a).cell.id(),
                    notify==(old($a).value()==WAITING),final($a).value()==SIGNAL,
            $advertise
        }
    }
}
park_atomic!(checked_atomics);
