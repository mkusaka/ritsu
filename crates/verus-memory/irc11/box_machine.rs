// One tracked snapshot holds both weak-atomic permissions and the
// complete cell ledger. Each cut must preserve both message invariants.
include!("box_take.rs");
include!("../proofs/support/box_room.rs");
verus! {
tracked struct History<V> {
    tracked p:AtomicPointsTo<V>,
    ghost base:nat,
    ghost last:nat,
}
tracked struct Machine<T> {
    tracked mask:History<u8>,
    tracked fifo:History<u64>,
    tracked b:Board<T>,
    ghost bits:u8,
    ghost word:[u8;8],
}
spec fn msg<V>(h:&History<V>)->ThreadView {h.p.hist().get(h.last).unwrap().1}
spec fn image(v:u64,sealed:bool)->bool {
    exists|b:[u8;8]| #[trigger] packed::snapshot(b) && spec_u64_from_le_bytes(b@)==v
        && (b[7]>=8 ==> sealed)
}
spec fn archive(h:&History<u64>,sealed:bool)->bool {
    forall|i:nat| h.base<=i<=h.last ==> image(#[trigger] h.p.hist().get(i).unwrap().0,sealed)
}

proof fn remember(a:&History<u64>,b:&History<u64>,before:[u8;8],after:[u8;8])
    requires archive(a,before[7]>=8),prior(a.p,b.p,b.last),b.last==a.last+1,b.base==a.base,
        before[7]>=8 ==> after[7]>=8,packed::snapshot(after),
        frontier(b.p,b.base,b.last,spec_u64_from_le_bytes(after@)),
    ensures archive(b,after[7]>=8),
{
    assert forall|i:nat| b.base<=i<=b.last implies image(#[trigger] b.p.hist().get(i).unwrap().0,after[7]>=8) by {
        if i<b.last {
            assert(b.p.hist().get(i)==a.p.hist().get(i));
            let v=a.p.hist().get(i).unwrap().0;
            assert(image(v,before[7]>=8));
            let x=choose|x:[u8;8]| #[trigger] packed::snapshot(x) && spec_u64_from_le_bytes(x@)==v
                && (x[7]>=8 ==> before[7]>=8);
            assert(packed::snapshot(x));
        } else {assert(packed::snapshot(after));}
    }
}

spec fn open_mask(h:&History<u8>)->bool {
    forall|i:nat| h.base<=i<=h.last ==> (#[trigger] h.p.hist().get(i)).unwrap().0<128
}
proof fn extend_open(a:&History<u8>,b:&History<u8>,v:u8)
    requires open_mask(a),prior(a.p,b.p,b.last),b.last==a.last+1,b.base==a.base,
        frontier(b.p,b.base,b.last,v),v<128,
    ensures open_mask(b),
{
    assert forall|i:nat| b.base<=i<=b.last implies (#[trigger] b.p.hist().get(i)).unwrap().0<128 by {
        if i<b.last {assert(b.p.hist().get(i)==a.p.hist().get(i));}
    }
}

spec fn live<T>(m:&Machine<T>)->bool {
    &&& ready(&m.b) && archive(&m.fifo,m.word[7]>=8)
    &&& m.mask.p.loc()==m.b.layout.mask && m.fifo.p.loc()==m.b.layout.fifo
    &&& m.bits<128 ==> open_mask(&m.mask)
    &&& frontier(m.mask.p,m.mask.base,m.mask.last,m.bits)
    &&& frontier(m.fifo.p,m.fifo.base,m.fifo.last,spec_u64_from_le_bytes(m.word@))
    &&& packed::repr(m.bits&127,m.word,m.b.ledger.auth@)
    &&& covered(&m.b,msg(&m.mask)) && available(&m.b,msg(&m.fifo))
}

// The cut contracts for reservation and publication require an open
// predecessor on success. A repeated mask seal changes no phases.
spec fn follows<T>(s:Machine<T>,t:Machine<T>,k:Option<u8>)->bool {
    &&& s.b.cells==t.b.cells || match k {Some(i)=>isolated(&s.b,&t.b,i),None=>false}
    &&& live(&t)
    &&& capacity(&s) ==> capacity(&t)
    &&& s.b.layout==t.b.layout
    &&& s.bits>=128 ==> t.bits>=128
    &&& s.word[7]>=8 ==> t.word[7]>=8
    &&& s.word[7]>=8 ==> t.fifo.last+t.word[7]==s.fifo.last+s.word[7]
    &&& (s.bits>=128 && s.word[7]>=8) ==> closing_action(s.b.ledger.auth@,t.b.ledger.auth@,k)
}

proof fn new_history<V>(tracked p:AtomicPointsTo<V>,base:nat,value:V,v:ThreadView)
    ->(tracked h:History<V>)
    requires p.hist().is_singleton(base,(value,v)),
    ensures h.base==base,h.last==base,h.p==p,frontier(h.p,h.base,h.last,value),
{
    assert forall|i:nat|#[trigger] p.hist().contains_timestamp(i)==(base<=i<=base) by {}
    History{p,base,last:base}
}

proof fn initialize<T>(layout:Layout,tracked mask:AtomicPointsTo<u8>,tracked fifo:AtomicPointsTo<u64>,
    m:nat,q:nat,mv:ThreadView,qv:ThreadView)->(tracked s:Machine<T>)
    requires ranked(layout),layout.mask==mask.loc(),layout.fifo==fifo.loc(),
        mask.hist().is_singleton(m,(127,mv)),fifo.hist().is_singleton(q,(0,qv)),
    ensures live(&s),capacity(&s),s.bits==127,s.word==[0u8,0,0,0,0,0,0,0],s.b.layout==layout,
        s.mask.p==mask,s.fifo.p==fifo,s.b.cells.dom().is_empty(),
{
    let tracked b=create_board::<T>(layout);
    packed::initial_board(b.ledger.auth@);
    let tracked free=new_history(mask,m,127,mv);
    let tracked ready=new_history(fifo,q,0,qv);
    assert forall|id:u8| #[trigger] b.cells.dom().contains(id) implies false by {}
    assert(covered(&b,msg(&free)));
    assert(available(&b,msg(&ready)));
    assert(127u8 & 127u8==127u8) by(bit_vector);
    let blank=[0u8,0,0,0,0,0,0,0];
    packed::shape(127,blank,b.ledger.auth@);
    assert(image(0,false));
    assert(archive(&ready,false));
    assert(open_mask(&free));
    let tracked s=Machine{mask:free,fifo:ready,b,bits:127,word:[0u8,0,0,0,0,0,0,0]};
    first_room(&s);
    assert forall|k:u8|k<7 && s.b.ledger.auth@[k]!=Phase::Published implies
        #[trigger] room(&s.fifo,since(&s,k)) by {assert(!s.b.cells.dom().contains(k));}
    s
}

proof fn preserve_public<T>(a:&Board<T>,b:&Board<T>,id:u8,v:ThreadView)
    requires isolated(a,b,id),available(a,v),id<7,b.ledger.auth@[id]!=Phase::Published,
    ensures available(b,v),
{
    assert forall|k:u8| k<7 && #[trigger] b.cells.dom().contains(k)
        && b.ledger.auth@[k]==Phase::Published implies v.contains(b.cells[k].last.end) by {
        assert(stays(a,b,k));
        assert(a.cells.dom().contains(k));
    }
}
proof fn preserve_free<T>(a:&Board<T>,b:&Board<T>,id:u8,v:ThreadView)
    requires isolated(a,b,id),covered(a,v),id<7,b.ledger.auth@[id]!=Phase::Free,
    ensures covered(b,v),
{
    assert forall|k:u8| k<7 && #[trigger] b.cells.dom().contains(k)
        && b.ledger.auth@[k]==Phase::Free implies v.contains(b.cells[k].last.end) by {
        assert(stays(a,b,k));
        assert(a.cells.dom().contains(k));
    }
}
}

verus! {
fn reserve_slot<T>(a:&PAtomicWeakU8,bits:u8,Tracked(s):Tracked<&mut Machine<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>)->(out:Result<(u8,Tracked<Reservation>),u8>)
    requires live(old(s)),a.loc()==old(s).b.layout.mask,0<bits<128,
    ensures follows(*old(s),*final(s),None),
        live(final(s)),final(s).b.layout==old(s).b.layout,final(s).fifo==old(s).fifo,
        final(s).word==old(s).word,match out {
            Ok((id,r))=>old(s).bits==bits && reserved(&final(s).b,id,&r@) && r@.event.end==final(vs)@
                && final(s).b.cells==old(s).b.cells && final(s).bits==packed::choice(bits).1,
            Err(actual)=>actual!=bits && *final(s)==*old(s),
        },
{
    let result=issue::<T>(a,bits,Ghost(s.word),Tracked(&mut s.b),Tracked(&mut s.mask.p),Tracked(vs),
        Ghost(s.mask.base),Ghost(s.mask.last),Ghost(s.bits));
    proof {
        if let Ok((id,_))=result {
            s.mask.last=s.mask.last+1;
            s.bits=packed::choice(bits).1;
            extend_open(&old(s).mask,&s.mask,s.bits);
            preserve_public(&old(s).b,&s.b,id,msg(&s.fifo));
            let low=s.bits; assert(low&127u8==low) by(bit_vector) requires low<128u8;
            assert(corresponds(&old(s).b,id));
            assert(corresponds(&s.b,id));
            assert(since(old(s),id)==since(s,id));
            if let Some(v)=since(s,id) {ThreadView::contains_refl(v);}
            preserve_room(old(s),s,id);
        }
    }
    result
}

proof fn place_slot<T>(tracked s:&mut Machine<T>,id:u8,tracked r:Reservation,tracked raw:RawBox<T>,
    put:Rmw<*mut T>,base:nat,initial:ThreadView,initialized:ThreadView)->(tracked t:Lease)
    requires live(old(s)),reserved(&old(s).b,id,&r),put.after.loc()==old(s).b.layout.slots[id],
        valid(put),put.order==exchange(),put.start.contains(r.event.end),
        allocated(put.next,&raw),put.start.contains(initialized),
        if old(s).b.cells.dom().contains(id) {old(s).b.cells[id].last.after==put.before}
        else {put.before.hist().is_singleton(base,(ptr_null_mut::<T>(),initial))},
    ensures follows(*old(s),*final(s),Some(id)),
        put.previous==ptr_null_mut::<T>(),
        isolated(&old(s).b,&final(s).b,id),
        live(final(s)),final(s).b.layout==old(s).b.layout,final(s).fifo==old(s).fifo,
        final(s).mask==old(s).mask,final(s).bits==old(s).bits,final(s).word==old(s).word,
        final(s).b.cells.dom().contains(id),final(s).b.cells[id].value.unwrap().payload==raw,
        held(&final(s).b.ledger,&t,id,Phase::Initialized),final(s).b.cells[id].last==put,
        closing_action(old(s).b.ledger.auth@,final(s).b.ledger.auth@,Some(id)),
{
    let tracked t=initialize_slot(&mut s.b,id,r,raw,put,base,initial,initialized,s.bits&127,s.word);
    t.agree(&s.b.ledger.auth);
    preserve_public(&old(s).b,&s.b,id,msg(&s.fifo));
    preserve_free(&old(s).b,&s.b,id,msg(&s.mask));
    assert(corresponds(&old(s).b,id));
    if old(s).b.cells.dom().contains(id) {
        ThreadView::contains_trans(put.start,r.event.end,old(s).b.cells[id].last.end);
        transfer_seen(put,old(s).b.cells[id].last.end);
    }
    preserve_room(old(s),s,id);
    t
}
}
