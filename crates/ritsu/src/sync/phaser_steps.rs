// Termination at the last representable phase rules out stale arrivals.
macro_rules! phaser_steps {
    ($emit:ident) => {
        $emit! {
            fn enroll(phase:u64,parties:&mut usize)->bool {
                if phase==u64::MAX || *parties==usize::MAX {return false;}
                *parties+=1;
                true
            }
            fn phase_step(phase:&mut u64,parties:&mut usize,arrived:&mut usize,seat:&mut Option<u64>,leave:bool)->bool{
                if leave {
                    *parties-=1;
                    if *seat==Some(*phase) {*arrived-=1;}
                    *seat=None;
                } else if seat.is_none() && *phase!=u64::MAX {
                    *seat=Some(*phase);
                    *arrived+=1;
                } else {
                    return false;
                }
                if *phase!=u64::MAX && *arrived==*parties {
                    *arrived=0;
                    *phase+=1;
                    true
                } else {
                    false
                }
            }
        }
    };
}
