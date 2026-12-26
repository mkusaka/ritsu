// The same projected phase map supplies both SC index ownership and
// the iRC11 cell ledger. No independent grant bitmap is assumed.
include!("box_board.rs");
include!("../src/commit.rs");
use vstd::bytes::spec_u64_from_le_bytes;

mod packed {
include!("../proofs/index_owner.rs");
use super::{ticket,bit,lane_matches,Phase as Stage};
verus! {
spec fn encoded(b:[u8;8])->u64 {spec_u64_from_le_bytes(b@)}
}
include!("../proofs/support/slot_fields.rs");
include!("../proofs/support/free_mask.rs");
verus! {
spec fn stage(x:Stage)->Phase {
    match x {
        Stage::Free=>Phase::Free,
        Stage::Reserved=>Phase::Reserved,
        Stage::Initialized=>Phase::Initialized,
        Stage::Published=>Phase::Published,
        Stage::Claimed=>Phase::Claimed,
        Stage::Returned=>Phase::Returned,
    }
}
spec fn phases(s:Map<u8,Stage>)->Map<u8,Phase> {
    Map::new(s.dom(),|i:u8|stage(s[i]))
}
pub(super) closed spec fn repr(bits:u8,b:[u8;8],s:Map<u8,Stage>)->bool {
    live_word(bits,b,phases(s))
}
pub(super) proof fn lookup(bits:u8,b:[u8;8],s:Map<u8,Stage>,id:u8)
    requires repr(bits,b,s),id<7,
    ensures ticket(id)(spec_u64_from_le_bytes(b@))==(s[id]==Stage::Published),
        bit(id)(bits)==(s[id]==Stage::Free),
{
    route(bits,b,phases(s),id);
    assert(phases(s).dom().contains(id));
    assert(phases(s)[id]==stage(s[id]));
}

pub(super) proof fn position(bits:u8,b:[u8;8],s:Map<u8,Stage>,k:u64)->(id:u8)
    requires repr(bits,b,s), k<((spec_u64_from_le_bytes(b@)>>56u64)&7u64),
    ensures id<7,lane_matches(spec_u64_from_le_bytes(b@),k,id),
        forall|j:u64| #[trigger] lane_matches(spec_u64_from_le_bytes(b@),j,id) ==> j==k,
{
    let w=encoded(b);
    length_field(b);
    projection(b);
    ticket_lane(b,k);
    let id=ids(b)[k as int];
    assert(ids(b).contains(id));
    assert(ids(b).to_set().contains(id));
    assert(id<7);
    assert forall|j:u64| #[trigger] lane_matches(w,j,id) implies j==k by {
        ticket_lane(b,j);
        assert(ids(b)[j as int]==id);
        if j!=k {assert(ids(b)[j as int]!=ids(b)[k as int]);}
    }
    id
}

pub(super) proof fn initial_board(s:Map<u8,Stage>)
    requires s==Map::<u8,Stage>::new(set![0u8,1u8,2u8,3u8,4u8,5u8,6u8],|_i:u8|Stage::Free),
    ensures repr(127,[0u8,0,0,0,0,0,0,0],s),spec_u64_from_le_bytes([0u8,0,0,0,0,0,0,0]@)==0,
{
    partition_initial();
    let b=[0u8,0,0,0,0,0,0,0];
    assert(plain(b)==b);
    assert(phases(s) =~= Map::<u8,Phase>::new(set![0u8,1u8,2u8,3u8,4u8,5u8,6u8],|_i:u8|Phase::Free));
    word_roundtrip(0,b);
    spec_u64_to_le_bytes_to_open(0);
    assert forall|i:int| 0<=i<8 implies #[trigger] spec_u64_to_le_bytes(0)[i]==b[i] by {
        unpack(0,i as u64);
        let shift=(i*8) as u64;
        assert(((0u64>>shift) & 255u64) as u8==0u8) by(bit_vector);
        assert(i==0 || i==1 || i==2 || i==3 || i==4 || i==5 || i==6 || i==7);
    }
    assert(spec_u64_to_le_bytes(0) =~= b@);
    assert(encoded(b)==0);
}

