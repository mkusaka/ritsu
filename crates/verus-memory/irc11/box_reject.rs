// Rejection after placement retains the submitter's lease, with no
// ticket available to consumers. The same removal and mask OR apply.
include!("box_close.rs");
verus! {
proof fn abort_lease<T>(word:[u8;8],id:u8,tracked b:&mut Board<T>,tracked lease:Lease,bits:u8)
    ->(tracked result:Lease)
    requires ready(old(b)),old(b).cells.dom().contains(id),
        held(&old(b).ledger,&lease,id,Phase::Initialized),
        packed::repr(bits,word,old(b).ledger.auth@),word[7]>=8,
    ensures closing_action(old(b).ledger.auth@,final(b).ledger.auth@,Some(id)),
        ready(final(b)),isolated(old(b),final(b),id),final(b).layout==old(b).layout,
        final(b).ledger.auth.id()==old(b).ledger.auth.id(),final(b).cells==old(b).cells,
        final(b).ledger.auth@[id]==Phase::Claimed,final(b).edges[id]==Edge::Aborting,
        !ticket(id)(spec_u64_from_le_bytes(word@)),packed::repr(bits,word,final(b).ledger.auth@),
        held(&final(b).ledger,&result,id,Phase::Claimed),
{
    let tracked mut token=lease;
    token.agree(&b.ledger.auth);
    assert(aligned(&b.ledger,b.cells,b.layout,id));
    packed::abort(bits,word,id,b.ledger.auth@);
    advance(&mut b.ledger,&mut token,Phase::Initialized,Phase::Claimed);
    b.edges=b.edges.insert(id,Edge::Aborting);
    frame(old(b),b,id);
    token
}

fn reject<T>(word:[u8;8],id:u8,local:bool,Tracked(b):Tracked<&mut Board<T>>,
    Tracked(lease):Tracked<Lease>,Ghost(bits):Ghost<u8>)
    ->(out:Tracked<Lease>)
    requires ready(old(b)),old(b).cells.dom().contains(id),
        held(&old(b).ledger,&lease,id,Phase::Initialized),
        packed::repr(bits,word,old(b).ledger.auth@),word[7]>=8,
    ensures closing_action(old(b).ledger.auth@,final(b).ledger.auth@,Some(id)),
        ready(final(b)),isolated(old(b),final(b),id),final(b).layout==old(b).layout,
        final(b).ledger.auth.id()==old(b).ledger.auth.id(),final(b).cells==old(b).cells,
        final(b).ledger.auth@[id]==Phase::Claimed,final(b).edges[id]==Edge::Aborting,
        !ticket(id)(spec_u64_from_le_bytes(word@)),packed::repr(bits,word,final(b).ledger.auth@),
        held(&final(b).ledger,&out@,id,Phase::Claimed),
{
    let rejected=advertise::<T>(Err(0),word,id,local,Tracked(b),Tracked(lease),Ghost(bits),Ghost(arbitrary()));
    let Tracked(token)=rejected.unwrap_err();
    Tracked(abort_lease(word,id,b,token,bits))
}

fn cancel<T>(word:[u8;8],id:u8,local:bool,Tracked(b):Tracked<&mut Board<T>>,
    Tracked(lease):Tracked<Lease>,Ghost(bits):Ghost<u8>,
    Ghost(take):Ghost<Rmw<*mut T>>)->(out:Tracked<Detached<T>>)
    requires ready(old(b)),old(b).cells.dom().contains(id),
        held(&old(b).ledger,&lease,id,Phase::Initialized),
        packed::repr(bits,word,old(b).ledger.auth@),word[7]>=8,
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),
        take.start.contains(old(b).cells[id].last.end),old(b).cells[id].last.after==take.before,
    ensures ready(final(b)),final(b).layout==old(b).layout,
        final(b).ledger.auth.id()==old(b).ledger.auth.id(),detached(final(b),id,&out@),
        !ticket(id)(spec_u64_from_le_bytes(word@)),packed::repr(bits,word,final(b).ledger.auth@),
        out@.payload==old(b).cells[id].value.unwrap().payload,out@.take==take,
{
    let Tracked(token)=reject::<T>(word,id,local,Tracked(b),Tracked(lease),Ghost(bits));
    let tracked d=extract(b,id,token,take,bits,word);
    Tracked(d)
}
}

verus! {
fn abort_slot<T>(Ghost(word):Ghost<[u8;8]>,id:u8,Tracked(s):Tracked<&mut Machine<T>>,
    Tracked(t):Tracked<Lease>)->(out:Tracked<Lease>)
    requires live(old(s)),old(s).word==word,word[7]>=8,
        old(s).b.cells.dom().contains(id),held(&old(s).b.ledger,&t,id,Phase::Initialized),
    ensures follows(*old(s),*final(s),Some(id)),
        live(final(s)),final(s).word==word,final(s).bits==old(s).bits,
        final(s).mask==old(s).mask,final(s).fifo==old(s).fifo,final(s).b.cells==old(s).b.cells,
        final(s).b.edges[id]==Edge::Aborting,held(&final(s).b.ledger,&out@,id,Phase::Claimed),
        closing_action(old(s).b.ledger.auth@,final(s).b.ledger.auth@,Some(id)),
{
    proof {t.agree(&s.b.ledger.auth);}
    let token=Tracked(abort_lease(word,id,&mut s.b,t,s.bits&127));
    proof {
        preserve_public(&old(s).b,&s.b,id,msg(&s.fifo));
        preserve_free(&old(s).b,&s.b,id,msg(&s.mask));
        assert(corresponds(&old(s).b,id));
        ThreadView::contains_refl(s.b.cells[id].last.end);
        preserve_room(old(s),s,id);
    }
    token
}
}
