// A push may lose the admission CAS before storing anything or lose the
// FIFO CAS after placement. Only the latter case owns a private cell.
include!("box_reclaim.rs");
verus! {
struct Owned<T> {
    ptr:*mut T,
    perm:Tracked<RawBox<T>>,
}
spec fn owns_box<T>(b:&Owned<T>,v:T)->bool {
    allocated(b.ptr,&b.perm@) && b.perm@.body.value()==v
}

proof fn unchanged_cells<T>(q:&Physical<T>,p:Pointers<T>,a:&Board<T>,b:&Board<T>)
    requires mirrors(q,p,a),a.cells==b.cells,
    ensures mirrors(q,p,b),
{
    assert forall|k:u8|k<7 implies #[trigger] points(q,p,b,k) by {assert(points(q,p,a,k));}
}

fn stage<T>(value:T,mask:&PAtomicWeakU8,q:&Physical<T>,Tracked(p):Tracked<&Pointers<T>>,
    Tracked(s):Tracked<&mut Machine<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:(Owned<T>,Result<Option<(u8,Tracked<Reservation>)>,u8>))
    requires live(old(s)),capacity(old(s)),mirrors(q,*p,&old(s).b),mask.loc()==old(s).b.layout.mask,
    ensures owns_box(&out.0,value),live(final(s)),capacity(final(s)),mirrors(q,*p,&final(s).b),
        match out.1 {
            Ok(Some((id,t)))=>reserved(&final(s).b,id,&t@) && t@.event.end==final(vs)@,
            _=>*final(s)==*old(s),
        },
{
    let (ptr,perm)=pack(value);
    let (_,_,result)=admit::<T>(mask,Tracked(&mut *s),Tracked(vs));
    proof {unchanged_cells(q,*p,&old(s).b,&s.b);}
    (Owned{ptr,perm},result)
}

fn enqueue<T>(q:&Physical<T>,fifo:&PAtomicWeakU64,id:u8,local:bool,b:Owned<T>,
    Tracked(p):Tracked<&mut Pointers<T>>,Tracked(s):Tracked<&mut Machine<T>>,
    Tracked(r):Tracked<Reservation>,Tracked(vs):Tracked<&mut ViewSeen>,
    Ghost(put):Ghost<Rmw<*mut T>>,Ghost(base):Ghost<nat>,Ghost(initial):Ghost<ThreadView>,
    Ghost(initialized):Ghost<ThreadView>)
    ->(out:Result<[u8;8],(Option<u64>,Tracked<Lease>)>)
    requires live(old(s)),capacity(old(s)),mirrors(q,*old(p),&old(s).b),reserved(&old(s).b,id,&r),
        fifo.loc()==old(s).b.layout.fifo,old(vs)@.contains(put.end),
        put.after.loc()==old(s).b.layout.slots[id],valid(put),put.order==exchange(),
        put.start.contains(r.event.end),allocated(b.ptr,&b.perm@),put.next==b.ptr,put.start.contains(initialized),
        if old(s).b.cells.dom().contains(id) {old(s).b.cells[id].last.after==put.before}
        else {put.before.hist().is_singleton(base,(ptr_null_mut::<T>(),initial))},
    ensures live(final(s)),capacity(final(s)),mirrors(q,*final(p),&final(s).b),
        final(s).b.cells.dom().contains(id),final(s).b.cells[id].last==put,
        final(s).b.cells[id].value.unwrap().payload==b.perm@,
        closing(*old(s)) ==> out.is_err() && follows(*old(s),*final(s),Some(id)),
        match out {
            Ok(after)=>after==final(s).word && ticket(id)(spec_u64_from_le_bytes(after@))
                && final(s).b.ledger.auth@[id]==Phase::Published,
            Err((retry,t))=>held(&final(s).b.ledger,&t@,id,Phase::Initialized)
                && (retry.is_none() ==> final(s).word[7]>=8),
        },
{
    let (_,t)=install_ptr(q,id,b.ptr,Tracked(&mut *p),Tracked(&mut *s),Tracked(r),b.perm,
        Ghost(put),Ghost(base),Ghost(initial),Ghost(initialized));
    proof {t.borrow().agree(&s.b.ledger.auth);}
    let ghost placed=*s;
    let result=submit_once::<T>(fifo,id,local,Tracked(&mut *s),t,Tracked(vs));
    proof {
        unchanged_cells(q,*p,&placed.b,&s.b);
        if closing(*old(s)) {
            assert(closing(placed));
            assert(closing_action(placed.b.ledger.auth@,s.b.ledger.auth@,None));
            assert(placed.b.ledger.auth@[id]==Phase::Initialized);
            assert(result.is_err());
            assert(*s==placed);
        }
    }
    result
}
}