pub(super) closed spec fn target(b:[u8;8],id:u8,local:bool)->u64 {
    stamp(encoded(b),if local {(id+128) as u8} else {id})
}
pub(super) closed spec fn writable(b:[u8;8])->bool {valid(b) && b[7]<7}
pub(super) fn propose(b:[u8;8],id:u8,local:bool)->(out:u64)
    requires writable(b),id<7,
    ensures out==target(b,id,local),out!=spec_u64_from_le_bytes(b@),
{
    let (after,_,next)=offer_equivalent(b,id,local);
    proof {
        if next==encoded(b) {
            word_roundtrip(next,b);
            word_roundtrip(next,after);
            assert(after==b);
        }
    }
    next
}

pub(super) fn publish(b:[u8;8],id:u8,local:bool,Ghost(bits):Ghost<u8>,Ghost(s):Ghost<Map<u8,Stage>>)
    ->(out:([u8;8],bool,u64))
    requires repr(bits,b,s),id<7,s[id]==Stage::Initialized,
    ensures out.2==spec_u64_from_le_bytes(out.0@),out.1==(b[7]<8),
        out.1 ==> out.2==target(b,id,local),
        out.1 ==> repr(bits,out.0,s.insert(id,Stage::Published)) &&
            !ticket(id)(spec_u64_from_le_bytes(b@)) && ticket(id)(out.2),
        !out.1 ==> out.0==b,
{
    let result=publish_index(b,id,local,Ghost(bits),Ghost(phases(s)));
    proof {
        if result.1 {
            assert(phases(s.insert(id,Stage::Published)) =~= phases(s).insert(id,Phase::Published));
            route(bits,b,phases(s),id);
            route(bits,result.0,phases(s).insert(id,Phase::Published),id);
        }
    }
    result
}

pub(super) closed spec fn head(b:[u8;8])->u8 {raw_id(b[0])}
pub(super) closed spec fn shifted(b:[u8;8])->u64 {shift(encoded(b))}

pub(super) fn owner_claim(b:[u8;8],Ghost(bits):Ghost<u8>,Ghost(s):Ghost<Map<u8,Stage>>)
    ->(out:([u8;8],u8,u64))
    requires repr(bits,b,s),b[7]!=0,b[7]!=8,
    ensures out.2==spec_u64_from_le_bytes(out.0@),out.2==shifted(b),
        out.1==head(b),out.1<7,s[out.1]==Stage::Published,
        ticket(out.1)(spec_u64_from_le_bytes(b@)),!ticket(out.1)(out.2),
        repr(bits,out.0,s.insert(out.1,Stage::Claimed)),
{
    let (after,claimed,next)=owner_equivalent(b);
    let id=claimed.unwrap();
    proof {
        assert(id==raw_id(b[0]));
        assert(contents(after) =~= contents(b).remove(0));
        remove_index(bits,b,phases(s),after,0);
        route(bits,b,phases(s),id);
        route(bits,after,phases(s).insert(id,Phase::Claimed),id);
        assert(phases(s.insert(id,Stage::Claimed)) =~= phases(s).insert(id,Phase::Claimed));
    }
    (after,id,next)
}

pub(super) fn close_candidate(before:[u8;8])->(out:[u8;8])
    requires snapshot(before),before[7]<8,
    ensures out[7]>=8,spec_u64_from_le_bytes(out@)!=spec_u64_from_le_bytes(before@),
        forall|bits:u8,s:Map<u8,Stage>| #[trigger] repr(bits,before,s) ==> repr(bits,out,s),
{
    let after=seal(before);
    proof {
        if encoded(after)==encoded(before) {
            word_roundtrip(encoded(before),before);
            word_roundtrip(encoded(after),after);
            assert(before==after);
        }
        projection(before);
        projection(after);
        assert(ids(before) =~= ids(after));
        assert forall|bits:u8,s:Map<u8,Stage>| #[trigger] repr(bits,before,s) implies repr(bits,after,s) by {
            same(bits,before,after,phases(s));
        }
    }
    after
}

