// A panic is represented by Some(payload), cancellation by None.
// Payload contents can be Send without being Sync or comparable.
include!("../../verus-async/proofs/completion_queue.rs");
include!("shared/inline_steps.rs");

verus! {
struct Panics<P> {
    caught:bool,
    reported:Option<P>,
    later:Option<P>,
}
}

macro_rules! checked_panics {
    (fn record(&mut $s:ident, $v:ident: Payload) -> bool $record:block
     fn keeps_result(&mut $t:ident, $d:ident: Result<(), Payload>) -> bool $keep:block
     fn take_reason(&mut $u:ident) -> Option<Payload> $take:block
     fn outcome<T>(&mut $m:ident, $value:ident: Option<T>) -> Result<T, JoinError> $outcome:block) => {
        verus! {
            impl<P> Panics<P> {
                fn record(&mut $s,$v:P)->(prior:bool)
                    requires old($s).reported.is_none(),old($s).later.is_none(),
                    ensures prior==old($s).caught,final($s).caught,
                        final($s).reported==if prior {None}else{Some($v)},
                        final($s).later==if prior {Some($v)}else{None},
                $record

                fn keeps_result(&mut $t,$d:Result<(),P>)->(keep:bool)
                    requires old($t).reported.is_none(),old($t).later.is_none(),
                    ensures match $d {
                        Ok(())=>keep && *final($t)==*old($t),
                        Err(v)=>keep==old($t).caught && final($t).caught
                            && final($t).reported==if keep {None}else{Some(v)}
                            && final($t).later==if keep {Some(v)}else{None},
                    },
                $keep

                fn take_reason(&mut $u)->(out:Option<P>)
                    ensures out==old($u).reported,final($u).reported.is_none(),
                        final($u).caught==old($u).caught,final($u).later==old($u).later,
                $take

                // Abstract the private JoinError constructor by the
                // original payload inside its boxed mutex.
                fn reason(&mut self)->(out:Option<P>)
                    ensures out==old(self).reported,final(self).reported.is_none(),
                        final(self).caught==old(self).caught,final(self).later==old(self).later,
                {self.take_reason()}

                fn outcome<T>(&mut $m,$value:Option<T>)->(out:Result<T,Option<P>>)
                    requires $value.is_some() ==> old($m).reported.is_none(),
                    ensures final($m).reported.is_none(),final($m).caught==old($m).caught,
                        final($m).later==old($m).later,
                        out==match $value {Some(v)=>Ok(v),None=>Err(old($m).reported)},
                $outcome
            }
        }
    }
}
panic_steps!(checked_panics);



