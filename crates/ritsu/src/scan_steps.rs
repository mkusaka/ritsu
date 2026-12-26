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
