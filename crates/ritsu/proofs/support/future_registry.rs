use std::collections::BTreeMap;
use vstd::std_specs::btree::*;
include!("../../src/future/registry_steps.rs");
macro_rules! checked_registry {
    (fn register_parent<W>($parent:ident:&mut Option<W>,$waker:ident:W)->Option<W> $register:block
     fn pop_child<T>($queue:ident:&mut VecDeque<T>)->Option<T> $pop:block
     fn restore_child<T>($front:ident:&mut VecDeque<T>,$deferred:ident:T) $restore:block
     fn queue_child<T>($back:ident:&mut VecDeque<T>,$child:ident:T) $queue_child:block
     fn take_parent<W>($slot:ident:&mut Option<W>)->Option<W> $take:block
     fn registry_next($n:ident:&mut u64)->Option<u64> $next:block
     fn registry_put<E>($a:ident:&mut BTreeMap<u64,E>,$k:ident:u64,$e:ident:E) $put:block
     fn registry_live<E>($b:ident:&BTreeMap<u64,E>,$l:ident:u64)->bool $live:block
     fn registry_pull<E>($c:ident:&mut BTreeMap<u64,E>,$m:ident:u64)->Option<E> $pull:block) => {
        verus! {
            fn register_parent<W>($parent:&mut Option<W>,$waker:W)->(out:Option<W>)
                ensures out==*old($parent),*final($parent)==Some($waker),
            $register
            fn pop_child<T>($queue:&mut std::collections::VecDeque<T>)->(out:Option<T>)
                ensures if old($queue)@.len()>0 {
                    out==Some(old($queue)@[0]) && final($queue)@==old($queue)@.drop_first()
                } else {out.is_none() && final($queue)@==old($queue)@},
            $pop
            fn restore_child<T>($front:&mut std::collections::VecDeque<T>,$deferred:T)
                ensures final($front)@==seq![$deferred]+old($front)@,
            $restore
            fn queue_child<T>($back:&mut std::collections::VecDeque<T>,$child:T)
                ensures final($back)@==old($back)@.push($child),
            $queue_child
            fn take_parent<W>($slot:&mut Option<W>)->(out:Option<W>)
                ensures out==*old($slot),final($slot).is_none(),
            $take
            fn registry_next($n:&mut u64)->(out:Option<u64>)
                ensures if *old($n)<u64::MAX {
                        out==Some(*old($n)) && *final($n)==*old($n)+1
                    } else {out.is_none() && *final($n)==*old($n)},
            $next
            fn registry_put<E>($a:&mut BTreeMap<u64,E>,$k:u64,$e:E)
                requires btree_map_wf(old($a)),!old($a)@.contains_key($k),
                ensures btree_map_wf(final($a)),final($a)@==old($a)@.insert($k,$e),
            $put
            fn registry_live<E>($b:&BTreeMap<u64,E>,$l:u64)->(out:bool)
                requires btree_map_wf($b),
                ensures out==$b@.contains_key($l),
            $live
            fn registry_pull<E>($c:&mut BTreeMap<u64,E>,$m:u64)->(out:Option<E>)
                requires btree_map_wf(old($c)),
                ensures btree_map_wf(final($c)),final($c)@==old($c)@.remove($m),
                    out==if old($c)@.contains_key($m){Some(old($c)@[$m])}else{None},
            $pull
        }
    }
}
future_registry_steps!(checked_registry);
