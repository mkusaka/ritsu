// The boolean selects the anchor: true for the observation, false for
// the scheduled tick. All arithmetic here uses nonzero period units.
macro_rules! interval_steps {
    ($wrap:ident) => {
        $wrap! {
            /// What to do when a periodic deadline is late.
            #[derive(Clone,Copy,Debug,Default,Eq,PartialEq)]
            pub enum MissedTick {
                /// Deliver every scheduled tick, charging budget for each.
                #[default]
                Burst,
                /// Keep the original phase, skipping to a strictly future tick.
                Skip,
                /// Space ticks by at least one period from the last observation.
                Delay,
            }
            fn advance_tick(policy:MissedTick,period:u128,late:u128) -> (bool,u128) {
                match policy {
                    MissedTick::Burst => (false,period),
                    MissedTick::Skip => (true,period - late % period),
                    MissedTick::Delay => (true,period),
                }
            }
        }
    };
}
