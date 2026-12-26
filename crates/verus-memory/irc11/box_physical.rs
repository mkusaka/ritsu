// The pinned weak library lacks an executable AtomicPtr wrapper. Run
// exclusive PCell replacements on the seven-slot projection and check each
// supplied weak exchange agrees with the actual prior and next pointer.
include!("box_retry.rs");
use vstd::cell::pcell::PCell;
type PermissionPtr<T>=vstd::cell::pcell::PointsTo<*mut T>;
verus! {
struct Physical<T> {
    cells:Vec<PCell<*mut T>>,
}
type Pointers<T>=Map<u8,PermissionPtr<T>>;

spec fn current<T>(b:&Board<T>,id:u8)->*mut T {
    if b.cells.dom().contains(id) {b.cells[id].last.next} else {ptr_null_mut::<T>()}
}
spec fn points<T>(q:&Physical<T>,p:Pointers<T>,b:&Board<T>,id:u8)->bool {
    p.dom().contains(id) && p[id].id()==q.cells[id as int].id() && *p[id].value()==current(b,id)
}
spec fn mirrors<T>(q:&Physical<T>,p:Pointers<T>,b:&Board<T>)->bool {
    q.cells.len()==7 && forall|k:u8|k<7 ==> #[trigger] points(q,p,b,k)
}

fn pointers<T>(Tracked(s):Tracked<&Machine<T>>)->(out:(Physical<T>,Tracked<Pointers<T>>))
    requires live(s),s.b.cells.dom().is_empty(),
    ensures mirrors(&out.0,out.1@,&s.b),
{
    let mut cells=Vec::<PCell<*mut T>>::new();
    let tracked mut tokens=Map::<u8,PermissionPtr<T>>::tracked_empty();
    while cells.len()<7
        invariant cells.len()<=7,
            forall|i:u8| i<cells.len() ==> #[trigger] tokens.dom().contains(i)
                && tokens[i].id()==cells[i as int].id()
                && *tokens[i].value()==ptr_null_mut::<T>(),
        decreases 7-cells.len(),
    {
        let ghost prior=tokens;
        let ghost old_cells=cells@;
        let id=cells.len() as u8;
        let (cell,Tracked(p))=PCell::new(core::ptr::null_mut::<T>());
        cells.push(cell);
        proof {
            tokens.tracked_insert(id,p);
            assert forall|i:u8| i<cells.len() implies #[trigger] tokens.dom().contains(i)
                && tokens[i].id()==cells[i as int].id()
                && *tokens[i].value()==ptr_null_mut::<T>() by {
                if i!=id {
                    assert(i<old_cells.len());
                    assert(prior.dom().contains(i));
                    assert(tokens[i]==prior[i]);
                    assert(cells[i as int]==old_cells[i as int]);
                } else {
                    assert(tokens[id]==p);
                    assert(cells[id as int]==cell);
                }
            }
        }
    }
    let q=Physical{cells};
    assert forall|i:u8| i<7 implies #[trigger] points(&q,tokens,&s.b,i) by {
        assert(tokens.dom().contains(i));
        assert(!s.b.cells.dom().contains(i));
    }
    (q,Tracked(tokens))
}

proof fn mirror_step<T>(q:&Physical<T>,a:&Board<T>,b:&Board<T>,p:Pointers<T>,r:Pointers<T>,id:u8)
    requires mirrors(q,p,a),isolated(a,b,id),id<7,r==p.insert(id,r[id]),points(q,r,b,id),
    ensures mirrors(q,r,b),
{
    assert forall|k:u8|k<7 implies #[trigger] points(q,r,b,k) by {
        if k!=id {
            assert(stays(a,b,k));
            assert(points(q,p,a,k));
        }
    }
}

