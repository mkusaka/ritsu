// Only one live generation occupies the embedded slot. Exhaustion
// permanently selects the ordinary broadcast queue.
macro_rules! edge_steps {
    ($emit:ident) => {
        $emit! {
            fn enroll<W>(high:&mut u64, slot:&mut Option<(u64,Option<W>)>)->Option<u64>{
                if slot.is_some() || *high==u64::MAX {return None;}
                *high+=1;
                *slot=Some((*high,None));
                Some(*high)
            }
            fn exchange<W>(slot:&mut Option<(u64,Option<W>)>,id:u64, w:W)->Result<Option<W>,W>{
                match slot {
                    Some((key,held))=>if *key==id {let old=held.take(); *held=Some(w); Ok(old)} else {Err(w)},
                    _=>Err(w),
                }
            }
            fn detach_edge<W>(slot:&mut Option<(u64,Option<W>)>,id:u64)->Option<W>{
                match &*slot {
                    Some((key,_)) if *key==id=>slot.take().unwrap().1,
                    _=>None,
                }
            }
        }
    };
}
