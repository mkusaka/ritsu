use std::collections::BTreeMap;
use vstd::std_specs::btree::*;
include!("../../src/future/registry_steps.rs");
macro_rules! checked_registry {
    (fn take_parent<W>($slot:ident:&mut Option<W>)->Option<W> $take:block
     fn registry_next($n:ident:&mut u64)->Option<u64> $next:block
     fn registry_put<E>($a:ident:&mut BTreeMap<u64,E>,$k:ident:u64,$e:ident:E) $put:block
     fn registry_live<E>($b:ident:&BTreeMap<u64,E>,$l:ident:u64)->bool $live:block
     fn registry_pull<E>($c:ident:&mut BTreeMap<u64,E>,$m:ident:u64)->Option<E> $pull:block) => {
        verus! {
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
