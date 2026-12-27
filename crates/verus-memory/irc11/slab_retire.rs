mod arena {
include!("../proofs/arena.rs");
include!("../src/group_steps.rs");
use super::{retire_once,Group,held,debit,Key,Node,Pool,Share,Groups,Allocation,owns,linked,live,ViewSeen,release,drain,Suffix,service,ThreadView};

verus! {
type Stored<T>=(*mut Allocation<Node<T>>,Tracked<Share<Node<T>>>);
// A final lease still owns its Node when the removed arena entry
// drops. Earlier groups may also be paused after their logical debit.
fn remove_and_drain<T>(slots:&mut [Cell<Stored<T>>],free:&mut Option<usize>,
    arena:usize,key:Key,p:*mut Allocation<Node<T>>,
    Tracked(s):Tracked<Pool<Node<T>>>,Tracked(g):Tracked<Groups>,
    Tracked(remover):Tracked<ViewSeen>,Tracked(rights):Tracked<Map<nat,Share<Node<T>>>>,
    Tracked(views):Tracked<Map<nat,ViewSeen>>,count:usize,
    Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>,Ghost(r):Ghost<Suffix>)
    ->(out:(T,Tracked<ViewSeen>))
    requires linked(p,&s),live(&s,&g),g.n==0,g.key==key,arena==key.0,
        state(old(slots)@,*old(free),chain,active),active.contains(key.1),
        old(slots)@[key.1 as int].generation==key.2,
        old(slots)@[key.1 as int].value.unwrap().0==p,
        owns(&s,&old(slots)@[key.1 as int].value.unwrap().1@),
        s.n==count+1,count>0 ==> service(r) && rights.dom()==(r.state)(0).live,
        views.dom()==rights.dom(),rights.dom().len()==count,
        forall|i:nat| #[trigger] rights.dom().contains(i) ==> owns(&s,&rights[i]),
        forall|v:ThreadView| #[trigger] g.seen.contains(v) ==> remover@.contains(v),
    ensures state(final(slots)@,*final(free),recycle(chain,key.1,key.2),active.remove(key.1)),
        expired(final(slots)@,recycle(chain,key.1,key.2),key.1,key.2),
        out.0==s.credit.resource().value().value.value,
        out.1@@.contains(remover@),
        forall|v:ThreadView| #[trigger] s.seen.contains(v) ==> out.1@@.contains(v),
        forall|v:ThreadView| #[trigger] g.seen.contains(v) ==> out.1@@.contains(v),
        forall|i:nat| #[trigger] views.dom().contains(i) ==> out.1@@.contains(views[i]@),
{
    assert(g.auth@.dom().is_empty());
    let (raw,entry)=retire(slots,key.1,free,Ghost(chain),Ghost(active)).unwrap();
    let tracked mut view=remover;
    if count==0 {
        assert(views.dom().is_empty());
        let value=release(raw,Tracked(s),entry,Tracked(&mut view),
            |n:Node<T>| -> (v:T) ensures v==n.value, {n.value}).unwrap();
        proof {
            assert forall|v:ThreadView| #[trigger] g.seen.contains(v) implies view@.contains(v) by {
                ThreadView::contains_trans(view@,remover@,v);
            }
        }
        return (value,Tracked(view));
    }
    let Tracked(rest)=release(raw,Tracked(s),entry,Tracked(&mut view),|_unused:Node<T>| ()).unwrap_err();
    let (v,Tracked(last))=drain(p,Tracked(rest),Tracked(rights),Tracked(views),count,Ghost(r),
        |node:Node<T>| -> (value:T) ensures value==node.value, {node.value});
    proof {
        assert(rest.seen.contains(remover@));
        assert(last@.contains(remover@));
        assert forall|u:ThreadView| #[trigger] s.seen.contains(u) implies last@.contains(u) by {
            assert(rest.seen.contains(u));
        }
        assert forall|u:ThreadView| #[trigger] g.seen.contains(u) implies last@.contains(u) by {
            ThreadView::contains_trans(last@,remover@,u);
        }
    }
    (v,Tracked(last))
}

// Lost CAS returns the full caller state. The elected claimant consumes
// the exact key, including the arena identity and generation.
type Claims<T>=Map<nat,Share<Node<T>>>;
type Views=Map<nat,ViewSeen>;
type Retry<T>=(Pool<Node<T>>,Groups,Group,Claims<T>,Views);