include!("../src/runtime/reply/exit_steps.rs");
verus! {
type ResultSlot<T,P>=Result<T,Option<P>>;
struct Sink<T,P> {
    returned:bool,
    result:Option<ResultSlot<T,P>>,
    rejected:Option<ResultSlot<T,P>>,
    extra:Option<P>,
}

impl<T,P> Sink<T,P> {
    fn publish(&mut self,value:ResultSlot<T,P>)
        requires old(self).returned,old(self).result.is_none(),
        ensures *final(self)==(Sink{result:Some(value),..*old(self)}),
    {self.result=Some(value);}

    fn dispose(&mut self,rejected:Option<ResultSlot<T,P>>,extra:Option<P>)
        requires old(self).result.is_some(),old(self).rejected.is_none(),old(self).extra.is_none(),
        ensures *final(self)==(Sink{rejected,extra,..*old(self)}),
    {self.rejected=rejected;self.extra=extra;}
}

spec fn selected<T,P>(o:Sink<T,P>,poll:Option<Result<Poll<T>,P>>,destruction:Result<(),P>)->bool {
    match poll {
        Some(Ok(Poll::Pending))=>!o.returned && o.result.is_none() && o.rejected.is_none() && o.extra.is_none(),
        Some(Err(first))=>o.returned && o.result==Some(Err(Some(first))) && o.rejected.is_none()
            && o.extra==destruction.err(),
        _=>{
            let original=match poll {Some(Ok(Poll::Ready(v)))=>Ok(v),_=>Err(None)};
            &&& o.returned && o.extra.is_none()
            &&& match destruction {
                Ok(())=>o.result==Some(original) && o.rejected.is_none(),
                Err(p)=>o.result==Some(Err(Some(p))) && o.rejected==Some(original),
            }
        },
    }
}

fn evaluate<T,P>(a:&mut Panics<P>,poll:Option<Result<Poll<T>,P>>)
    ->(out:Option<Result<Poll<T>,()>>)
    requires !old(a).caught,old(a).reported.is_none(),old(a).later.is_none(),
    ensures final(a).later.is_none(),match poll {
        Some(Err(p))=>out==Some(Err(())) && final(a).reported==Some(p) && final(a).caught,
        Some(Ok(r))=>out==Some(Ok(r)) && *final(a)==*old(a),
        None=>out.is_none() && *final(a)==*old(a),
    },
{
    match poll {
        Some(Err(p))=>{a.record(p);Some(Err(()))},
        Some(Ok(r))=>Some(Ok(r)),
        None=>None,
    }
}

// The inline worker runs the same exit macro, including both reason
// extractions and the early return which retains the reservation.
fn inline<T,P>(credit:&mut Option<()>,poll:Option<Result<Poll<T>,P>>,destruction:Result<(),P>,
    sink:&mut Sink<T,P>)->(out:Poll<()>)
    requires old(credit).is_some(),!old(sink).returned,old(sink).result.is_none(),
        old(sink).rejected.is_none(),old(sink).extra.is_none(),
        poll==Some(Ok(Poll::Pending)) ==> destruction.is_ok(),
    ensures selected(*final(sink),poll,destruction),
        final(credit).is_none()==final(sink).returned,
        out==if final(sink).returned {Poll::Ready(())}else{Poll::Pending},
{
    let mut a=Panics{caught:false,reported:None,later:None};
    let input=evaluate(&mut a,poll);
    exit_steps!(credit,input,a.take_reason(),
        destroy:a.keeps_result(destruction),
        unlock:(),
        release:|_credit|{sink.returned=true;},
        resolve:|value|sink.publish(value),
        discard:|rejected|sink.dispose(rejected,a.later),
    )
}

// A separate task has already returned Pending to its executor before
// entering settle. Cancellation before the first poll has no outcome.
fn separate<T,P>(poll:Option<Result<Poll<T>,P>>,destruction:Result<(),P>)->(out:Sink<T,P>)
    requires poll!=Some(Ok(Poll::Pending)),
    ensures selected(out,poll,destruction),
{
    let mut a=Panics{caught:false,reported:None,later:None};
    let value=match evaluate(&mut a,poll) {
        Some(Ok(Poll::Ready(v)))=>Some(v),
        _=>None,
    };
    let outcome=a.outcome(value);
    let clean=a.keeps_result(destruction);
    let (result,rejected)=after_cleanup(outcome,Err(a.take_reason()),clean);
    Sink{returned:true,result:Some(result),rejected,extra:a.later}
}
}