fn install_ptr<T>(q:&Physical<T>,id:u8,ptr:*mut T,Tracked(p):Tracked<&mut Pointers<T>>,
    Tracked(s):Tracked<&mut Machine<T>>,Tracked(r):Tracked<Reservation>,Tracked(raw):Tracked<RawBox<T>>,
    Ghost(put):Ghost<Rmw<*mut T>>,Ghost(base):Ghost<nat>,Ghost(initial):Ghost<ThreadView>,
    Ghost(initialized):Ghost<ThreadView>)->(out:(*mut T,Tracked<Lease>))
    requires live(old(s)),mirrors(q,*old(p),&old(s).b),reserved(&old(s).b,id,&r),
        put.after.loc()==old(s).b.layout.slots[id],valid(put),put.order==exchange(),
        put.start.contains(r.event.end),allocated(ptr,&raw),put.next==ptr,put.start.contains(initialized),
        if old(s).b.cells.dom().contains(id) {old(s).b.cells[id].last.after==put.before}
        else {put.before.hist().is_singleton(base,(ptr_null_mut::<T>(),initial))},
    ensures mirrors(q,*final(p),&final(s).b),follows(*old(s),*final(s),Some(id)),
        final(s).mask==old(s).mask,final(s).fifo==old(s).fifo,final(s).bits==old(s).bits,final(s).word==old(s).word,
        out.0==put.previous,out.0==ptr_null_mut::<T>(),held(&final(s).b.ledger,&out.1@,id,Phase::Initialized),
        final(s).b.cells[id].value.unwrap().payload==raw,
        final(s).b.cells.dom().contains(id),final(s).b.cells[id].last==put,
{
    assert(points(q,*p,&s.b,id));
    assert(aligned(&s.b.ledger,s.b.cells,s.b.layout,id));
    let tracked mut perm=p.tracked_remove(id);
    let grant=Tracked(&mut perm);
    let (previous,vacant)=box_install!(q.cells[id as usize].replace(grant,ptr));
    assert(vacant);
    let tracked token=place_slot(s,id,r,raw,put,base,initial,initialized);
    proof {
        p.tracked_insert(id,perm);
        assert(*p =~= old(p).insert(id,p[id]));
        mirror_step(q,&old(s).b,&s.b,*old(p),*p,id);
    }
    (previous,Tracked(token))
}
}

verus! {
fn remove_ptr<T>(q:&Physical<T>,id:u8,Tracked(p):Tracked<&mut Pointers<T>>,
    Tracked(s):Tracked<&mut Machine<T>>,Tracked(token):Tracked<Lease>,Ghost(take):Ghost<Rmw<*mut T>>)
    ->(out:(*mut T,Tracked<Detached<T>>))
    requires live(old(s)),mirrors(q,*old(p),&old(s).b),held(&old(s).b.ledger,&token,id,Phase::Claimed),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),
        old(s).b.cells[id].last.after==take.before,
        match old(s).b.edges[id] {
            Edge::Taking(c)=>take.start.contains(c.end),
            Edge::Aborting=>take.start.contains(old(s).b.cells[id].last.end),
            _=>false,
        },
    ensures mirrors(q,*final(p),&final(s).b),follows(*old(s),*final(s),Some(id)),
        final(s).mask==old(s).mask,final(s).fifo==old(s).fifo,final(s).bits==old(s).bits,final(s).word==old(s).word,
        out.0==take.previous,out.0.addr()!=0,detached(&final(s).b,id,&out.1@),out.1@.take==take,
        out.1@.payload==old(s).b.cells[id].value.unwrap().payload,*final(p)[id].value()==ptr_null_mut::<T>(),
{
    proof {token.agree(&s.b.ledger.auth);}
    assert(points(q,*p,&s.b,id));
    assert(aligned(&s.b.ledger,s.b.cells,s.b.layout,id));
    let tracked mut perm=p.tracked_remove(id);
    let previous=q.cells[id as usize].replace(Tracked(&mut perm),core::ptr::null_mut::<T>());
    let tracked d=detach_slot(s,id,token,take);
    proof {
        p.tracked_insert(id,perm);
        assert(*p =~= old(p).insert(id,p[id]));
        mirror_step(q,&old(s).b,&s.b,*old(p),*p,id);
    }
    (previous,Tracked(d))
}
}
