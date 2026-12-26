// The free mask and FIFO publish the latest tag of every pooled slot.
// A successful claim must import the corresponding slot view.
include!("inline_transfer.rs");
include!("../proofs/support/slot_route.rs");
include!("../proofs/support/packed_transport.rs");
include!("../proofs/support/history_dense.rs");
include!("../proofs/support/inline_room.rs");
use vstd::bytes::spec_u64_from_le_bytes;
include!("../proofs/support/word_archive.rs");
verus! {
struct Inline<T> {
    mask:PAtomicWeakU8,
    fifo:PAtomicWeakU64,
    slots:Vec<Slot<T>>,
}
tracked struct State<T> {
    tracked mask:History<u8>,
    tracked fifo:History<u64>,
    tracked table:Table<T>,
    ghost bits:u8,
    ghost claims:Map<u8,ThreadView>,
    ghost bytes:[u8;8],
}
// A repeated close may append a redundant mask RMW while leaving
// every seat and permission unchanged. Only charge real table changes.
spec fn fully_sealed<T>(s:&State<T>)->bool { s.bits>=128 && s.bytes[7]>=8 }
spec fn cost<T>(s:&State<T>)->nat { debt(s.table.ledger.auth@) }
spec fn stationary<T>(a:&State<T>,b:&State<T>)->bool {
    a.table==b.table && a.bytes==b.bytes && a.bits==b.bits && a.fifo==b.fifo
}
spec fn progress<T>(a:&State<T>,b:&State<T>)->bool {
    &&& fully_sealed(a) ==> fully_sealed(b) && (stationary(a,b) || cost(b)<cost(a))
    &&& a.bytes[7]>=8 ==> b.bytes[7]>=8 && a.bytes[7]+a.fifo.last==b.bytes[7]+b.fifo.last
    &&& a.bits>=128 ==> b.bits>=128 && (b.mask==a.mask
        || (b.mask.last==a.mask.last+1 && prior(a.mask.p,b.mask.p,b.mask.last)))
}
spec fn shared<T>(t:&Table<T>,v:ThreadView,p:Phase)->bool {
    forall|i:u8|i<7 && #[trigger] t.ledger.auth@[i]==p ==> v.contains(t.seats[i].view)
}
spec fn coherent<T>(q:&Inline<T>,s:&State<T>)->bool {
    &&& complete(q.slots@,&s.table) && capacity(s)
    &&& archive(&s.fifo,s.bytes[7]>=8)
    &&& s.bits<128 ==> open_mask(&s.mask)
    &&& q.mask.loc()==s.mask.p.loc() && q.fifo.loc()==s.fifo.p.loc()
    &&& frontier(s.mask.p,s.mask.base,s.mask.last,s.bits)
    &&& frontier(s.fifo.p,s.fifo.base,s.fifo.last,spec_u64_from_le_bytes(s.bytes@))
    &&& packed::repr(s.bits&127,s.bytes,s.table.ledger.auth@)
    &&& shared(&s.table,msg(&s.mask),Phase::Free)
    &&& shared(&s.table,msg(&s.fifo),Phase::Published)
}

proof fn fresh<V>(tracked auth:AtomicPointsTo<V>,t:nat,v:ThreadView,x:V)->(tracked out:History<V>)
    requires auth.hist().is_singleton(t,(x,v)),
    ensures out.p==auth,out.base==t,out.last==t,frontier(out.p,t,t,x),msg(&out)==v,
{
    assert forall|k:nat| #[trigger] auth.hist().contains_timestamp(k)==(t<=k<=t) by {}
    History{p:auth,base:t,last:t}
}

fn create<T>()->(out:(Inline<T>,Tracked<State<T>>,Tracked<ViewSeen>))
    ensures coherent(&out.0,&out.1@),out.1@.bits==127,out.1@.bytes==[0u8,0,0,0,0,0,0,0],
        forall|i:u8|i<7 ==> #[trigger] out.1@.table.ledger.auth@[i]==Phase::Free,
{
    let (slots,Tracked(table),Tracked(seen))=new_board::<T>();
    let (mask,Tracked(m),Tracked(mv),Ghost(mt))=PAtomicWeakU8::new_incl(127,Tracked(seen));
    let (fifo,Tracked(f),Tracked(fv),Ghost(ft))=PAtomicWeakU64::new_incl(0,Tracked(mv));
    let tracked a=fresh(m,mt,mv@,127);
    let tracked b=fresh(f,ft,fv@,0);
    let tracked s=State{mask:a,fifo:b,table,claims:Map::empty(),bits:127,bytes:[0u8,0,0,0,0,0,0,0]};
    proof {
        assert(table.ledger.auth@.dom().contains(0));
        assert forall|i:u8|i<7 && #[trigger] table.ledger.auth@[i]==Phase::Free implies
            mv@.contains(table.seats[i].view) by {
            assert(attached(slots@,table.seats,i));
            ThreadView::contains_trans(mv@,seen@,table.seats[i].view);
        }
        let free=Map::<u8,Phase>::new(set![0u8,1,2,3,4,5,6],|_i:u8|Phase::Free);
        assert(table.ledger.auth@==free);
        packed::initial_board(table.ledger.auth@);
        assert(127u8&127u8==127u8) by(bit_vector);
        assert(shared(&table,msg(&a),Phase::Free));
        assert(shared(&table,msg(&b),Phase::Published));
        assert(packed::repr(s.bits&127,s.bytes,s.table.ledger.auth@));
        packed::shape(s.bits&127,s.bytes,s.table.ledger.auth@);
        assert(image(0,false));
        assert(archive(&s.fifo,false));
        assert(open_mask(&s.mask));
        assert forall|i:u8|i<7 && s.table.ledger.auth@[i]!=Phase::Published implies
            #[trigger] room(&s.fifo,Some(floor(&s,i))) by {
            packed::spare(s.bits&127,s.bytes,s.table.ledger.auth@,i);
            assert forall|k:nat|s.fifo.base<=k<=s.fifo.last implies
                (#[trigger] s.fifo.p.hist().get(k)).unwrap().0>>56!=7 by {
                assert(k==s.fifo.last);
            }
        }
    }
    (Inline{mask,fifo,slots},Tracked(s),Tracked(fv))
}
}
