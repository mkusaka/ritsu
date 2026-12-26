// A pending job stays pinned in its slot. On every terminal exit the
// owner takes the owning handle before releasing the slot.
macro_rules! owned_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn take_job<T>(job:&mut Option<T>,pending:bool)->Option<T> {
                if pending {None} else {job.take()}
            }
        }
    };
}