verus! {
enum Destination { Worker, Handle, Caller }

// The same reply lock serializes publication with observation and
// abandonment. A late abort may disarm the worker but cannot intercept
// the result of a poll already in progress.
fn route<R>(v:R,early:bool,late:bool,abort:bool)->(out:(R,Destination))
    ensures out.0==v,out.1==if early {Destination::Worker}
        else if late {Destination::Handle}else{Destination::Caller},
{
    let mut worker=Some(Some(1u8));
    let mut reply=Slot::<R,u8>::Waiting(Some(2));
    if abort {disarm(&mut worker);}
    if early {withdraw_pair(&mut worker,&mut reply);}
    let (_,published)=resolve_pair(&mut worker,&mut reply,v);
    if early {return (published.unwrap_err(),Destination::Worker);}
    assert(published==Ok::<Option<u8>,R>(Some(2)));
    let (previous,who)=if late {
        let (_,old)=withdraw_pair(&mut worker,&mut reply);
        (old,Destination::Handle)
    } else {
        let (old,_)=observe(&mut reply,None);
        (old,Destination::Caller)
    };
    let Slot::Finished(value)=previous else {assert(false);unreachable!()};
    assert(reply==Slot::<R,u8>::Taken);
    (value,who)
}

fn terminal<T,P>(embedded:bool,poll:Option<Result<Poll<T>,P>>,destruction:Result<(),P>)
    ->(out:Sink<T,P>)
    requires poll!=Some(Ok(Poll::Pending)),
    ensures selected(out,poll,destruction),
{
    if embedded {
        let mut sink=Sink{returned:false,result:None,rejected:None,extra:None};
        let mut lease=Some(());
        let _ = inline(&mut lease,poll,destruction,&mut sink);
        assert(lease.is_none());
        sink
    } else {separate(poll,destruction)}
}

fn double_failure<P>(first:P,second:P,embedded:bool,early:bool,late:bool,abort:bool)
    ->(out:(P,P,Destination))
    ensures out.0==first,out.1==second,
        out.2==if early {Destination::Worker}else if late {Destination::Handle}else{Destination::Caller},
{
    let (p,primary)=PPtr::new(first);
    let (q,secondary)=PPtr::new(second);
    let sink=terminal::<(),_>(embedded,Some(Err(p)),Err(q));
    let (reply,destination)=route(sink.result.unwrap(),early,late,abort);
    let value=reply.err().unwrap().unwrap().into_inner(primary);
    let retired=sink.extra.unwrap().into_inner(secondary);
    (value,retired,destination)
}

fn displaced_output<T,P>(v:T,panic:P,embedded:bool,early:bool,late:bool)
    ->(out:(P,T,Destination))
    ensures out.0==panic,out.1==v,
        out.2==if early {Destination::Worker}else if late {Destination::Handle}else{Destination::Caller},
{
    let (p,owner)=PPtr::new(panic);
    let (q,output)=PPtr::new(v);
    let sink=terminal(embedded,Some(Ok(Poll::Ready(q))),Err(p));
    let (reply,destination)=route(sink.result.unwrap(),early,late,false);
    let value=reply.err().unwrap().unwrap().into_inner(owner);
    let rejected=sink.rejected.unwrap().ok().unwrap().into_inner(output);
    (value,rejected,destination)
}
}

verus! {
fn cancellation<P>(failure:Option<P>,embedded:bool,early:bool,late:bool)
    ->(out:(Option<P>,Destination))
    ensures out.0==failure,
        out.1==if early {Destination::Worker}else if late {Destination::Handle}else{Destination::Caller},
{
    match failure {
        Some(v)=>{
            let (p,owner)=PPtr::new(v);
            let sink=terminal::<(),_>(embedded,None,Err(p));
            assert(sink.rejected==Some(Err(None)) && sink.extra.is_none());
            let (reply,destination)=route(sink.result.unwrap(),early,late,true);
            (Some(reply.unwrap_err().unwrap().into_inner(owner)),destination)
        },
        None=>{
            let sink=terminal::<(),P>(embedded,None,Ok(()));
            let (reply,destination)=route(sink.result.unwrap(),early,late,true);
            (reply.unwrap_err(),destination)
        },
    }
}
}

macro_rules! checked_collection {
    (fn take_collected<T>($a:ident:&mut Vec<T>)->Vec<T> $take:block
     fn retire_collected<T>($items:ident:Vec<T>,$dispose:ident:impl Fn(T)) {
         for $v:ident in $iter:ident {
             $call:expr;
         }
     }) => {
        verus! {
            fn take_collected<T>($a:&mut Vec<T>)->(out:Vec<T>)
                ensures out@==old($a)@,final($a)@.len()==0,
            $take

            fn retire_collected<T,D:Fn(T)>($items:Vec<T>,$dispose:D)->(out:Ghost<Seq<T>>)
                requires forall|v:T| #[trigger] $dispose.requires((v,)),
                ensures out@==$items@,
                    forall|i:int| #![trigger out@[i]] 0<=i<out@.len() ==> $dispose.ensures((out@[i],),()),
            {
                let ghost mut log=Seq::<T>::empty();
                for $v in it: $iter
                    invariant
                        it.seq()==$items@,log.len()==it.index(),
                        forall|v:T| #[trigger] $dispose.requires((v,)),
                        forall|i:int| #![trigger log[i]] 0<=i<log.len() ==>
                            log[i]==$items@[i] && $dispose.ensures((log[i],),()),
                {
                    $call;
                    proof {
                        let old=log;
                        log=log.push($v);
                        assert forall|i:int| #![trigger log[i]] 0<=i<log.len() implies
                            log[i]==$items@[i] && $dispose.ensures((log[i],),()) by {
                            if i<old.len() {assert(old[i]==log[i]);}
                        }
                    }
                }
                assert(log =~= $items@);
                Ghost(log)
            }
        }
    }
}
collection_steps!(checked_collection);

