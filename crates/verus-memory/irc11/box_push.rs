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

verus! {
enum AfterRefresh {
    Unchanged(Tracked<Lease>),
    Contended(u64,Tracked<Lease>),
    Published([u8;8]),
    Rollback(Tracked<Lease>),
}

// Equality of a read alone cannot publish. A changed image routes to
// the original send primitive or produces the exclusive rollback lease.
fn retry_push<T>(q:&Physical<T>,fifo:&PAtomicWeakU64,expected:u64,id:u8,local:bool,
    Tracked(p):Tracked<&Pointers<T>>,Tracked(s):Tracked<&mut Machine<T>>,
    Tracked(token):Tracked<Lease>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:(AfterRefresh,Ghost<retry::Attempt<u64>>))
    requires live(old(s)),capacity(old(s)),mirrors(q,*p,&old(s).b),fifo.loc()==old(s).b.layout.fifo,
        old(s).b.cells.dom().contains(id),held(&old(s).b.ledger,&token,id,Phase::Initialized),
        old(vs)@.contains(old(s).b.cells[id].last.end),
    ensures live(final(s)),capacity(final(s)),mirrors(q,*p,&final(s).b),
        final(s).mask==old(s).mask,final(s).b.cells==old(s).b.cells,
        final(s).bits==old(s).bits,final(s).b.layout==old(s).b.layout,
        out.1@.expected==expected,out.1@.points==old(s).fifo.p,out.1@.start==old(vs)@,
        out.1@.end.contains(old(s).b.cells[id].last.end),
        match out.0 {
            AfterRefresh::Unchanged(t)=>out.1@.actual==expected && *final(s)==*old(s) && t@==token,
            AfterRefresh::Contended(actual,t)=>retry::missed(out.1@) && actual!=out.1@.actual
                && *final(s)==*old(s) && t@==token,
            AfterRefresh::Published(after)=>retry::missed(out.1@)
                && out.1@.actual==spec_u64_from_le_bytes(old(s).word@) && final(s).word==after
                && ticket(id)(spec_u64_from_le_bytes(after@)) && final(s).b.ledger.auth@[id]==Phase::Published,
            AfterRefresh::Rollback(t)=>retry::missed(out.1@) && out.1@.end==final(vs)@
                && final(s).word==old(s).word && final(s).fifo==old(s).fifo && final(s).word[7]>=8
                && held(&final(s).b.ledger,&t@,id,Phase::Claimed) && final(s).b.edges[id]==Edge::Aborting
                && final(s).b.ledger.auth@[id]==Phase::Claimed,
        },
{
    let (image,read,result)=publication_loss::<T>(fifo,expected,id,Tracked(&mut *s),
        Tracked(token),Tracked(&mut *vs));
    proof {unchanged_cells(q,*p,&old(s).b,&s.b);}
    match result {
        Ok(t)=>{
            proof {t.borrow().agree(&s.b.ledger.auth);}
            (AfterRefresh::Rollback(t),read)
        },
        Err(t)=>match image {
            None=>(AfterRefresh::Unchanged(t),read),
            Some(before)=>{
                let attempt=send::<T>(fifo,before,id,local,Tracked(&mut *s),t,Tracked(vs));
                proof {unchanged_cells(q,*p,&old(s).b,&s.b);}
                match attempt {
                    Ok(after)=>(AfterRefresh::Published(after),read),
                    Err((winner,lease))=>(AfterRefresh::Contended(winner,lease),read),
                }
            },
        },
    }
}

fn finish_rollback<T>(q:&Physical<T>,mask:&PAtomicWeakU8,id:u8,Tracked(p):Tracked<&mut Pointers<T>>,
    Tracked(s):Tracked<&mut Machine<T>>,Tracked(token):Tracked<Lease>,Tracked(vs):Tracked<&mut ViewSeen>,
    Ghost(read):Ghost<retry::Attempt<u64>>,Ghost(take):Ghost<Rmw<*mut T>>)->(out:T)
    requires live(old(s)),capacity(old(s)),mirrors(q,*old(p),&old(s).b),
        mask.loc()==old(s).b.layout.mask,held(&old(s).b.ledger,&token,id,Phase::Claimed),
        old(s).b.edges[id]==Edge::Aborting,old(s).word[7]>=8,
        retry::missed(read),read.points.loc()==old(s).fifo.p.loc(),read.end.contains(old(s).b.cells[id].last.end),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),
        old(s).b.cells[id].last.after==take.before,old(vs)@.contains(take.end),take.start.contains(read.end),
    ensures live(final(s)),capacity(final(s)),mirrors(q,*final(p),&final(s).b),
        released_cell(*old(s),*final(s),id,take),final(s).fifo==old(s).fifo,final(s).word==old(s).word,
        final(s).bits==old(s).bits|(1u8<<id),*final(p)[id].value()==ptr_null_mut::<T>(),
        out==old(s).b.cells[id].value.unwrap().payload.body.value(),
{
    proof {ThreadView::contains_trans(take.start,read.end,s.b.cells[id].last.end);}
    reclaim::<T>(q,mask,id,Tracked(p),Tracked(s),Tracked(token),Tracked(vs),Ghost(take))
}
}