pub(super) proof fn drained(mask:u8,b:[u8;8],s:Map<u8,Stage>)
    requires repr(mask&127,b,s),mask>=128,b[7]>=8,
        forall|i:u8|i<7 ==> #[trigger] s[i]==Stage::Free,
    ensures mask==255,b[7]==8,
{
    assert forall|i:u8|i<7 implies #[trigger] free_bit(mask&127,i) by {
        route(mask&127,b,phases(s),i);
    }
    free_mask(mask);
    projection(b);
    if len(b)>0 {
        let k=ids(b)[0];
        assert(ids(b).to_set().contains(k));
        assert(phases(s)[k]==Phase::Published);
    }
}

pub(super) closed spec fn choice(bits:u8)->(u8,u8) {choose_slot(bits)}

pub(super) fn candidate(bits:u8)->(out:Option<(u8,u8)>)
    ensures out.is_some()==(0<bits<128),out.is_some() ==> out.unwrap()==choice(bits),
{
    reserve_mask(bits)
}

pub(super) fn reserve(bits:u8,Ghost(b):Ghost<[u8;8]>,Ghost(s):Ghost<Map<u8,Stage>>)->(out:(u8,u8))
    requires repr(bits,b,s),0<bits<128,
    ensures out==choice(bits),out.1<128,out.0<7,s[out.0]==Stage::Free,
        bit(out.0)(bits),!bit(out.0)(out.1),repr(out.1,b,s.insert(out.0,Stage::Reserved)),
{
    let (id,left)=reserve_cut(bits,Ghost(plain(b)),Ghost(phases(s)));
    proof {
        selection(bits);
        assert(phases(s.insert(id,Stage::Reserved)) =~= phases(s).insert(id,Phase::Reserved));
    }
    (id,left)
}

pub(super) proof fn initialize(bits:u8,b:[u8;8],id:u8,s:Map<u8,Stage>)
    requires repr(bits,b,s),id<7,s[id]==Stage::Reserved,
    ensures repr(bits,b,s.insert(id,Stage::Initialized)),
{
    route(bits,b,phases(s),id);
    preserve(bits,plain(b),phases(s),bits,plain(b),id,Phase::Initialized);
    assert(phases(s.insert(id,Stage::Initialized)) =~= phases(s).insert(id,Phase::Initialized));
}

pub(super) proof fn abort(bits:u8,b:[u8;8],id:u8,s:Map<u8,Stage>)
    requires repr(bits,b,s),id<7,s[id]==Stage::Initialized,
    ensures repr(bits,b,s.insert(id,Stage::Claimed)),!ticket(id)(spec_u64_from_le_bytes(b@)),
{
    route(bits,b,phases(s),id);
    preserve(bits,plain(b),phases(s),bits,plain(b),id,Phase::Claimed);
    assert(phases(s.insert(id,Stage::Claimed)) =~= phases(s).insert(id,Phase::Claimed));
}

pub(super) proof fn clear(bits:u8,b:[u8;8],id:u8,s:Map<u8,Stage>)
    requires repr(bits,b,s),id<7,s[id]==Stage::Claimed,
    ensures repr(bits,b,s.insert(id,Stage::Returned)),
{
    route(bits,b,phases(s),id);
    preserve(bits,plain(b),phases(s),bits,plain(b),id,Phase::Returned);
    assert(phases(s.insert(id,Stage::Returned)) =~= phases(s).insert(id,Phase::Returned));
}

pub(super) fn recycle_bit(id:u8,Ghost(bits):Ghost<u8>,Ghost(b):Ghost<[u8;8]>,Ghost(s):Ghost<Map<u8,Stage>>)
    ->(out:u8)
    requires repr(bits,b,s),id<7,s[id]==Stage::Returned,
    ensures out==1u8<<id,!bit(id)(bits),
{
    proof {route(bits,b,phases(s),id);}
    released(id)
}

pub(super) fn recycle(bits:u8,Ghost(b):Ghost<[u8;8]>,id:u8,Ghost(s):Ghost<Map<u8,Stage>>)->(out:u8)
    requires repr(bits,b,s),id<7,s[id]==Stage::Returned,
    ensures out==bits | (1u8<<id),repr(out,b,s.insert(id,Stage::Free)),
{
    assert(phases(s.insert(id,Stage::Free)) =~= phases(s).insert(id,Phase::Free));
    return_cut(bits,id,Ghost(plain(b)),Ghost(phases(s)))
}