verus! {
// Drop runs in either case, even after the successful handoff.
// Each completed result goes to exactly one of caller and disposal.
fn leave_group<T,D:Fn(T)>(mut items:Vec<T>,complete:bool,dispose:D)
    ->(out:(Option<Vec<T>>,Ghost<Seq<T>>))
    requires forall|v:T| #[trigger] dispose.requires((v,)),
    ensures if complete {out.0.is_some() && out.0.unwrap()@==items@ && out.1@.len()==0}
        else {out.0.is_none() && out.1@==items@},
        forall|i:int| #![trigger out.1@[i]] 0<=i<out.1@.len() ==> dispose.ensures((out.1@[i],),()),
{
    let result=if complete {Some(take_collected(&mut items))}else{None};
    let log=retire_collected(take_collected(&mut items),dispose);
    (result,log)
}
}

// Members store the same selected result that direct joins observe.
// A depleted budget can postpone either probe. Later wake keys cannot
// change the identity of the member which owns the panic payload.
verus! {
fn set_failure<P,K:Copy>(first:P,second:P,embedded:bool,early:bool,
    queue:VecDeque<K>,key:K,before:Vec<Option<K>>,after:Vec<Option<K>>,quota:u32,left:u32)
    ->(out:(K,P,P))
    requires quota>0,left<=quota,
    ensures out==(key,first,second),
{
    let (p,owner)=PPtr::new(first);
    let (q,rejected)=PPtr::new(second);
    let sink=terminal::<(),_>(embedded,Some(Err(p)),Err(q));
    let (id,result)=completed_member(queue,key,sink.result.unwrap(),early,before,after,quota,left);
    (id,result.unwrap_err().unwrap().into_inner(owner),sink.extra.unwrap().into_inner(rejected))
}

struct Child<T,P> {
    poll:Option<Result<Poll<T>,P>>,
    cleanup:Result<(),P>,
    embedded:bool,
    before_cancel:bool,
}
spec fn child_outcome<T,P>(c:Child<T,P>)->ResultSlot<T,P> {
    match c.poll {
        Some(Err(v))=>Err(Some(v)),
        _=>match c.cleanup {
            Err(v)=>Err(Some(v)),
            _=>match c.poll {Some(Ok(Poll::Ready(x)))=>Ok(x),_=>Err(None)},
        },
    }
}

// Stop after any finite number of completed children. If the wait
// is abandoned, each item of the completed prefix is disposed in order
// and the remaining child handles stay in the group for cancellation.
fn group_prefix<T,P,D:Fn(ResultSlot<T,P>)>(mut ids:VecDeque<u64>,mut jobs:VecDeque<Child<T,P>>,
    count:usize,dispose:D)->(out:(Option<Vec<ResultSlot<T,P>>>,Ghost<Seq<ResultSlot<T,P>>>,VecDeque<u64>))
    requires ids@.len()==jobs@.len(),count<=ids@.len(),
        forall|i:int| #![trigger jobs@[i]] 0<=i<jobs@.len() ==> jobs@[i].poll!=Some(Ok(Poll::Pending)),
        forall|v:ResultSlot<T,P>| #[trigger] dispose.requires((v,)),
    ensures out.2@==ids@.subrange(count as int,ids@.len() as int),
        if count==ids@.len() {
            &&& out.0.is_some() && out.0.unwrap()@.len()==count && out.1@.len()==0
            &&& forall|i:int| #![trigger out.0.unwrap()@[i]] 0<=i<count ==>
                out.0.unwrap()@[i]==child_outcome(jobs@[i])
        } else {
            &&& out.0.is_none() && out.1@.len()==count
            &&& forall|i:int| #![trigger out.1@[i]] 0<=i<count ==>
                out.1@[i]==child_outcome(jobs@[i]) && dispose.ensures((out.1@[i],),())
        },
{
    let ghost keys=ids@;
    let ghost all=jobs@;
    let mut ready=Vec::new();
    while ready.len()<count
        invariant
            keys.len()==all.len(),count<=all.len(),ready@.len()<=count,
            ids@==keys.subrange(ready@.len() as int,keys.len() as int),
            jobs@==all.subrange(ready@.len() as int,all.len() as int),
            forall|i:int| #![trigger all[i]] 0<=i<all.len() ==> all[i].poll!=Some(Ok(Poll::Pending)),
            forall|i:int| #![trigger ready@[i]] 0<=i<ready@.len() ==> ready@[i]==child_outcome(all[i]),
        decreases count-ready.len(),
    {
        let ghost prior=ready@;
        let job=take_ready(&mut jobs).unwrap();
        assert(job==all[prior.len() as int]);
        let sink=terminal(job.embedded,job.poll,job.cleanup);
        assert(sink.result==Some(child_outcome(job)));
        let (id,result)=resume_front(&mut ids,sink.result.unwrap(),job.before_cancel);
        assert(id==keys[prior.len() as int]);
        ready.push(result.unwrap());
        assert(ids@ =~= keys.subrange(ready@.len() as int,keys.len() as int));
        assert(jobs@ =~= all.subrange(ready@.len() as int,all.len() as int));
        assert forall|i:int| #![trigger ready@[i]] 0<=i<ready@.len() implies
            ready@[i]==child_outcome(all[i]) by {
            if i<prior.len() {assert(prior[i]==ready@[i]);}
        }
    }
    let (returned,retired)=leave_group(ready,ids.len()==0,dispose);
    (returned,retired,ids)
}
}

