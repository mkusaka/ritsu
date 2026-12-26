// Under the queue lock, begin one chain per full-to-writable transition.
// A selected writer passes service on if capacity remains after its commit.
macro_rules! writer_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn start_writer(before: usize, limit: usize) -> bool {
                before == limit
            }
            fn pass_writer(waited: bool, after: usize, limit: usize) -> bool {
                waited && after < limit
            }
        }
    };
}
