include!("../../src/runtime/handoff_steps.rs");
macro_rules! checked_handoff {
    (fn accept_claim<T>($job:ident: Option<T>, $closed:ident: bool) -> Result<Option<T>, Option<T>> $accept:block
     fn stage_legacy<T>($a:ident:&mut Option<T>, $x:ident:T) $legacy_put:block
     fn take_legacy<T>($b:ident:&mut Option<T>) -> T $legacy_take:block
     fn stage_slot<T>($s:ident:&AtomicSlot<T>, $v:ident:T) $put:block
     fn take_slot<T>($t:ident:&AtomicSlot<T>) -> T $take:block) => {
        verus! {
            fn accept_claim<T>($job:Option<T>,$closed:bool) -> (out:Result<Option<T>,Option<T>>)
                ensures out == (if $closed {Err($job)} else {Ok($job)}),
            $accept
            fn stage_legacy<T>($a:&mut Option<T>, $x:T)
                requires old($a).is_none(),
                ensures *final($a) == Some($x),
            $legacy_put
            fn take_legacy<T>($b:&mut Option<T>) -> (out:T)
                requires old($b).is_some(),
                ensures *old($b)==Some(out),final($b).is_none(),
            $legacy_take
            fn stage_slot<T>($s:&mut AtomicSlot<T>, $v:T)
                requires old($s).wf(),old($s).value().is_none(),
                ensures final($s).wf(),final($s).value() == Some($v),
            $put
            fn take_slot<T>($t:&mut AtomicSlot<T>) -> (out:T)
                requires old($t).wf(), old($t).value().is_some(),
                ensures final($t).wf(),old($t).value() == Some(out), final($t).value().is_none(),
            $take
        }
    }
}
handoff_steps!(checked_handoff);