fn final_claim<T>(slots:&mut [Cell<Stored<T>>],free:&mut Option<usize>,
    arena:usize,key:Key,p:*mut Allocation<Node<T>>,seen:usize,
    Tracked(s):Tracked<Pool<Node<T>>>,Tracked(g):Tracked<Groups>,Tracked(group):Tracked<Group>,
    Tracked(rights):Tracked<Claims<T>>,Tracked(views):Tracked<Views>,
    count:usize,Ghost(me):Ghost<nat>,Ghost(chain):Ghost<Seq<usize>>,
    Ghost(active):Ghost<Set<usize>>,Ghost(r):Ghost<Suffix>)
    ->(out:Result<(T,Tracked<ViewSeen>),Tracked<Retry<T>>>)
    requires linked(p,&s),live(&s,&g),held(&g,&group),g.n==1,g.key==key,arena==key.0,seen>0,
        state(old(slots)@,*old(free),chain,active),active.contains(key.1),
        old(slots)@[key.1 as int].generation==key.2,
        old(slots)@[key.1 as int].value.unwrap().0==p,
        owns(&s,&old(slots)@[key.1 as int].value.unwrap().1@),
        count>0,s.n==count+1,service(r),rights.dom()==(r.state)(0).live,
        views.dom()==rights.dom(),rights.dom().len()==count,views.dom().contains(me),
        forall|i:nat| #[trigger] rights.dom().contains(i) ==> owns(&s,&rights[i]),
    ensures match out {
        Err(retry)=>final(slots)@==old(slots)@ && *final(free)==*old(free) &&
            retry@.0==s && retry@.1==g && retry@.2==group && retry@.3==rights &&
            retry@.4.dom()==views.dom() &&
            forall|i:nat| #[trigger] views.dom().contains(i) ==> retry@.4[i]@.contains(views[i]@),
        Ok(result)=>state(final(slots)@,*final(free),recycle(chain,key.1,key.2),active.remove(key.1)) &&
            expired(final(slots)@,recycle(chain,key.1,key.2),key.1,key.2) &&
            result.0==s.credit.resource().value().value.value &&
            (forall|v:ThreadView| #[trigger] g.seen.contains(v) ==> result.1@@.contains(v)) &&
            (forall|i:nat| #[trigger] views.dom().contains(i) ==> result.1@@.contains(views[i]@)),
    },
{
    let tracked mut groups=g;
    let tracked mut view=*views.tracked_borrow(me);
    let result=debit(p,Tracked(&s),Tracked(rights.tracked_borrow(me)),Tracked(&mut groups),
        Tracked(group),Tracked(&mut view),key,seen);
    let tracked mut updated=views;
    proof {updated.tracked_insert(me,view);}
    match result {
        Err(returned)=>{
            let Tracked(t)=returned;
            proof {
                assert(updated.dom() =~= views.dom());
                assert forall|i:nat| #[trigger] views.dom().contains(i) implies updated[i]@.contains(views[i]@) by {
                    ThreadView::contains_refl(views[i]@);
                }
            }
            Err(Tracked((s,groups,t,rights,updated)))
        },
        Ok(right)=>{
            assert(right==Some(key));
            proof {
                assert forall|u:ThreadView| #[trigger] groups.seen.contains(u) implies view@.contains(u) by {
                    if u!=views[me]@ {assert(g.seen.contains(u));}
                }
                assert(updated.dom() =~= views.dom());
            }
            let removed=group_remove!(@steps right,chosen,
                verus_exec_expr!(remove_and_drain(slots,free,arena,chosen,p,
                    Tracked(s),Tracked(groups),Tracked(view),Tracked(rights),Tracked(updated),
                    count,Ghost(chain),Ghost(active),Ghost(r))));
            let (v,Tracked(last))=removed.unwrap();
            proof {
                assert forall|u:ThreadView| #[trigger] g.seen.contains(u) implies last@.contains(u) by {
                    assert(groups.seen.contains(u));
                }
                assert forall|i:nat| #[trigger] views.dom().contains(i) implies last@.contains(views[i]@) by {
                    if i==me {assert(groups.seen.contains(views[i]@));}
                    else {assert(updated.dom().contains(i));}
                }
            }
            Ok((v,Tracked(last)))
        }
    }
}

