// One reservation per ID. Completion can remove it before publication.
macro_rules! entry_steps {
    ($emit:ident) => {
        $emit! {
            fn next_task_id(id:u64)->Option<u64> {
                if id == u64::MAX { None } else { Some(id + 1) }
            }
            fn reserve_task<T>(tasks:&mut HashMap<u64,Option<T>>,id:u64) {
                tasks.insert(id,None);
            }
            fn publish_task<T>(entry:Option<&mut Option<T>>,task:T)->Option<T> {
                match entry {
                    Some(slot) => {
                        *slot = Some(task);
                        None
                    }
                    None => Some(task),
                }
            }
            fn retire_task<T>(tasks:&mut HashMap<u64,Option<T>>,id:u64)->Option<Option<T>> {
                tasks.remove(&id)
            }
        }
    };
}
