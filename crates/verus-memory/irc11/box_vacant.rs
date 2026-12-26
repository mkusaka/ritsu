// A producer's own outstanding reservation excludes a stale full
// observation only when it has acquired every prior use of that cell.
include!("box_poll.rs");
verus! {
fn submit_snapshot<T>(a:&PAtomicWeakU64,Tracked(s):Tracked<&Machine<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:[u8;8])
    requires live(s),a.loc()==s.b.layout.fifo,room(&s.fifo,Some(old(vs)@)),
    ensures out[7]!=7,out[7]<8 ==> packed::writable(out),out[7]>=8 ==> s.word[7]>=8,
        final(vs)@.contains(old(vs)@),
{
    let (seen,Ghost(t))=observe::<T>(a,Tracked(s),Tracked(vs));
    proof {
        assert(!past(&s.fifo,Some(old(vs)@),t));
        assert(s.fifo.p.hist().get(t).unwrap().0>>56!=7);
        if seen[7]<8 {packed::open_room(seen);}
    }
    seen
}
}

verus! {
// No independent "not full" premise is needed. The private lease,
// visibility of the placement and the machine's history imply it.
fn submit_once<T>(fifo:&PAtomicWeakU64,id:u8,local:bool,Tracked(s):Tracked<&mut Machine<T>>,
    Tracked(t):Tracked<Lease>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:Result<[u8;8],(Option<u64>,Tracked<Lease>)>)
    requires live(old(s)),capacity(old(s)),fifo.loc()==old(s).b.layout.fifo,
        held(&old(s).b.ledger,&t,id,Phase::Initialized),old(s).b.cells.dom().contains(id),
        old(vs)@.contains(old(s).b.cells[id].last.end),
    ensures follows(*old(s),*final(s),None),capacity(final(s)),
        final(s).b.cells==old(s).b.cells,
        match out {
            Ok(after)=>after==final(s).word && ticket(id)(spec_u64_from_le_bytes(after@))
                && final(s).b.ledger.auth@[id]==Phase::Published,
            Err((retry,r))=>*final(s)==*old(s) && r@==t &&
                (retry.is_none() ==> final(s).word[7]>=8),
        },
{
    proof {
        t.agree(&s.b.ledger.auth);
        reserve_room(s,id,&t,vs@);
    }
    let before=submit_snapshot::<T>(fifo,Tracked(&*s),Tracked(&mut *vs));
    if before[7]>=8 {return Err((None,Tracked(t)));}
    proof {ThreadView::contains_trans(vs@,old(vs)@,s.b.cells[id].last.end);}
    match send::<T>(fifo,before,id,local,Tracked(s),Tracked(t),Tracked(vs)) {
        Ok(after)=>Ok(after),
        Err((actual,r))=>Err((Some(actual),r)),
    }
}
}