pub(super) closed spec fn movable(b:[u8;8],oldest:bool,id:u8)->bool {
    !closed(b) && exists|i:usize| #[trigger] selected(b,i,oldest)
        && i<len(b) && b[i as int]==id && b[i as int]<128
}

pub(super) closed spec fn snapshot(b:[u8;8])->bool {valid(b)}
fn byte(w:u64,k:u64)->(out:u8)
    requires k<8,
    ensures out==spec_u64_to_le_bytes(w)[k as int],
{
    proof {unpack(w,k);}
    let v=(w>>(k*8)) & 255;
    assert(v<=255u64) by(bit_vector) requires v==(w>>(k*8))&255u64;
    v as u8
}

pub(super) fn decode(w:u64)->(out:[u8;8])
    ensures out@==spec_u64_to_le_bytes(w),
{
    proof {header(w);}
    let b=[byte(w,0),byte(w,1),byte(w,2),byte(w,3),byte(w,4),byte(w,5),byte(w,6),byte(w,7)];
    assert(b@ =~= spec_u64_to_le_bytes(w));
    b
}

pub(super) proof fn spare(bits:u8,b:[u8;8],s:Map<u8,Stage>,id:u8)
    requires repr(bits,b,s),id<7,s[id]!=Stage::Published,
    ensures spec_u64_from_le_bytes(b@)>>56!=7,
{
    let all=set![0u8,1u8,2u8,3u8,4u8,5u8,6u8];
    let existing=ids(b).to_set();
    assert(phases(s)[id]!=Phase::Published);
    assert(all.len()==7);
    assert forall|x:u8| existing.insert(id).contains(x) implies #[trigger] all.contains(x) by {
        assert(x<7);
    }
    vstd::set_lib::lemma_len_subset(existing.insert(id),all);
    ids(b).unique_seq_to_set();
    assert(existing.insert(id).len()==existing.len()+1);
    projection(b);
    word_roundtrip(encoded(b),b);
    header(encoded(b));
}

pub(super) proof fn open_room(b:[u8;8])
    requires snapshot(b),b[7]<8,spec_u64_from_le_bytes(b@)>>56!=7,
    ensures writable(b),b[7]<7,
{
    word_roundtrip(encoded(b),b);
    header(encoded(b));
}

pub(super) proof fn shape(bits:u8,b:[u8;8],s:Map<u8,Stage>)
    requires repr(bits,b,s),
    ensures snapshot(b),
{}

pub(super) closed spec fn removal(b:[u8;8],after:[u8;8],id:u8)->bool {
    valid(after) && exists|i:int| 0<=i<len(b) && raw_id(b[i])==id
        && contents(after)==#[trigger] contents(b).remove(i)
}

pub(super) closed spec fn idle(b:[u8;8],peer:bool)->bool {
    if peer {blocked(b)} else {len(b)==0}
}

pub(super) fn preview(b:[u8;8],peer:bool,oldest:bool)->(out:([u8;8],Option<u8>,u64))
    requires snapshot(b),
    ensures (out.0[7]>=8)==(b[7]>=8),out.2==spec_u64_from_le_bytes(out.0@),
        out.1.is_none() ==> out.0==b && idle(b,peer),
        out.1.is_some() ==> out.0[7]+1==b[7] && removal(b,out.0,out.1.unwrap()) && out.2!=spec_u64_from_le_bytes(b@)
            && (peer ==> movable(b,oldest,out.1.unwrap())),
{
    let (after,r,next)=if !peer {owner_equivalent(b)}
        else if oldest {oldest_equivalent(b)} else {thief_equivalent(b)};
    proof {
        if let Some(id)=r {
            let i=if !peer {
                assert(contents(after) =~= contents(b).remove(0));
                assert(id==raw_id(b[0]));
                0usize
            } else if oldest {
                choose|i:usize| #[trigger] oldest_chosen(b,i)
                    && r==Some(b[i as int]) && contents(after)==contents(b).remove(i as int)
            } else {
                choose|i:usize| #[trigger] chosen(b,i)
                    && r==Some(b[i as int]) && contents(after)==contents(b).remove(i as int)
            };
            assert(peer ==> selected(b,i,oldest));
            assert(raw_id(b[i as int])==id);
            assert(contents(after)==contents(b).remove(i as int));
            contents(b).remove_ensures(i as int);
            assert(len(after)+1==len(b));
            if next==encoded(b) {
                word_roundtrip(next,b);
                word_roundtrip(next,after);
                assert(after==b);
                contents(b).remove_ensures(i as int);
            }
        }
    }
    (after,r,next)
}