// No logical lease remains. Earlier logical drop operations can still
// own physical shares. A miss keeps the retired admission receipt.
type Pending<T>=(Pool<Node<T>>,Groups,Group,ViewSeen,Claims<T>,Views);
fn unclaimed<T>(slots:&mut [Cell<Stored<T>>],free:&mut Option<usize>,retired:&mut bool,
    arena:usize,key:Key,p:*mut Allocation<Node<T>>,seen:usize,
    Tracked(s):Tracked<Pool<Node<T>>>,Tracked(g):Tracked<Groups>,Tracked(admission):Tracked<Group>,
    Tracked(caller):Tracked<ViewSeen>,Tracked(rights):Tracked<Claims<T>>,Tracked(views):Tracked<Views>,
    count:usize,Ghost(r):Ghost<Suffix>,Ghost(chain):Ghost<Seq<usize>>,Ghost(active):Ghost<Set<usize>>)
    ->(out:Result<(T,Tracked<ViewSeen>),Tracked<Pending<T>>>)
    requires !*old(retired),linked(p,&s),live(&s,&g),held(&g,&admission),admission.key()==0,
        g.n==1,s.n==count+1,g.key==key,arena==key.0,seen>0,
        count>0 ==> service(r) && rights.dom()==(r.state)(0).live,
        rights.dom().len()==count,rights.dom()==views.dom(),
        forall|i:nat| #[trigger] rights.dom().contains(i) ==> owns(&s,&rights[i]),
        state(old(slots)@,*old(free),chain,active),active.contains(key.1),
        old(slots)@[key.1 as int].generation==key.2,
        old(slots)@[key.1 as int].value.unwrap().0==p,
        owns(&s,&old(slots)@[key.1 as int].value.unwrap().1@),
    ensures *final(retired),match out {
        Err(retry)=>final(slots)@==old(slots)@ && *final(free)==*old(free) &&
            retry@.0==s && retry@.1==g && retry@.2==admission && retry@.3@.contains(caller@) &&
            retry@.4==rights && retry@.5==views,
        Ok(result)=>state(final(slots)@,*final(free),recycle(chain,key.1,key.2),active.remove(key.1)) &&
            expired(final(slots)@,recycle(chain,key.1,key.2),key.1,key.2) &&
            result.0==s.credit.resource().value().value.value &&
            result.1@@.contains(caller@) &&
            (forall|i:nat| #[trigger] views.dom().contains(i) ==> result.1@@.contains(views[i]@)) &&
            (forall|v:ThreadView| #[trigger] g.seen.contains(v) ==> result.1@@.contains(v)) &&
            (forall|v:ThreadView| #[trigger] s.seen.contains(v) ==> result.1@@.contains(v)),
    },
{
    let changed=retire_once(retired);
    assert(changed);
    let tracked mut groups=g;
    let tracked mut view=caller;
    let entry=slots[key.1].value.as_ref().unwrap();
    let result=debit(p,Tracked(&s),Tracked(entry.1.borrow()),Tracked(&mut groups),
        Tracked(admission),Tracked(&mut view),key,seen);
    match result {
        Err(token)=>{
            let Tracked(t)=token;
            Err(Tracked((s,groups,t,view,rights,views)))
        },
        Ok(right)=>{
            assert(groups.auth@.dom().is_empty());
            proof {
                assert forall|u:ThreadView| #[trigger] groups.seen.contains(u) implies view@.contains(u) by {
                    if u!=caller@ {assert(g.seen.contains(u));}
                }
            }
            let removed=group_remove!(@steps right,chosen,
                verus_exec_expr!(remove_and_drain(slots,free,arena,chosen,p,
                    Tracked(s),Tracked(groups),Tracked(view),Tracked(rights),Tracked(views),count,
                    Ghost(chain),Ghost(active),Ghost(r))));
            let (value,Tracked(last))=removed.unwrap();
            proof {
                assert(groups.seen.contains(caller@));
                assert forall|u:ThreadView| #[trigger] g.seen.contains(u) implies last@.contains(u) by {
                    assert(groups.seen.contains(u));
                }
            }
            Ok((value,Tracked(last)))
        }
    }
}
}
}
include!("slab_node.rs");
