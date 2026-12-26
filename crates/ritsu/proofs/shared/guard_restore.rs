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
