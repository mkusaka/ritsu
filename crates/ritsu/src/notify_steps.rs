// Release the publisher's local right before returning the owner's
// notification. The lock or waker contains no user payload.
macro_rules! notify_steps {
    ($emit:ident) => {
        $emit! {
            pub(crate) fn after_release<T,O>(_right:T,owner:Option<O>)->Option<O> {
                owner
            }
        }
    };
}
