// All operations are serialized by the pool mutex. A worker releasing
// the lock to run a closure already owns its job and queue permit.
macro_rules! elastic_steps {
    ($emit:ident) => {
        $emit! {
            fn needs_worker(queued:usize,idle:usize,threads:usize,limit:usize)->bool {
                queued>=idle && threads<limit
            }
            fn started_counts(threads:usize,idle:usize)->(usize,usize) {
                (threads+1,idle+1)
            }
            fn retired_counts(threads:usize,idle:usize)->(usize,usize) {
                (threads-1,idle-1)
            }
            fn offer_job<J>(queue:&mut VecDeque<J>,job:J) {
                queue.push_back(job);
            }
            fn take_job<J>(queue:&mut VecDeque<J>)->Option<J> {
                queue.pop_front()
            }
            fn timeout_exit(expired:bool,empty:bool)->bool {
                expired && empty
            }
        }
    };
}
