// The public CAS and leased swap share the exact same cell movement.
// The only access to the cell occurs between claim and publication.
macro_rules! atomic_slot_steps {
    ($emit:ident) => {
        atomic_slot_steps!($emit,exchange,self,next,expected,
            let claim=self.state.compare_exchange(expected,BUSY,Ordering::Acquire,Ordering::Relaxed);
            if claim.is_err(){ return Err(next); }
        );
    };
    ($emit:ident,leased) => {
        atomic_slot_steps!($emit,exchange_held,self,next,expected,
            let prior_state=self.state.swap(BUSY,Ordering::Acquire);
            if prior_state!=expected {
                // Never release a concurrent owner's BUSY tag. If the
                // occupancy was wrong, restore it before rejecting.
                if prior_state!=BUSY { self.state.store(prior_state,Ordering::Release); }
                return Err(next);
            }
        );
    };
    ($emit:ident,$name:ident,$this:ident,$next:ident,$expected:ident,$($acquire:tt)*) => {
        $emit! {
            const EMPTY:u8=0;
            const FULL:u8=1;
            const BUSY:u8=2;
            fn $name(&$this,$next:Option<T>)->Result<Option<T>,Option<T>> {
                let ($expected,after)=if $next.is_some() {(EMPTY,FULL)} else {(FULL,EMPTY)};
                $($acquire)*
                // SAFETY: only a successful claim can enter BUSY. No other
                // operation reads or writes the cell while BUSY. This
                // replacement moves both options without dropping T.
                let prior=unsafe { replace_cell(&$this.data,$next) };
                $this.state.store(after,Ordering::Release);
                Ok(prior)
            }
        }
    };
}

macro_rules! atomic_slot_api {
    ($emit:ident) => {
        $emit! {
            pub fn try_push(&self,value:T)->Result<(),T> {
                match self.exchange(Some(value)) {
                    Ok(None)=>Ok(()),
                    Err(Some(original))=>Err(original),
                    _=>unreachable!("invalid slot state"),
                }
            }
            pub fn try_pop(&self)->Option<T> {
                match self.exchange(None) {
                    Ok(value)=>value,
                    Err(_)=>None,
                }
            }
        }
    };
}
