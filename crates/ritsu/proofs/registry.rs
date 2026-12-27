// Atomicity follows from the reactor table mutex. The lock and system
// calls are trusted. Token allocation never reuses a retired identity.
include!("readiness.rs");
use vstd::std_specs::hash::{hash_map_wf,hash_set_wf};
use std::collections::{HashMap,HashSet};
macro_rules! checked_registry {
    (fn publish<W>($a:ident:$ty:ty,$k:ident:u64,$v:ident:W) $insert:block
     fn detach<W>($b:ident:$ty2:ty,$j:ident:u64) $remove:block
     fn lookup<W>($c:ident:$ty3:ty,$h:ident:u64)->Option<&W> $get:block
     #[cfg(target_os="macos")] fn reserve_fd($d:ident:$ty4:ty,$f:ident:i32)->bool $take:block
     #[cfg(target_os="macos")] fn release_fd($e:ident:$ty5:ty,$g:ident:i32) $give:block
     #[cfg(target_os="macos")] fn retire_filter<W>($m:ident:$mty:ty,$s:ident:$sty:ty,
        $t:ident:u64,$r:ident:i32,$del:ident:$fnty:ty) $retire:block) => {
        verus! {
            broadcast use vstd::std_specs::hash::group_hash_axioms;
            fn publish<W>($a:$ty,$k:u64,$v:W)
                requires !old($a)@.contains_key($k), hash_map_wf(old($a)),
                ensures hash_map_wf(final($a)), final($a)@==old($a)@.insert($k,$v),
            $insert
            fn detach<W>($b:$ty2,$j:u64)
                requires hash_map_wf(old($b)),
                ensures hash_map_wf(final($b)), final($b)@==old($b)@.remove($j),
            $remove
            fn lookup<W>($c:$ty3,$h:u64)->(out:Option<&W>)
                requires hash_map_wf($c),
                ensures match out {
                    Some(p)=>$c@.contains_key($h) && *p==$c@[$h],
                    None=>!$c@.contains_key($h),
                },
            $get
            fn reserve_fd($d:$ty4,$f:i32)->(ok:bool)
                requires hash_set_wf(old($d)),
                ensures hash_set_wf(final($d)), ok==!old($d)@.contains($f),final($d)@==old($d)@.insert($f),
            $take
            fn release_fd($e:$ty5,$g:i32)
                requires hash_set_wf(old($e)),
                ensures hash_set_wf(final($e)), final($e)@==old($e)@.remove($g),
            $give
            fn retire_filter<W,F:Fn(&HashMap<u64,W>,&HashSet<i32>,u64,i32)>(
                $m:$mty,$s:$sty,$t:u64,$r:i32,$del:F)
                requires hash_map_wf(old($m)),hash_set_wf(old($s)),old($s)@.contains($r),
                    forall|map:&HashMap<u64,W>,set:&HashSet<i32>|
                        !map@.contains_key($t) && set@.contains($r) ==>
                            #[trigger] $del.requires((map,set,$t,$r)),
                ensures hash_map_wf(final($m)),hash_set_wf(final($s)),
                    final($m)@==old($m)@.remove($t), final($s)@==old($s)@.remove($r),
                    exists|map:&HashMap<u64,W>,set:&HashSet<i32>|
                        !map@.contains_key($t) && set@.contains($r) &&
                            #[trigger] $del.ensures((map,set,$t,$r),()),
            $retire
        }
    }
}
registry_steps!(checked_registry);

verus! {
// Project each live weak pointer onto the descriptor identity bound at
// registration. There can be reserved descriptors with no visible route
// while filters are installed, removed or the reactor has failed.
spec fn coherent(routes:Map<u64,i32>,fds:Set<i32>,high:u64)->bool {
    &&& forall|k:u64| #[trigger] routes.contains_key(k) ==> 0<k<=high && fds.contains(routes[k])
    &&& forall|i:u64,j:u64| routes.contains_key(i) && routes.contains_key(j)
        && #[trigger] routes[i]==#[trigger] routes[j] ==> i==j
}

fn install(live:&mut HashMap<u64,i32>,fds:&mut HashSet<i32>,high:&mut u64,raw:i32,success:bool)
    ->(out:Option<u64>)
    requires hash_map_wf(old(live)),hash_set_wf(old(fds)),coherent(old(live)@,old(fds)@,*old(high)),
    ensures hash_map_wf(final(live)),hash_set_wf(final(fds)),
        coherent(final(live)@,final(fds)@,*final(high)),
        *final(high)>=*old(high),
        out.is_some() ==> *final(high)==*old(high)+1,
        out.is_some() <==> (*old(high)<u64::MAX && !old(fds)@.contains(raw) && success),
        match out {
            Some(key)=> key>*old(high) && key==*final(high)
                && final(live)@==old(live)@.insert(key,raw)
                && final(fds)@==old(fds)@.insert(raw),
            None=>final(live)@==old(live)@ && final(fds)@==old(fds)@,
        },
{
    let Some(key)=next_token(*high) else {return None;};
    if !reserve_fd(fds,raw) {
        assert(fds@ =~= old(fds)@);
        return None;
    }
    *high=key;
    if !success {
        if !cfg!(leave_reserved_control) {
            retire_filter(live,fds,key,raw,|m:&HashMap<u64,i32>,s:&HashSet<i32>,id:u64,fd:i32|
                requires !m@.contains_key(id),s@.contains(fd),
                { });
        }
        assert(live@ =~= old(live)@);
        assert(fds@ =~= old(fds)@);
        return None;
    }
    assert(!live@.contains_key(key));
    publish(live,key,raw);
    assert forall|i:u64,j:u64| live@.contains_key(i) && live@.contains_key(j)
        && #[trigger] live@[i]==#[trigger] live@[j] implies i==j by {
        if i!=key {assert(old(fds)@.contains(old(live)@[i]));}
        if j!=key {assert(old(fds)@.contains(old(live)@[j]));}
    }
    Some(key)
}

