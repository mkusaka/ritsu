include!("../../src/sync/guard_steps.rs");
macro_rules! checked_restore_guard {
    (fn restore_guard<T>($s:ident:&mut Option<T>,$g:ident:&mut Option<T>) $body:block) => {
        verus! {
            fn restore_guard<T>($s:&mut Option<T>,$g:&mut Option<T>)
                requires old($s).is_none(),old($g).is_some(),
                ensures *final($s)==*old($g),final($g).is_none(),
            $body
        }
    }
}
guard_steps!(checked_restore_guard);

macro_rules! checked_access {
    (fn view_slot<T>($v:ident:&Option<T>)->&T $view:block
     fn edit_slot<T>($m:ident:&mut Option<T>)->&mut T $edit:block
     fn take_slot<T>($t:ident:Option<T>)->T $take:block) => {
        verus! {
            fn view_slot<T>($v:&Option<T>)->(out:&T)
                requires $v.is_some(),
                ensures Some(*out)==*$v,
            $view
            fn edit_slot<T>($m:&mut Option<T>)->(out:&mut T)
                requires old($m).is_some(),
                ensures Some(*out)==*old($m),Some(*final(out))==*final($m),
            $edit
            fn take_slot<T>($t:Option<T>)->(out:T)
                requires $t.is_some(),
                ensures Some(out)==$t,
            $take
        }
    }
}
guard_access!(checked_access);

verus! {
fn exchange_value<T>(slot:&mut T,mut new:T)->(out:T)
    ensures *final(slot)==new,out==*old(slot),
{
    std::mem::swap(slot,&mut new);
    new
}
}
