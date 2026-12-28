// Caller holds the bucket lock throughout each refill and charge.
macro_rules! rate_steps {
    ($emit:ident) => {
        $emit! {
            fn uncontended(waiting:usize)->bool {
                waiting==0
            }
            fn observed<T>(seen:T,now:T,later:bool)->T {
                if later { now } else { seen }
            }
            fn refill(tokens:u32,capacity:u32,periods:u128)->(u32,bool) {
                if periods>=(capacity-tokens) as u128 {
                    (capacity,true)
                } else {
                    (tokens+periods as u32,false)
                }
            }
            fn charge(tokens:u32,request:u32)->Result<u32,u32> {
                if request<=tokens { Ok(tokens-request) } else { Err(request-tokens) }
            }
            fn matured<T>(deadline:Option<T>,reached:bool)->Result<T,Option<T>> {
                match deadline {
                    Some(due) if reached => Ok(due),
                    other => Err(other),
                }
            }
        }
    };
}
