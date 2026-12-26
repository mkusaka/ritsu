macro_rules! batch_steps {
    ($emit:ident) => {
        $emit! {
            fn detach_batch<T>(queue:&mut VecDeque<T>,out:&mut VecDeque<T>) -> bool {
                let free=out.len(); let ready=queue.len(); if free != 0 || ready == 0 {return false;}
                std::mem::swap(queue,out);
                true
            }
        }
    };
}