pub(super) proof fn confirm(b:[u8;8],after:[u8;8],id:u8,bits:u8,s:Map<u8,Stage>)
    requires repr(bits,b,s),removal(b,after,id),
    ensures id<7,s[id]==Stage::Published,repr(bits,after,s.insert(id,Stage::Claimed)),
        ticket(id)(spec_u64_from_le_bytes(b@)),!ticket(id)(spec_u64_from_le_bytes(after@)),
{
    let i=choose|i:int| 0<=i<len(b) && raw_id(b[i])==id
        && contents(after)==#[trigger] contents(b).remove(i);
    remove_index(bits,b,phases(s),after,i);
    route(bits,b,phases(s),id);
    route(bits,after,phases(s).insert(id,Phase::Claimed),id);
    assert(phases(s.insert(id,Stage::Claimed)) =~= phases(s).insert(id,Phase::Claimed));
}

pub(super) fn peer(b:[u8;8],oldest:bool,Ghost(bits):Ghost<u8>,Ghost(s):Ghost<Map<u8,Stage>>)
    ->(out:([u8;8],Option<u8>,u64))
    requires repr(bits,b,s),
    ensures out.2==spec_u64_from_le_bytes(out.0@),
        out.1.is_none() ==> out.0==b,
        out.1.is_some() ==> {
            let id=out.1.unwrap();
            &&& id<7 && s[id]==Stage::Published && movable(b,oldest,id)
            &&& ticket(id)(spec_u64_from_le_bytes(b@)) && !ticket(id)(out.2)
            &&& repr(bits,out.0,s.insert(id,Stage::Claimed))
        },
{
    let (after,r,next)=if oldest {oldest_equivalent(b)} else {thief_equivalent(b)};
    proof {
        if let Some(id)=r {
            let i=if oldest {
                choose|i:usize| #[trigger] oldest_chosen(b,i)
                    && r==Some(b[i as int]) && contents(after)==contents(b).remove(i as int)
            } else {
                choose|i:usize| #[trigger] chosen(b,i)
                    && r==Some(b[i as int]) && contents(after)==contents(b).remove(i as int)
            };
            assert(selected(b,i,oldest));
            remove_index(bits,b,phases(s),after,i as int);
            assert(raw_id(b[i as int])==id);
            route(bits,b,phases(s),id);
            route(bits,after,phases(s).insert(id,Phase::Claimed),id);
            assert(phases(s.insert(id,Stage::Claimed)) =~= phases(s).insert(id,Phase::Claimed));
        }
    }
    (after,r,next)
}

pub(super) fn return_bit(bits:u8,b:[u8;8],id:u8,Ghost(s):Ghost<Map<u8,Stage>>)->(out:u8)
    requires repr(bits,b,s),id<7,s[id]==Stage::Claimed,
    ensures out==bits | (1u8<<id),repr(out,b,s.insert(id,Stage::Free)),
{
    proof {
        route(bits,b,phases(s),id);
        preserve(bits,plain(b),phases(s),bits,plain(b),id,Phase::Returned);
        assert(phases(s.insert(id,Stage::Free)) =~=
            phases(s).insert(id,Phase::Returned).insert(id,Phase::Free));
    }
    return_cut(bits,id,Ghost(plain(b)),Ghost(phases(s).insert(id,Phase::Returned)))
}
}
}

