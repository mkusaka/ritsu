// Hold an event across descriptor replacement, then race another refresh.
include!("registry.rs");

mod observers {
include!("inline_event.rs");
use super::{HashMap,HashSet,coherent,prepare_event,replace,deliver};
use vstd::std_specs::hash::{hash_map_wf,hash_set_wf};

verus! {
fn reuse<T>(routes:&mut HashMap<u64,i32>,fds:&mut HashSet<i32>,high:&mut u64,
    token:u64,fd:i32,upgrade:bool,early:bool,old_value:T,peer:T,offer:T)
    ->(out:(T,T,T,bool,bool))
    requires hash_map_wf(old(routes)),hash_set_wf(old(fds)),
        coherent(old(routes)@,old(fds)@,*old(high)),*old(high)<u64::MAX,
        old(routes)@.contains_key(token),old(routes)@[token]==fd,
    ensures out.0==old_value,out.1==peer,out.2==offer,out.3==upgrade,out.4==!early,
        !final(routes)@.contains_key(token),final(routes)@.contains_key(*final(high)),
        final(routes)@[*final(high)]==fd,final(fds)@==old(fds)@,
        coherent(final(routes)@,final(fds)@,*final(high)),
{
    let mut prior=None;
    let mut older=BTreeMap::<u128,Option<PPtr<T>>>::new();
    let mut serial=0u128;
    let (a,Tracked(pa))=PPtr::new(old_value);
    assert(fresh(members(prior,older@),serial));
    let old_key=subscribe_event(&mut prior,&mut older,&mut serial,Some(a));
    let held=prepare_event(routes,token,upgrade,true,false,false);
    replace(routes,fds,high,token,fd);
    let current=*high;
    assert(current!=token);

    let mut h=None;
    let mut t=BTreeMap::<u128,Option<PPtr<T>>>::new();
    let mut next=0u128;
    let (b,Tracked(pb))=PPtr::new(peer);
    assert(fresh(members(h,t@),next));
    let first=subscribe_event(&mut h,&mut t,&mut next,Some(b));
    assert(first==old_key);
    assert(fresh(members(h,t@),next));
    let mut second=subscribe_event(&mut h,&mut t,&mut next,None);
    let stale=prepare_event(routes,token,true,true,false,false);
    assert(stale.is_none());
    let target=if cfg!(alias_queue_control) {token} else {current};
    if deliver(held,target).0 {
        let _=detach_event(&mut h,&mut t);
    }
    assert(members(h,t@).contains_key(first));
    let old_wake=deliver(held,token).0;
    let previous=if old_wake {
        select_event(&mut prior,&mut older).unwrap().1
    } else {
        cancel_event(&mut prior,&mut older,old_key).unwrap()
    };
    let original=previous.unwrap().into_inner(Tracked(pa));
    let edge=prepare_event(routes,current,true,true,false,false);
    let fire=deliver(edge,current).0;
    assert(fire);
    let (c,Tracked(pc))=PPtr::new(offer);
    let (mut head,mut tail,result)=if early && fire {
        let (x,y)=detach_event(&mut h,&mut t);
        let result=refresh_event(&mut h,&mut t,&mut second,Some(c));
        (x,y,result)
    } else {
        let result=refresh_event(&mut h,&mut t,&mut second,Some(c));
        let (x,y)=detach_event(&mut h,&mut t);
        (x,y,result)
    };
    let parked=result.is_ok();
    let ghost before=members(head,tail@);
    assert(before.contains_key(first));
    let (id,stored)=select_event(&mut head,&mut tail).unwrap();
    assert(id<=first);
    assert(id==first);
    let survivor=stored.unwrap().into_inner(Tracked(pb));
    let lost=cancel_event(&mut h,&mut t,old_key);
    assert(lost.is_none());
    let (_,value)=select_event(&mut head,&mut tail).unwrap();
    let recovered=match result {
        Ok(empty)=>{assert(empty.is_none());value.unwrap()},
        Err(unused)=>{assert(value.is_none());unused.unwrap()},
    };
    (original,survivor,recovered.into_inner(Tracked(pc)),old_wake,parked)
}

// Each selection in the detached batch advances the lower bound.
fn drain_through<W>(head:&mut Head<W>,tail:&mut Tail<W>,ticket:u128)
    -> (out:Vec<(u128,W)>)
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@),
        members(*old(head),old(tail)@).contains_key(ticket),ticket<u128::MAX,
    ensures btree_map_wf(final(tail)),fifo(*final(head),final(tail)@),
        out@.len()>0,out@.last()==(ticket,members(*old(head),old(tail)@)[ticket]),
        forall|i:int| 0<=i<out@.len() ==> members(*old(head),old(tail)@).contains_key(out@[i].0) && members(*old(head),old(tail)@)[out@[i].0]==out@[i].1,
        forall|i:int,j:int| 0<=i<j<out@.len() ==> out@[i].0<out@[j].0,
        forall|k:u128| #[trigger] members(*old(head),old(tail)@).contains_key(k)
            && k<=ticket ==> out@.contains((k,members(*old(head),old(tail)@)[k])),
        forall|k:u128| #[trigger] members(*final(head),final(tail)@).contains_key(k)
            ==> members(*final(head),final(tail)@)[k]==members(*old(head),old(tail)@)[k],
        forall|k:u128| #[trigger] members(*final(head),final(tail)@).contains_key(k)
            <==> k>ticket && members(*old(head),old(tail)@).contains_key(k),
{
    let ghost initial=members(*head,tail@);
    let mut log=Vec::<(u128,W)>::new();
    let mut lower=0u128;
    loop
        invariant
            btree_map_wf(tail),fifo(*head,tail@),lower<=ticket,ticket<u128::MAX,
            initial==members(*old(head),old(tail)@),initial.contains_key(ticket),
            forall|k:u128| #[trigger] members(*head,tail@).contains_key(k)
                <==> k>=lower && initial.contains_key(k),
            forall|k:u128| #[trigger] members(*head,tail@).contains_key(k)
                ==> members(*head,tail@)[k]==initial[k],
            forall|k:u128| #[trigger] initial.contains_key(k) && k<lower
                ==> log@.contains((k,initial[k])),
            forall|i:int| 0<=i<log@.len() ==> log@[i].0<lower,
            forall|i:int| 0<=i<log@.len() ==> initial.contains_key(log@[i].0) && initial[log@[i].0]==log@[i].1,
            forall|i:int,j:int| 0<=i<j<log@.len() ==> log@[i].0<log@[j].0,
        decreases ticket-lower,
    {
        let ghost before=members(*head,tail@);
        assert(before.contains_key(ticket));
        let (id,w)=select_event(head,tail).unwrap();
        assert(id<=ticket);
        assert(id>=lower);
        assert forall|k:u128| #[trigger] members(*head,tail@).contains_key(k)
            <==> k>id && initial.contains_key(k) by {
            if before.contains_key(k) {assert(id<=k);}
        }
        assert(w==initial[id]);
        let ghost prev=log@;
        if !cfg!(drop_dispatch_control) || id==ticket {
            log.push((id,w));
        }
        assert forall|k:u128| #[trigger] initial.contains_key(k) && k<=id
            implies log@.contains((k,initial[k])) by {
            if k==id {
                assert(prev.len()<log@.len());
                assert(log@[prev.len() as int]==(id,w));
                assert(log@.contains((id,w)));
            } else {
                if k>=lower {assert(before.contains_key(k));}
                assert(k<lower);
                assert(prev.contains((k,initial[k])));
                let i=choose|i:int| 0<=i<prev.len() && prev[i]==(k,initial[k]);
                assert(log@[i]==(k,initial[k]));
            }
        }
        if id==ticket {return log;}
        lower=id+1;
    }
}
}
}
