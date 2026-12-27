// One logical group CAS through an independent physical node share.
include!("strong_create.rs");
include!("../src/slab_header.rs");
include!("../src/count_steps.rs");
include!("../src/group_steps.rs");
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};
macro_rules! header {
    ($read:ident,$claim:ident,$debit:ident,$node:item) => {
        verus! {
            const READ:Ordering=Ordering::$read;
            const CLAIM:Ordering=Ordering::$claim;
            const DEBIT:Ordering=Ordering::$debit;
            $node
        }
    };
}
slab_header!(header);
macro_rules! counts {
    (fn increment($m:ident:usize)->Option<usize> $inc:block
     fn decrement($n:ident:usize)->Option<usize> $dec:block
     fn release_right<T>($p:ident:usize,$k:ident:T)->Option<T> $body:block) => {
        verus! {
            fn increment($m:usize)->(out:Option<usize>)
                ensures out.is_some()==(0<$m<usize::MAX),out.is_some() ==> out.unwrap()==$m+1,
            $inc
            fn down($n:usize)->(out:Option<usize>)
                ensures out.is_some()==($n>0),out.is_some() ==> out.unwrap()+1==$n,
            $dec
            fn release_right<T>($p:usize,$k:T)->(out:Option<T>)
                ensures out==if $p==1 {Some($k)} else {None},
            $body
        }
    };
}
count_steps!(counts);

verus! {
type Key=(usize,usize,u64);
type Group=GhostPointsTo<nat,Key>;
tracked struct Groups {
    tracked auth:GhostMapAuth<nat,Key>,
    tracked count:AtomicPointsTo<usize>,
    ghost key:Key,
    ghost n:usize,
    ghost base:nat,
    ghost last:nat,
    ghost seen:Set<ThreadView>,
}

spec fn live<T>(s:&Pool<Node<T>>,g:&Groups)->bool {
    &&& g.count.loc()==s.credit.resource().value().value.count.loc()
    &&& dense(g.count,g.base,g.last,g.n)
    &&& g.auth@.dom().len()==g.n
    &&& forall|v:ThreadView|#[trigger] g.seen.contains(v) ==>
        g.count.hist().get(g.last).unwrap().1.contains(v)
}
spec fn held(g:&Groups,h:&Group)->bool {
    h.id()==g.auth.id() && h.value()==g.key
}

fn debit<T>(p:*mut Allocation<Node<T>>,Tracked(s):Tracked<&Pool<Node<T>>>,
    Tracked(owner):Tracked<&Share<Node<T>>>,Tracked(g):Tracked<&mut Groups>,
    Tracked(t):Tracked<Group>,Tracked(vs):Tracked<&mut ViewSeen>,key:Key,seen:usize)
    ->(out:Result<Option<Key>,Tracked<Group>>)
    requires linked(p,s),owns(s,owner),live(s,old(g)),held(old(g),&t),key==old(g).key,seen>0,
    ensures live(s,final(g)),final(vs)@.contains(old(vs)@),
        final(g).key==key,final(g).auth.id()==old(g).auth.id(),
        match out {
            Err(h)=>h@==t && *final(g)==*old(g),
            Ok(right)=>seen==old(g).n && final(g).n+1==old(g).n &&
                final(g).auth@==old(g).auth@.remove(t.key()) &&
                final(g).seen==old(g).seen.insert(old(vs)@) &&
                right==if final(g).n==0 {Some(key)} else {None} &&
                forall|v:ThreadView| #[trigger] old(g).seen.contains(v) ==> final(vs)@.contains(v),
        },
{
    proof {
        t.agree(&g.auth);
        assert(g.auth@.dom().contains(t.key()));
        assert(g.auth@.dom().len()>0);
        owner.agree(&s.credit);
    }
    let node=&ptr_ref(p as *const Allocation<Node<T>>,Tracked(owner.borrow())).value;
    let tracked rel=ReleaseViewSeen::new();
    let view=Tracked(&mut *vs);
    let fence=Tracked(rel);
    let permission=Tracked(&mut g.count);
    let attempted=group_update!(seen,down,next,node.count.compare_exchange(
        seen,next,DEBIT,READ,view,fence,permission));
    let (result,Tracked(acq),Ghost(op))=attempted.unwrap();
    if result.is_err() {return Err(Tracked(t));}
    proof {
        let c=Cut{before:old(g).count,after:g.count,start:old(vs)@,end:vs@,release:rel@,
            acquire:acq@,previous:seen,next:(seen-1) as usize,op};
        contiguous(c,g.base,g.last,g.n,release_order());
        imported(c);
        assert forall|v:ThreadView| #[trigger] g.seen.contains(v) implies vs@.contains(v) by {
            ThreadView::contains_trans(vs@,op.load_message_view,v);
        }
        assert forall|v:ThreadView| #[trigger] g.seen.insert(old(vs)@).contains(v)
            implies op.store_message_view.contains(v) by {
            ThreadView::contains_trans(op.store_message_view,vs@,v);
        }
        g.seen=g.seen.insert(old(vs)@);
        g.last=g.last+1;
        g.n=c.next;
        g.auth.delete_points_to(t);
        assert(g.auth@.dom() =~= old(g).auth@.dom().remove(t.key()));
    }
    Ok(release_right(result.unwrap(),key))
}
}

macro_rules! retirement {
    (fn retire_once($r:ident:&mut bool)->bool $body:block) => {
        verus! {
            fn retire_once($r:&mut bool)->(out:bool)
                ensures *final($r),out==!*old($r),
            $body
        }
    };
}
group_steps!(retirement);

verus! {
fn initial<T>(value:T,Ghost(key):Ghost<Key>)
    ->(out:(*mut Allocation<Node<T>>,Tracked<Pool<Node<T>>>,Tracked<Share<Node<T>>>,
        Tracked<Groups>,Tracked<Group>,Tracked<ViewSeen>,Tracked<ViewSeen>))
    requires size_of::<Allocation<Node<T>>>()>0,
    ensures linked(out.0,&out.1@),owns(&out.1@,&out.2@),out.1@.n==1,
        live(&out.1@,&out.3@),held(&out.3@,&out.4@),out.3@.key==key,out.4@.key()==0,
        out.1@.credit.resource().value().value.value==value,out.3@.n==1,
        out.3@.count.get_timestamp(out.5@@)==Some(out.3@.last),
        out.1@.count.get_timestamp(out.6@@)==Some(out.1@.last),
{
    let initialized=group_insert!(@steps initial,created=verus_exec_expr!({
        let (count,points,v,base)=AtomicUsize::new(initial);
        let allocated=create(Node{count,value});
        (allocated,points,v,base)
    }),retired,verus_exec_expr!({
        assert(!retired);
        created
    }));
    let ((p,pool,owner,w),Tracked(points),v,Ghost(base))=initialized;
    let tracked (mut auth,_)=GhostMapAuth::<nat,Key>::new(Map::empty());
    let tracked admission=auth.insert(0nat,key);
    proof {assert(auth@.dom() =~= set![0nat]);}
    let tracked g=Groups{auth,count:points,key,n:1,base,last:base,seen:Set::empty()};
    (p,pool,owner,Tracked(g),Tracked(admission),v,w)
}
}
