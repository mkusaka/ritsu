// The free mask and FIFO publish the latest tag of every pooled slot.
// A successful claim must import the corresponding slot view.
include!("inline_transfer.rs");
include!("../proofs/support/slot_route.rs");
include!("../proofs/support/packed_transport.rs");
include!("../proofs/support/history_dense.rs");
use vstd::bytes::spec_u64_from_le_bytes;
verus! {
struct Inline<T> {
    mask:PAtomicWeakU8,
    fifo:PAtomicWeakU64,
    slots:Vec<Slot<T>>,
}
tracked struct Word<V> {
    tracked auth:AtomicPointsTo<V>,
    ghost base:nat,
    ghost last:nat,
}
tracked struct State<T> {
    tracked mask:Word<u8>,
    tracked fifo:Word<u64>,
    tracked table:Table<T>,
    ghost bits:u8,
    ghost bytes:[u8;8],
}
spec fn message<V>(w:&Word<V>)->ThreadView {
    w.auth.hist().get(w.last).unwrap().1
}
spec fn shared<T>(t:&Table<T>,v:ThreadView,p:Phase)->bool {
    forall|i:u8|i<7 && #[trigger] t.ledger.auth@[i]==p ==> v.contains(t.seats[i].view)
}
spec fn coherent<T>(q:&Inline<T>,s:&State<T>)->bool {
    &&& complete(q.slots@,&s.table)
    &&& q.mask.loc()==s.mask.auth.loc() && q.fifo.loc()==s.fifo.auth.loc()
    &&& frontier(s.mask.auth,s.mask.base,s.mask.last,s.bits)
    &&& frontier(s.fifo.auth,s.fifo.base,s.fifo.last,spec_u64_from_le_bytes(s.bytes@))
    &&& packed::repr(s.bits&127,s.bytes,s.table.ledger.auth@)
    &&& shared(&s.table,message(&s.mask),Phase::Free)
    &&& shared(&s.table,message(&s.fifo),Phase::Published)
}

proof fn fresh<V>(tracked auth:AtomicPointsTo<V>,t:nat,v:ThreadView,x:V)->(tracked out:Word<V>)
    requires auth.hist().is_singleton(t,(x,v)),
    ensures out.auth==auth,out.base==t,out.last==t,frontier(out.auth,t,t,x),message(&out)==v,
{
    assert forall|k:nat| #[trigger] auth.hist().contains_timestamp(k)==(t<=k<=t) by {}
    Word{auth,base:t,last:t}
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
    let tracked s=State{mask:a,fifo:b,table,bits:127,bytes:[0u8,0,0,0,0,0,0,0]};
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
        assert(shared(&table,message(&a),Phase::Free));
        assert(shared(&table,message(&b),Phase::Published));
        assert(packed::repr(s.bits&127,s.bytes,s.table.ledger.auth@));
    }
    (Inline{mask,fifo,slots},Tracked(s),Tracked(fv))
}
}
