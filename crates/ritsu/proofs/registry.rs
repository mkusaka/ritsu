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

// At the upgraded recipient, publish before waking. Inputs are decoded flags.
fn epoll_read(word:usize, input:bool, priority:bool, half:bool, output:bool, end:bool) {
    let (read, _) = directions(input || half || priority, output, end);
    let mut published = word;
    if read {
        published = report_read(word, half || end || priority);
    }
    assert(input || half || priority || end ==> read && published % 2 == 0);
    assert(half || priority || end ==> published == usize::MAX - 1);
    assert(!read ==> published == word);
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

verus! {
// SHARED is zero, SETTLED is one. Private addresses are above both.
// current() has already excluded failed queues. This cut rechecks
// placement inside Home::at, after any number of competing moves.
fn destination(place:usize,moved:bool,here:usize)->(out:Option<usize>)
    requires here!=1,moved ==> place!=0,
    ensures out.is_none()==(place==1 || place==here),
        out.is_some() ==> out.unwrap()==if here!=0 && !moved {here} else {1usize},
        out.is_some() ==> out.unwrap()!=0 &&
            (if out.unwrap()==1 {0usize} else {out.unwrap()})!=place,
{
    if place==1 || place==here {return None;}
    if here!=0 && !moved {Some(here)} else {Some(1)}
}

// Tokens are scoped to a reactor. The new key may equal the old one.
// A successful insertion uses the same Interest during the overlap.
fn transfer(src:&mut HashMap<u64,usize>,dst:&mut HashMap<u64,usize>,
    old_key:u64,fresh:u64,interest:usize,accepted:bool)
    requires hash_map_wf(old(src)),hash_map_wf(old(dst)),
        old(src)@.contains_key(old_key),old(src)@[old_key]==interest,
        !old(dst)@.contains_key(fresh),
    ensures hash_map_wf(final(src)),hash_map_wf(final(dst)),
        if accepted {
            final(src)@==old(src)@.remove(old_key) && final(dst)@==old(dst)@.insert(fresh,interest)
        } else {
            final(src)@==old(src)@ && final(dst)@==old(dst)@
        },
{
    if cfg!(move_gap_control) {detach(src,old_key);}
    if !accepted {return;}
    publish(dst,fresh,interest);
    let before=lookup(src,old_key);
    assert(before.is_some());
    let after=lookup(dst,fresh);
    assert(after.is_some());
    assert(*before.unwrap()==*after.unwrap());
    detach(src,old_key);
    let stale=lookup(src,old_key);
    let live=lookup(dst,fresh);
    assert(stale.is_none() && live.is_some() && *live.unwrap()==interest);
}

fn moves(start:usize,visits:&Vec<(usize,bool)>)->(out:(usize,u8))
    requires start!=1,
    ensures out.1<=2,out.1==2 ==> out.0==1,
{
    let mut place=start;
    let mut moved=false;
    let mut count=0u8;
    let mut i=0usize;
    while i<visits.len()
        invariant i<=visits.len(),moved==(count!=0),moved ==> place!=0,
            count<=2,count==2 ==> place==1,count==1 ==> place!=0,
        decreases visits.len()-i,
    {
        let (here,success)=visits[i];
        if here!=1 {
            if let Some(next)=destination(place,moved,here) {
                if success {
                    place=next;
                    moved=true;
                    count+=1;
                }
            }
        }
        i+=1;
    }
    (place,count)
}
}

macro_rules! registry_stop {
    ($admission:item $token:item
     fn publish_stop($s:ident:&AtomicBool) {$target:ident.store($value:expr,Ordering::Release);}
     fn stop_requested($r:ident:&AtomicBool)->bool {$read:ident.load(Ordering::Acquire)}) => {
        verus! {
            // SC projection. The interrupt is ordered after publication.
            // Event delivery and any causal synchronization from the kernel
            // are separate premises for a worker that observes the event.
            fn stop_history(trace:&[bool])->(seen:bool)
                ensures seen <==> exists|i:int|0<=i<trace.len() && #[trigger] trace@[i],
            {
                let (flag,Tracked(mut perm))=vstd::atomic::PAtomicBool::new(false);
                let mut i=0usize;
                while i<trace.len()
                    invariant i<=trace.len(),perm.id()==flag.id(),
                        perm.value()==(exists|j:int|0<=j<i && #[trigger] trace@[j]),
                    decreases trace.len()-i,
                {
                    if trace[i] {
                        let $s=&flag;
                        $target.store(Tracked(&mut perm),$value);
                        assert(perm.value());
                    }
                    proof {
                        if exists|j:int|0<=j<i+1 && #[trigger] trace@[j] {
                            let j=choose|j:int|0<=j<i+1 && #[trigger] trace@[j];
                            if j<i {assert(exists|k:int|0<=k<i && #[trigger] trace@[k]);}
                            else {assert(j==i);}
                        }
                    }
                    i+=1;
                }
                let $r=&flag;
                $read.load(Tracked(&perm))
            }
        }
    };
}
shutdown_steps!(registry_stop);
