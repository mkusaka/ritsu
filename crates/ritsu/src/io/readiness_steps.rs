// Shared by driver and proof.
macro_rules! readiness_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn next_token(previous: u64) -> Option<u64> {
                if previous == u64::MAX { None } else { Some(previous + 1) }
            }
            fn wait_if_registered<T>(listener: &mut Option<T>)->Option<T> {listener.take()}
            fn retry_interest<T,E>(listener:&mut Option<T>, failure:Option<E>) -> Result<Option<T>,E> {
                match failure {
                    Some(e) => Err(e),
                    None => Ok(wait_if_registered(listener)),
                }
            }
            fn retry_interrupted<E>(failure:Option<E>) -> Result<(),E> {
                match failure { Some(e) => Err(e), None => Ok(()) }
            }
            fn directions(read: bool, write: bool, end: bool) -> (bool, bool) {
                (read || end, write || end)
            }
        }
    }
}

#[allow(unused_macros)] // The control does not track report generations.
macro_rules! generation_steps {
    ($emit:ident) => {
        $emit! {
            #[allow(dead_code)] // Only the opt-in driver publishes reports.
            fn advance_report(word:usize)->usize {
                if word == usize::MAX { word } else { word + 1 }
            }
            fn unchanged(missed:Option<usize>, current:usize)->bool {
                match missed {
                    Some(seen) => seen != usize::MAX && seen == current,
                    None => false,
                }
            }
        }
    };
}

// Even: try. Odd: drained. The last even value permanently permits reads.
// kqueue does not use this step; the readiness proof checks it on both hosts.
#[cfg_attr(target_os = "macos", allow(unused_macros))]
macro_rules! drain_steps {
    ($emit:ident) => {
        $emit! {
            fn report_read(word:usize, stop:bool)->usize {
                if stop || word >= usize::MAX - 2 { usize::MAX - 1 }
                else if word % 2 == 0 { word + 2 } else { word + 1 }
            }
            fn drain_read(seen:usize, count:usize, asked:usize)->Option<usize> {
                if seen < usize::MAX - 1 && seen % 2 == 0 && count > 0 && count < asked && asked < 1_073_741_824 {
                    Some(seen + 1)
                } else { None }
            }
        }
    };
}

macro_rules! shutdown_steps {
    ($emit:ident) => {
        $emit! {
            fn may_stop(owners:usize,on_worker:bool,failed:bool)->bool{
                owners==2 && !on_worker && !failed
            }
            fn is_stop(token:u64)->bool{token==0}
            fn publish_stop(flag:&AtomicBool) {flag.store(true,Ordering::Release);}
            fn stop_requested(flag:&AtomicBool)->bool {flag.load(Ordering::Acquire)}
        }
    };
}

// Shared locked table operations. Kernel calls stay in each backend.
macro_rules! registry_steps {
    ($emit:ident) => {
        $emit! {
            fn publish<W>(live:&mut std::collections::HashMap<u64,W>,key:u64,interest:W) {
                live.insert(key,interest);
            }
            fn detach<W>(live:&mut std::collections::HashMap<u64,W>,key:u64) {
                live.remove(&key);
            }
            fn lookup<W>(live:&std::collections::HashMap<u64,W>,key:u64)->Option<&W> {
                live.get(&key)
            }
            #[cfg(target_os="macos")]
            fn reserve_fd(set:&mut std::collections::HashSet<i32>,fd:i32)->bool {
                set.insert(fd)
            }
            #[cfg(target_os="macos")]
            fn release_fd(set:&mut std::collections::HashSet<i32>,fd:i32) {
                set.remove(&fd);
            }
            #[cfg(target_os="macos")]
            fn retire_filter<W>(live:&mut std::collections::HashMap<u64,W>,
                fds:&mut std::collections::HashSet<i32>,token:u64,fd:i32,
                delete:impl Fn(&std::collections::HashMap<u64,W>,&std::collections::HashSet<i32>,u64,i32)) {
                detach(live,token);
                delete(live,fds,token,fd);
                release_fd(fds,fd);
            }
        }
    };
}