mod sparse {
    include!("../proofs/window.rs");
}

verus! {
// A position occurs only once in the sequence of successful child polls.
// Positions never reached (pending, failed or not yet admitted) are empty.
spec fn distinct_slots<T>(jobs:Seq<(usize,T)>, n:nat)->bool {
    &&& forall|i:int| 0<=i<jobs.len() ==> #[trigger] jobs[i].0<n
    &&& forall|i:int,j:int| 0<=i<j<jobs.len() ==> #[trigger] jobs[i].0!=#[trigger] jobs[j].0
}

spec fn filled<T>(slots:Seq<Option<T>>,jobs:Seq<(usize,T)>,done:int)->bool {
    &&& forall|i:int| 0<=i<done ==> #[trigger] slots[jobs[i].0 as int]==Some(jobs[i].1)
    &&& forall|k:int| 0<=k<slots.len() && (#[trigger] slots[k]).is_some() ==>
        exists|i:int| 0<=i<done && #[trigger] jobs[i].0==k
}

spec fn covered<T>(slots:Seq<Option<T>>,jobs:Seq<(usize,T)>)->bool {
    forall|k:u64| k<slots.len() ==> #[trigger] seen(jobs,k)
}

fn indexed<T,D:Fn(Option<T>)>(mut slots:Vec<Option<T>>, mut jobs:VecDeque<(usize,T)>,
    limit:usize,complete:bool,dispose:D)
    ->(out:(Option<Vec<Option<T>>>,Ghost<Seq<Option<T>>>))
    requires
        forall|v:Option<T>| #[trigger] dispose.requires((v,)),
        forall|i:int| 0<=i<slots@.len() ==> (#[trigger] slots@[i]).is_none(),
        slots@.len()<=u64::MAX,distinct_slots(jobs@,slots@.len()),limit<=jobs@.len(),
        complete ==> limit==jobs@.len() && covered(slots@,jobs@),
    ensures
        complete ==> out.0.is_some() && out.1@.len()==0 &&
            out.0.unwrap()@.len()==slots@.len() && filled(out.0.unwrap()@,jobs@,limit as int) &&
            forall|k:int| 0<=k<slots@.len() ==> #[trigger] out.0.unwrap()@[k].is_some(),
        !complete ==> out.0.is_none() && out.1@.len()==slots@.len() &&
            filled(out.1@,jobs@,limit as int),
        forall|i:int| #![trigger out.1@[i]] 0<=i<out.1@.len() ==> dispose.ensures((out.1@[i],),()),
{
    let ghost all=jobs@;
    let ghost n=slots@.len();
    let mut done=0usize;
    while done<limit
        invariant
            done<=limit<=all.len(),distinct_slots(all,n),slots@.len()==n,
            jobs@==all.subrange(done as int,all.len() as int),filled(slots@,all,done as int),
        decreases limit-done,
    {
        let ghost prior=slots@;
        let (k,v)=take_ready(&mut jobs).unwrap();
        assert((k,v)==all[done as int]);
        assert(prior[k as int].is_none()) by {
            assert forall|i:int| 0<=i<done implies #[trigger] all[i].0!=k by {}
        }
        sparse::complete(&mut slots,k,v);
        assert forall|i:int| 0<=i<done+1 implies #[trigger] slots@[all[i].0 as int]==Some(all[i].1) by {
            if i<done {assert(all[i].0!=k);}
        }
        assert forall|p:int| 0<=p<n && slots@[p].is_some() implies
            exists|i:int| 0<=i<done+1 && #[trigger] all[i].0==p by {
            if p==k {assert(all[done as int].0==p);}
            else {assert(prior[p].is_some());}
        }
        done+=1;
        assert(jobs@ =~= all.subrange(done as int,all.len() as int));
    }
    if complete {
        assert forall|k:int| 0<=k<n implies slots@[k].is_some() by {
            assert(seen(all,k as u64));
            let i=choose|i:int| 0<=i<all.len() && #[trigger] all[i].0==(k as u64);
            assert(slots@[all[i].0 as int]==Some(all[i].1));
        }
    }
    leave_group(slots,complete,dispose)
}
}

