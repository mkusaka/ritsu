// Project public push and pop including full rejection and empty pop.
// The caller need not hold the prior publishing thread view.
include!("inline_exec.rs");
macro_rules! client_api {
    (pub fn try_push(&$this:ident,$value:ident:T)->Result<(),T> {
        match $owner:ident.exchange($input:expr) {
            Ok(None)=>$ok:expr,
            Err(Some($original:ident))=>$reject:expr,
            _=>unreachable!($msg:literal),
        }
    }
    pub fn try_pop(&$that:ident)->Option<T> {
        match $consumer:ident.exchange(None) {
            Ok($taken:ident)=>$out:expr,
            Err(_)=>$empty:expr,
        }
    }) => {
        verus! {
            impl<T> Slot<T> {
                fn try_push(&$this,$value:T,Tracked(r):Tracked<&mut Right<T>>,
                    Tracked(vs):Tracked<&mut ViewSeen>)->(out:Result<(),T>)
                    requires owns($this,old(r)),
                    ensures owns($this,final(r)),final(vs)@.contains(old(vs)@),
                        match out {
                            Ok(())=>old(r).data.value().is_none() && *final(r).data.value()==Some($value)
                                && final(r).view==final(vs)@ && final(vs)@.contains(old(r).view) && final(r).last>=old(r).last+2,
                            Err(x)=>x==$value && *final(r)==*old(r),
                        },
                {
                    match $owner.execute($input,Tracked(r),Tracked(vs)) {
                        Ok(None)=>$ok,
                        Err(Some($original))=>$reject,
                        _=>{assert(false);unreachable!()},
                    }
                }
                fn try_pop(&$that,Tracked(r):Tracked<&mut Right<T>>,
                    Tracked(vs):Tracked<&mut ViewSeen>)->(out:Option<T>)
                    requires owns($that,old(r)),
                    ensures owns($that,final(r)),final(vs)@.contains(old(vs)@),
                        match out {
                            Some(x)=>*old(r).data.value()==Some(x) && final(r).data.value().is_none()
                                && final(r).view==final(vs)@ && final(vs)@.contains(old(r).view) && final(r).last>=old(r).last+2,
                            None=>*final(r)==*old(r),
                        },
                {
                    match $consumer.execute(None,Tracked(r),Tracked(vs)) {
                        Ok($taken)=>$out,
                        Err(_)=>$empty,
                    }
                }
            }
        }
    };
}
atomic_slot_api!(client_api);
