include!("../../src/primitives/failure_steps.rs");
macro_rules! checked_fault {
    (fn retain_failure<F>($s:ident:&mut Option<F>,$f:ident:F,$u:ident:bool)->Option<F> $body:block) => {
        verus! {
            fn retain_failure<F>($s:&mut Option<F>,$f:F,$u:bool)->(out:Option<F>)
                ensures if $u || old($s).is_some() {
                    *final($s)==*old($s) && out==Some($f)
                } else {
                    *final($s)==Some($f) && out.is_none()
                },
            $body
        }
    }
}
failure_steps!(checked_fault);
