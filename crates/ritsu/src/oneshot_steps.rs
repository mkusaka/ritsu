// Each transition uses one mutex. Returned payloads and observers must
// outlive the critical section before any destruction or callback.
macro_rules! oneshot_steps {
    ($emit:ident) => {
        $emit! {
            fn complete<T,W>(slot:&mut Slot<T>,waiting:&mut Option<W>,value:T)->(Result<(),T>,Option<W>){
                let result=publish(slot,value);
                (result,claim(waiting))
            }
            fn retire<T,W>(slot:&mut Slot<T>,waiting:&mut Option<W>)->(Slot<T>,Option<W>){
                let old=close(slot);
                (old,claim(waiting))
            }
            fn poll_once<T,W>(slot:&mut Slot<T>,waiting:&mut Option<W>,next:W)
                ->(Result<T,TryTakeError>,Option<W>,Option<W>){
                let prior=register(waiting,next);
                let result=take(slot);
                let cleanup=if matches!(result,Err(TryTakeError::Empty)) {None} else {claim(waiting)};
                (result,prior,cleanup)
            }
        }
    };
}