use std::collections::BTreeMap;
use vstd::std_specs::btree::*;
include!("../src/future/registry_steps.rs");
macro_rules! checked_registry {
    (fn registry_next($n:ident:&mut u64)->Option<u64> $next:block
     fn registry_put<E>($a:ident:&mut BTreeMap<u64,E>,$k:ident:u64,$e:ident:E) $put:block
     fn registry_live<E>($b:ident:&BTreeMap<u64,E>,$l:ident:u64)->bool $live:block
     fn registry_pull<E>($c:ident:&mut BTreeMap<u64,E>,$m:ident:u64)->Option<E> $pull:block) => {
        verus! {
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

verus! {
spec fn seen<T>(jobs:Seq<(usize,T)>,k:u64)->bool {
    exists|i:int| 0<=i<jobs.len() && #[trigger] jobs[i].0==k
}

spec fn admitted<E,T>(q:Map<u64,E>,n:u64,jobs:Seq<(usize,T)>)->bool {
    &&& n<=usize::MAX
    &&& distinct_slots(jobs,n as nat)
    &&& forall|k:u64| #[trigger] q.contains_key(k) == (k<n && !seen(jobs,k))
}

proof fn registry_start<E,T>()
    ensures admitted(Map::<u64,E>::empty(),0,Seq::<(usize,T)>::empty()),
{}

fn registry_admit<E,T>(q:&mut BTreeMap<u64,E>,n:&mut u64,e:E,Ghost(jobs):Ghost<Seq<(usize,T)>>)
    ->(out:u64)
    requires btree_map_wf(old(q)),admitted(old(q)@,*old(n),jobs),
        *old(n)<usize::MAX,*old(n)<u64::MAX,
    ensures btree_map_wf(final(q)),admitted(final(q)@,*final(n),jobs),
        out==*old(n),*final(n)==out+1,final(q)@==old(q)@.insert(out,e),
{
    let k=registry_next(n).unwrap();
    registry_put(q,k,e);
    assert(!seen(jobs,k));
    k
}
}

verus! {
// Poll outcomes are inputs. A stale queue entry never calls the poller.
// A pending poll returns the same child identity to the map. Its private
// future state is abstracted away.
fn registry_poll<E,T>(q:&mut BTreeMap<u64,E>,n:u64,k:u64,value:Option<T>,
    Ghost(jobs):Ghost<Seq<(usize,T)>>)->(out:Option<(usize,T)>)
    requires btree_map_wf(old(q)),admitted(old(q)@,n,jobs),
        value.is_some() ==> old(q)@.contains_key(k),
    ensures btree_map_wf(final(q)),
        match value {
            None=>out.is_none() && final(q)@==old(q)@,
            Some(t)=>out==Some((k as usize,t)) && k<n &&
                final(q)@==old(q)@.remove(k) &&
                admitted(final(q)@,n,jobs.push((k as usize,t))),
        },
{
    if !registry_live(q,k) {return None;}
    let entry=registry_pull(q,k).unwrap();
    match value {
        None=>{
            registry_put(q,k,entry);
            assert(q@ =~= old(q)@);
            None
        }
        Some(t)=>{
            let ghost more=jobs.push((k as usize,t));
            assert(!seen(jobs,k));
            assert forall|i:int| 0<=i<more.len() implies #[trigger] more[i].0<n by {
                if i<jobs.len() {assert(more[i]==jobs[i]);}
            }
            assert forall|i:int,j:int| 0<=i<j<more.len() implies
                #[trigger] more[i].0!=#[trigger] more[j].0 by {
                assert(more[i]==jobs[i]);
                if j<jobs.len() {assert(more[j]==jobs[j]);}
            }
            assert forall|id:u64| #[trigger] q@.contains_key(id) == (id<n && !seen(more,id)) by {
                assert(old(q)@.contains_key(id)==(id<n && !seen(jobs,id)));
                if id==k {assert(more[jobs.len() as int].0==id);}
                else if seen(jobs,id) {
                    let i=choose|i:int| 0<=i<jobs.len() && #[trigger] jobs[i].0==id;
                    assert(more[i].0==id);
                } else {
                    assert forall|i:int| 0<=i<more.len() implies #[trigger] more[i].0!=id by {
                        if i<jobs.len(){assert(more[i]==jobs[i]);}
                    }
                }
            }
            Some((k as usize,t))
        }
    }
}

