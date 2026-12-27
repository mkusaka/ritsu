// Only the frozen prefix is visible here. Consume and account for a
// missing reply in the same pass, even if other CQEs left holes.
macro_rules! retire_steps {
    ($emit:ident) => {
        $emit! {
            fn retire_prefix<T,F:Fn(T)>(slots:&mut [Option<T>],confirmed:bool,release:F)->usize {
                if !confirmed {return 0;}
                let mut i=0usize;
                let mut retired=0usize;
                while i<slots.len() {
                    if let Some(value)=after_drain(&mut slots[i],confirmed) {
                        release(value);
                        retired+=1;
                    }
                    i+=1;
                }
                retired
            }
        }
    };
}

// The kernel consumes one prefix. A completely unentered SQ has no
// submitted slots regardless of how many SQEs have been staged.
macro_rules! tail_steps {
    ($emit:ident) => {
        $emit! {
            fn frozen_cut(n:usize,entered:bool,pending:usize)->usize {
                if entered {consumed_prefix(n,pending)} else {0}
            }
            fn return_suffix<T,F:Fn(T)>(slots:&mut [Option<T>],cut:usize,release:F) {
                let mut i=cut;
                while i<slots.len() {
                    if let Some(value)=withdraw(&mut slots[i],i,cut) {
                        release(value);
                    }
                    i+=1;
                }
            }
        }
    };
}

// A low-byte hit identifies only a candidate slot. Compare the whole
// generation before moving any resource out of the submitted prefix.
macro_rules! batch_claim_steps {
    ($emit:ident) => {
        $emit! {
            fn claim_batch<T,F:Fn(&T)->u64>(batch:&mut [Option<T>],token:u64,tag:F)->Option<T> {
                let i=data_index(token);
                if i>=batch.len() {return None;}
                let expected=tag(batch[i].as_ref()?);
                claim_completion(&mut batch[i],expected,token)
            }
        }
    };
}

// Only submitted slots can require late kernel service.
macro_rules! pending_steps {
    ($emit:ident) => {
        $emit! {
            fn pending_prefix<T>(batch:&[Option<T>],consumed:usize)->bool {
                let mut i=0usize;
                while i<consumed {
                    if batch[i].is_some() {return true;}
                    i+=1;
                }
                false
            }
        }
    };
}

// The active batch charges exactly one outstanding operation when
// the generation check actually returned a live slot.
#[allow(unused_macros)]
macro_rules! debit_steps {
    ($emit:ident) => {
        $emit! {
            fn debit<T>(item:Option<T>,left:&mut usize)->Option<T> {
                let value=item?;
                *left-=1;
                Some(value)
            }
        }
    };
}

// A later data CQE or failed marker cannot invalidate an earlier drain
// in the same CQ window. Only an accepted marker bypasses data dispatch.
macro_rules! observe_marker_steps {
    ($emit:ident) => {
        $emit! {
            fn observe_marker(confirmed:&mut bool,armed:bool,tag:u64,rc:i32)->bool {
                if witnessed(armed,tag,rc) {
                    *confirmed=true;
                    return true;
                }
                false
            }
        }
    };
}
