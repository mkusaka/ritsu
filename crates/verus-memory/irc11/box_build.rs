// Bootstrap the two histories and all seven pointer permissions. Only
// disjointness across unlike permission types is a layout premise.
include!("box_destroy.rs");
verus! {
struct Queue<T> {
    mask:PAtomicWeakU8,
    fifo:PAtomicWeakU64,
    slots:Physical<T>,
}
tracked struct Fresh<T> {
    tracked mask:AtomicPointsTo<u8>,
    tracked fifo:AtomicPointsTo<u64>,
    tracked slots:Pointers<T>,
    ghost m:nat,
    ghost f:nat,
    ghost mv:ThreadView,
    ghost fv:ThreadView,
}
spec fn layout<T>(a:&Queue<T>)->Layout {
    Layout{mask:a.mask.loc(),fifo:a.fifo.loc(),
        slots:Map::new(set![0u8,1,2,3,4,5,6],|i:u8|a.slots.cells[i as int].id())}
}
spec fn separate<T>(a:&Queue<T>)->bool {
    &&& a.mask.loc()!=a.fifo.loc()
    &&& forall|i:int|0<=i<7 ==> (#[trigger] a.slots.cells[i].id())!=a.mask.loc()
        && a.slots.cells[i].id()!=a.fifo.loc()
}
spec fn made<T>(a:&Queue<T>,r:&Fresh<T>)->bool {
    &&& r.mask.loc()==a.mask.loc() && r.fifo.loc()==a.fifo.loc()
    &&& r.mask.hist().is_singleton(r.m,(127,r.mv)) && r.fifo.hist().is_singleton(r.f,(0,r.fv))
    &&& a.slots.cells.len()==7 && clear_prefix(a.slots.cells@,r.slots)
}
fn create<T>()->(out:(Queue<T>,Tracked<Fresh<T>>,Tracked<ViewSeen>))
    ensures made(&out.0,&out.1@),out.2@@.contains(out.1@.mv),out.2@@==out.1@.fv,
{
    let (mask,Tracked(m),Tracked(v),Ghost(mt))=PAtomicWeakU8::new(127);
    let (fifo,Tracked(f),Tracked(w),Ghost(ft))=PAtomicWeakU64::new_incl(0,Tracked(v));
    let (slots,Tracked(p))=pointers::<T>();
    let tracked r=Fresh{mask:m,fifo:f,slots:p,m:mt,f:ft,mv:v@,fv:w@};
    (Queue{mask,fifo,slots},Tracked(r),Tracked(w))
}

proof fn compare_prefix<T>(tracked p:&Pointers<T>,tracked unit:&mut PermissionPtr<T>,n:nat)
    requires n<=7,forall|i:u8|i<n ==> #[trigger] p.dom().contains(i),
    ensures *final(unit)==*old(unit),forall|i:u8|i<n ==> #[trigger] p[i].id()!=final(unit).id(),
    decreases n,
{
    if n>0 {
        compare_prefix(p,unit,(n-1) as nat);
        let k=(n-1) as u8;
        unit.is_exclusive(p.tracked_borrow(k));
    }
}

proof fn distinct_prefix<T>(tracked p:&mut Pointers<T>,n:nat)
    requires n<=7,forall|i:u8|i<n ==> #[trigger] old(p).dom().contains(i),
    ensures *final(p)==*old(p),
        forall|i:u8,j:u8|i<j<n ==> #[trigger] final(p)[i].id()!=#[trigger] final(p)[j].id(),
    decreases n,
{
    if n>0 {
        distinct_prefix(p,(n-1) as nat);
        let k=(n-1) as u8;
        let tracked mut unit=p.tracked_remove(k);
        compare_prefix(p,&mut unit,(n-1) as nat);
        p.tracked_insert(k,unit);
        assert(*p =~= *old(p));
    }
}

proof fn assemble<T>(a:&Queue<T>,tracked r:Fresh<T>)->(tracked out:(Machine<T>,Pointers<T>))
    requires made(a,&r),separate(a),
    ensures live(&out.0),capacity(&out.0),mirrors(&a.slots,out.1,&out.0.b),
        out.0.b.layout==layout(a),out.0.b.cells.dom().is_empty(),out.0.bits==127,
        out.0.word==[0u8,0,0,0,0,0,0,0],
{
    let tracked mut p=r.slots;
    assert forall|i:u8|i<7 implies #[trigger] p.dom().contains(i) by {
        assert(blank(a.slots.cells@,p,i));
    }
    distinct_prefix(&mut p,7);
    let l=layout(a);
    assert forall|i:u8,j:u8|i<j<7 implies #[trigger] l.slots[i]!=#[trigger] l.slots[j] by {
        assert(blank(a.slots.cells@,p,i));
        assert(blank(a.slots.cells@,p,j));
        assert(p[i].id()!=p[j].id());
    }
    let tracked s=initialize::<T>(l,r.mask,r.fifo,r.m,r.f,r.mv,r.fv);
    assert forall|i:u8| i<7 implies #[trigger] points(&a.slots,p,&s.b,i) by {
        assert(blank(a.slots.cells@,p,i));
        assert(!s.b.cells.dom().contains(i));
    }
    (s,p)
}
}
