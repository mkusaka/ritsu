include!("../../src/receipt.rs");
macro_rules! checked_receipt {
    (pub fn worker_plan<W>($worker:ident:&Option<Option<W>>, $unchanged:ident:bool) -> Option<bool> $reuse:block
     pub fn registration_plan<R,W>($x:ident:&Slot<R,W>, $same:ident:bool) -> (bool,bool) $plan:block
     pub fn release_receipt<H,R,W>($h:ident:&mut Option<H>, $s:ident:&Slot<R,W>) -> Option<H> $b:block) => {
        verus! {
            fn worker_plan<W>($worker:&Option<Option<W>>,$unchanged:bool) -> (out:Option<bool>)
                ensures match *$worker {
                    None=>out==Some(false),
                    Some(Some(_))=>out==(if $unchanged {Some(true)} else {None}),
                    _=>out.is_none(),
                },
            $reuse
            fn registration_plan<R,W>($x:&Slot<R,W>, $same:bool) -> (out:(bool,bool))
                ensures match *$x {
                    Slot::Waiting(Some(_)) => out==($same,!$same),
                    Slot::Waiting(None) => out==(false,true),
                    _ => out==(false,false),
                },
            $plan
            fn release_receipt<H,R,W>($h:&mut Option<H>, $s:&Slot<R,W>) -> (out:Option<H>)
                ensures match *$s {
                    Slot::Waiting(_) => out.is_none() && *final($h)==*old($h),
                    _ => out==*old($h) && final($h).is_none(),
                },
            $b
        }
    }
}
receipt_steps!(checked_receipt);

