// This exact CAS and store shape is consumed by the Verus harness.
// The only access to the cell occurs between claim and publication.
macro_rules! atomic_slot_steps {
    ($emit:ident) => {
        $emit! {
            const EMPTY:u8=0;
            const FULL:u8=1;
            const BUSY:u8=2;
            fn exchange(&self,next:Option<T>)->Result<Option<T>,Option<T>> {
                let (expected,after)=if next.is_some() {(EMPTY,FULL)} else {(FULL,EMPTY)};
                let claim=self.state.compare_exchange(expected,BUSY,Ordering::Acquire,Ordering::Relaxed);
                if claim.is_err(){ return Err(next); }
                // SAFETY: only a successful claim can enter BUSY. No other
                // operation reads or writes the cell while BUSY. This
                // replacement moves both options without dropping T.
                let prior=unsafe { replace_cell(&self.data,next) };
                self.state.store(after,Ordering::Release);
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
