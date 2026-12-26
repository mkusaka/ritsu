// The future transfers its pool reference only when the poll owns a
// credit. A successful delivery disarms cleanup by taking this reference.
macro_rules! lease_steps {
    ($emit:ident) => {
        $emit! {
            fn free_turn(free:usize)->bool { free>0 }
            fn stage_lease<P>(source:&mut Option<P>,ready:bool)->Option<P> {
                if ready {source.take()} else {None}
            }
            fn commit_lease<P>(delivery:&mut Option<P>)->P {
                delivery.take().unwrap()
            }
        }
    };
}