fn registry_exit<E,T,D:Fn(Option<T>)>(q:&BTreeMap<u64,E>,n:u64,
    slots:Vec<Option<T>>,jobs:VecDeque<(usize,T)>,complete:bool,dispose:D)
    ->(out:(Option<Vec<Option<T>>>,Ghost<Seq<Option<T>>>))
    requires admitted(q@,n,jobs@),slots@.len()==n,
        complete ==> q@.dom().is_empty(),
        forall|v:Option<T>| #[trigger] dispose.requires((v,)),
        forall|i:int| 0<=i<slots@.len() ==> (#[trigger] slots@[i]).is_none(),
    ensures
        complete ==> out.0.is_some() && out.1@.len()==0 &&
            out.0.unwrap()@.len()==n && filled(out.0.unwrap()@,jobs@,jobs@.len() as int) &&
            forall|k:int| 0<=k<n ==> #[trigger] out.0.unwrap()@[k].is_some(),
        !complete ==> out.0.is_none() && out.1@.len()==n &&
            filled(out.1@,jobs@,jobs@.len() as int),
        forall|i:int| #![trigger out.1@[i]] 0<=i<out.1@.len() ==> dispose.ensures((out.1@[i],),()),
{
    let len=jobs.len();
    if complete {
        assert forall|k:u64| k<slots@.len() implies #[trigger] seen(jobs@,k) by {
            assert(!q@.contains_key(k));
        }
    }
    indexed(slots,jobs,len,complete,dispose)
}
}