verus! {
fn advertise<T>(cas:Result<u64,u64>,before:[u8;8],id:u8,local:bool,Tracked(b):Tracked<&mut Board<T>>,
    Tracked(lease):Tracked<Lease>,Ghost(bits):Ghost<u8>,Ghost(grant):Ghost<Rmw<u64>>)
    ->(out:Result<[u8;8],Tracked<Lease>>)
    requires ready(old(b)),old(b).cells.dom().contains(id),
        held(&old(b).ledger,&lease,id,Phase::Initialized),
        packed::repr(bits,before,old(b).ledger.auth@),
        before[7]<8 && cas.is_ok() ==> valid(grant) && grant.order==commit() &&
            grant.previous==spec_u64_from_le_bytes(before@) && grant.previous==cas.unwrap() &&
            grant.next==packed::target(before,id,local) &&
            grant.after.loc()==old(b).layout.fifo && grant.start.contains(old(b).cells[id].last.end),
    ensures ready(final(b)),final(b).layout==old(b).layout,final(b).cells==old(b).cells,
        out.is_ok()==(before[7]<8 && cas.is_ok()),
        match out {
            Ok(after)=>packed::repr(bits,after,final(b).ledger.auth@) &&
                spec_u64_from_le_bytes(after@)==grant.next && granted(grant,ticket(id)) &&
                final(b).edges[id]==Edge::Visible(grant),
            Err(token)=>token@==lease && *final(b)==*old(b),
        },
{
    proof {lease.agree(&b.ledger.auth);}
    let (after,accepted,next)=packed::publish(before,id,local,Ghost(bits),Ghost(b.ledger.auth@));
    if !accepted {return Err(Tracked(lease));}
    let current=vstd::bytes::u64_from_le_bytes(&before);
    let attempt=index_attempt!(current,next,accepted,cas);
    if attempt.is_err() {return Err(Tracked(lease));}
    proof {announce(b,lease,id,grant);}
    Ok(after)
}
}

verus! {
// A successful owner pop with no unrelated mask updates during this
// operation. Both the open and sealed queues can drain pinned tickets.
fn owner_pop<T>(before:[u8;8],p:*mut T,mask:u8,Tracked(b):Tracked<&mut Board<T>>,
    Ghost(take):Ghost<Rmw<*mut T>>,Ghost(r):Ghost<Rmw<u8>>,Ghost(q):Ghost<Seq<Rmw<u64>>>,
    Ghost(i):Ghost<int>,Ghost(j):Ghost<int>,Ghost(id):Ghost<u8>)
    ->(out:([u8;8],T))
    requires ready(old(b)),packed::repr(mask & 127,before,old(b).ledger.auth@),
        before[7]!=0,before[7]!=8,id==packed::head(before),
        chain(q,0,j),!ticket(id)(q[0].previous),newest(q,ticket(id),i,j),
        q[j].previous==spec_u64_from_le_bytes(before@),q[j].next==packed::shifted(before),
        q[j].order==commit(),q[j].after.loc()==old(b).layout.fifo,
        old(b).edges[id]==Edge::Visible(q[i]),take.start.contains(q[j].end),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),take.previous==p,
        old(b).cells[id].last.after==take.before,returned(old(b).layout,id,take,r),r.previous==mask,
    ensures ready(final(b)),final(b).layout==old(b).layout,final(b).ledger.auth.id()==old(b).ledger.auth.id(),
        packed::repr(r.next & 127,out.0,final(b).ledger.auth@),spec_u64_from_le_bytes(out.0@)==q[j].next,
        final(b).edges==old(b).edges.insert(id,Edge::Recycled(r)),
        out.1==old(b).cells[id].value.unwrap().payload.body.value(),
        take.end.contains(old(b).cells[id].value.unwrap().initialized),source(q,ticket(id),i,j),
{
    let bits=mask & 127;
    let (after,selected,_)=packed::owner_claim(before,Ghost(bits),Ghost(b.ledger.auth@));
    assert(aligned(&b.ledger,b.cells,b.layout,id));
    assert(corresponds(b,id));
    let ghost claimed=b.ledger.auth@.insert(id,Phase::Claimed);
    let v=receive(p,Tracked(&mut *b),selected,Ghost(take),Ghost(r),Ghost(q),Ghost(i),Ghost(j));
    let returned=packed::return_bit(bits,after,selected,Ghost(claimed));
    proof {
        let next=r.next;
        assert(returned==next & 127u8) by(bit_vector)
            requires returned==bits | (1u8<<selected),bits==mask & 127u8,
                next==mask | (1u8<<selected),selected<7;
        assert(b.ledger.auth@ =~= claimed.insert(id,Phase::Free));
    }
    (after,v)
}
}