fn replace(live:&mut HashMap<u64,i32>,fds:&mut HashSet<i32>,high:&mut u64,key:u64,raw:i32)
    requires hash_map_wf(old(live)),hash_set_wf(old(fds)),coherent(old(live)@,old(fds)@,*old(high)),
        old(live)@.contains_key(key),old(live)@[key]==raw,*old(high)<u64::MAX,
    ensures hash_map_wf(final(live)),hash_set_wf(final(fds)),*final(high)==*old(high)+1,
        coherent(final(live)@,final(fds)@,*final(high)),final(fds)@==old(fds)@,
        !final(live)@.contains_key(key),final(live)@.contains_key(*final(high)),
        final(live)@[*final(high)]==raw,
        final(live)@==old(live)@.remove(key).insert(*final(high),raw),
{
    retire_filter(live,fds,key,raw,|m:&HashMap<u64,i32>,s:&HashSet<i32>,id:u64,fd:i32|
        requires !m@.contains_key(id),s@.contains(fd),
        { });
    assert forall|k:u64| #[trigger] live@.contains_key(k) implies 0<k<=*high && fds@.contains(live@[k]) by {
        assert(old(live)@[k]!=old(live)@[key]);
    }
    assert(coherent(live@,fds@,*high));
    let next=install(live,fds,high,raw,true).unwrap();
    assert(fds@ =~= old(fds)@);
    let stale=lookup(live,if cfg!(retarget_control) {next} else {key});
    assert(stale.is_none());
}
}

verus! {
// Keep the upgraded identity across retirement. The OS flag decoding
// and Weak::upgrade outcome are inputs. A descriptor is not a token.
#[derive(Copy,Clone)]
struct Delivery { token:u64, raw:i32, read:bool, write:bool }

fn prepare_event(live:&HashMap<u64,i32>,id:u64,upgrade:bool,r:bool,w:bool,end:bool)
    ->(out:Option<Delivery>)
    requires hash_map_wf(live),
    ensures out.is_some()==(upgrade && live@.contains_key(id)),
        out.is_some() ==> out.unwrap()==(Delivery{token:id,raw:live@[id],read:r||end,write:w||end}),
{
    match lookup(live,id) {
        Some(fd) if upgrade=>{
            let (read,write)=directions(r,w,end);
            Some(Delivery{token:id,raw:*fd,read,write})
        },
        _=>None,
    }
}

fn deliver(held:Option<Delivery>,recipient:u64)->(out:(bool,bool))
    ensures match held {
        Some(d) if d.token==recipient=>out==(d.read,d.write),
        _=>out==(false,false),
    },
{
    match held {
        Some(d) if d.token==recipient=>(d.read,d.write),
        _=>(false,false),
    }
}

fn delayed(live:&mut HashMap<u64,i32>,fds:&mut HashSet<i32>,high:&mut u64,
    key:u64,raw:i32,count:u64,upgrade:bool,r:bool,w:bool,end:bool)
    requires hash_map_wf(old(live)),hash_set_wf(old(fds)),coherent(old(live)@,old(fds)@,*old(high)),
        old(live)@.contains_key(key),old(live)@[key]==raw,0<count,*old(high)+count<=u64::MAX,
    ensures coherent(final(live)@,final(fds)@,*final(high)),*final(high)==*old(high)+count,
        final(fds)@==old(fds)@,!final(live)@.contains_key(key),
{
    let held=prepare_event(live,key,upgrade,r,w,end);
    let mut current=key;
    let mut i=0u64;
    while i<count
        invariant i<=count,*high==*old(high)+i,*old(high)+count<=u64::MAX,
            hash_map_wf(live),hash_set_wf(fds),coherent(live@,fds@,*high),fds@==old(fds)@,
            live@.contains_key(current),live@[current]==raw,key<=*old(high),
            i==0 ==> current==key,i>0 ==> !live@.contains_key(key),
            held.is_some()==upgrade,
            held.is_some() ==> held.unwrap()==(Delivery{token:key,raw,read:r||end,write:w||end}),
        decreases count-i,
    {
        replace(live,fds,high,current,raw);
        current=*high;
        assert(!live@.contains_key(key));
        let stale=prepare_event(live,key,true,r,w,end);
        assert(stale.is_none());
        let recipient=if cfg!(delayed_alias_control) {key} else {current};
        let wrong=deliver(held,recipient);
        assert(wrong==(false,false));
        i+=1;
    }
    let original=deliver(held,key);
    assert(original==(upgrade && (r||end),upgrade && (w||end)));
}
}
