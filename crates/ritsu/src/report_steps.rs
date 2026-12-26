// Take a live listener only after enrollment and a second status load.
macro_rules! report_steps {
    ($emit:ident) => {
        $emit! {
            fn pending_report<T>(unresolved:usize,listener:T)->Option<T> {
                if unresolved==0 {None} else {Some(listener)}
            }
        }
    };
}

// Count physical slots after each drain pass, including the frozen suffix
// until it is actually removed. The proof emitter inserts loop invariants.
macro_rules! count_steps {
    ($emit:ident) => {
        $emit! {
            fn outstanding<T>(batch:&[Option<T>])->usize {
                let mut i=0usize;
                let mut n=0usize;
                while i < batch.len() {
                    if batch[i].is_some() { n+=1; }
                    i+=1;
                }
                n
            }
        }
    };
}

// Only terminal snapshots partition the entire frozen batch.
macro_rules! partition_steps {
    ($emit:ident) => {
        $emit! {
            fn partition(batch:usize,consumed:usize,pending:usize,drained:usize)->Option<(usize,usize,usize)> {
                if pending!=0 || consumed>batch || drained>consumed {None}
                else {Some((batch-consumed,consumed-drained,drained))}
            }
        }
    };
}

macro_rules! scan_steps {
    ($emit:ident) => {
        $emit! {
            fn next_scan(n:u64,seen:bool,scan:Option<bool>)->(u64,bool) {
                match scan {
                    None=>(n,seen),
                    Some(queued)=>(n.saturating_add(1),seen || queued),
                }
            }
        }
    };
}
