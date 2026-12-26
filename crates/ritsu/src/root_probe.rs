// Advisory only. Never dispatch based on the relaxed hint or sleep
// without a final queue check under the mutex.
macro_rules! root_probe {
    ($emit:ident) => {
        $emit! {
            #[derive(Clone,Copy)]
            enum OwnerWait {Running,Probing,Parked}

            fn announce(mode:OwnerWait)->(bool,bool) {
                match mode {
                    OwnerWait::Running=>(false,false),
                    OwnerWait::Probing=>(true,false),
                    OwnerWait::Parked=>(false,true),
                }
            }

            fn spin_allowance(budget:u16,misses:u16)->u16 {
                if probe_limit(misses)>1 {budget} else {0}
            }

            fn recheck(misses:&mut u16,root:bool,nonempty:bool)->bool {
                if root || nonempty {
                    *misses=0;
                    true
                } else {
                    *misses=miss_count(*misses);
                    false
                }
            }
        }
    };
}
