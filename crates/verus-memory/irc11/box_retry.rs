// The pinned executable CAS contract supplies the expected value to
// update_fail. Model the actual Err payload separately, using the
// production refresh decision and the same current ownership machine.
include!("box_vacant.rs");
verus! {
fn refreshed<T>(mut current:u64,actual:u64,Tracked(s):Tracked<&Machine<T>>,
    Ghost(a):Ghost<retry::Attempt<u64>>)->(out:[u8;8])
    requires live(s),retry::missed(a),a.points==s.fifo.p,a.order==refresh_order(),
        current==a.expected,actual==a.actual,
    ensures packed::snapshot(out),spec_u64_from_le_bytes(out@)==actual,
        out[7]>=8 ==> s.word[7]>=8,a.post==s.fifo.p,a.end.contains(a.start),
        room(&s.fifo,Some(a.start)) ==> out[7]!=7 && (out[7]<8 ==> packed::writable(out)),
{
    let miss:Result<(),u64>=Err(actual);
    let reply=refresh_word!(current,miss);
    assert(reply.is_none() && current!=a.expected);
    let bytes=packed::decode(current);
    proof {
        let t=a.op.load_timestamp;
        assert(s.fifo.p.hist().contains_timestamp(t));
        assert(s.fifo.p.hist().get(t)==Some((actual,a.op.load_message_view)));
        assert(s.fifo.base<=t<=s.fifo.last);
        assert(image(s.fifo.p.hist().get(t).unwrap().0,s.word[7]>=8));
        let w=choose|x:[u8;8]| #[trigger] packed::snapshot(x) && spec_u64_from_le_bytes(x@)==actual
            && (x[7]>=8 ==> s.word[7]>=8);
        vstd::bytes::lemma_auto_spec_u64_to_from_le_bytes();
        assert(vstd::bytes::spec_u64_to_le_bytes(spec_u64_from_le_bytes(w@))==w@);
        assert(bytes =~= w);
        if room(&s.fifo,Some(a.start)) {
            assert(!past(&s.fifo,Some(a.start),t));
            assert(s.fifo.p.hist().get(t).unwrap().0>>56!=7);
            if bytes[7]<8 {packed::open_room(bytes);}
        }
    }
    bytes
}

fn refresh_submit<T>(current:u64,actual:u64,id:u8,Tracked(s):Tracked<&Machine<T>>,
    Tracked(t):Tracked<&Lease>,Ghost(a):Ghost<retry::Attempt<u64>>)->(out:[u8;8])
    requires live(s),capacity(s),held(&s.b.ledger,t,id,Phase::Initialized),
        s.b.cells.dom().contains(id),a.start.contains(s.b.cells[id].last.end),
        retry::missed(a),a.points==s.fifo.p,a.order==refresh_order(),
        current==a.expected,actual==a.actual,
    ensures spec_u64_from_le_bytes(out@)==actual,packed::snapshot(out),
        out[7]!=7,out[7]<8 ==> packed::writable(out),out[7]>=8 ==> s.word[7]>=8,
        a.end.contains(s.b.cells[id].last.end),a.post==s.fifo.p,
{
    proof {
        t.agree(&s.b.ledger.auth);
        reserve_room(s,id,t,a.start);
    }
    let next=refreshed::<T>(current,actual,Tracked(s),Ghost(a));
    proof {ThreadView::contains_trans(a.end,a.start,s.b.cells[id].last.end);}
    next
}
}

verus! {
// A mismatching physical observation can feed the same refresh
// decision as Err. Until a seal is observed the producer owns the
// original initialized slot, even if the observed image is stale.
fn publication_loss<T>(a:&PAtomicWeakU64,expected:u64,id:u8,
    Tracked(s):Tracked<&mut Machine<T>>,Tracked(token):Tracked<Lease>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:(Option<[u8;8]>,Ghost<retry::Attempt<u64>>,Result<Tracked<Lease>,Tracked<Lease>>))
    requires live(old(s)),capacity(old(s)),a.loc()==old(s).b.layout.fifo,
        old(s).b.cells.dom().contains(id),held(&old(s).b.ledger,&token,id,Phase::Initialized),
        old(vs)@.contains(old(s).b.cells[id].last.end),
    ensures ({
        let read=out.1@;
        &&& read.expected==expected && read.order==refresh_order()
        &&& read.start==old(vs)@ && read.end==final(vs)@ && read.points==old(s).fifo.p
        &&& out.0.is_some()==(read.actual!=expected)
        &&& out.0.is_some() ==> retry::missed(read)
            && spec_u64_from_le_bytes(out.0.unwrap()@)==read.actual
            && (out.0.unwrap()[7]<8 ==> packed::writable(out.0.unwrap()))
        &&& final(vs)@.contains(final(s).b.cells[id].last.end)
        &&& live(final(s)) && capacity(final(s)) && final(s).b.layout==old(s).b.layout
        &&& final(s).b.cells==old(s).b.cells && final(s).mask==old(s).mask
        &&& final(s).fifo==old(s).fifo && final(s).bits==old(s).bits && final(s).word==old(s).word
        &&& match out.2 {
            Ok(t)=>out.0.is_some() && out.0.unwrap()[7]>=8 && final(s).word[7]>=8
                && held(&final(s).b.ledger,&t@,id,Phase::Claimed) && final(s).b.edges[id]==Edge::Aborting,
            Err(t)=>(out.0.is_none() || out.0.unwrap()[7]<8) && t@==token && *final(s)==*old(s),
        }
    }),
{
    let (actual,Tracked(acq),Ghost(ld))=queue_atomic!(observe a,
        verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(&s.fifo.p)));
    let ghost read=read_cut(s.fifo.p,expected,actual,old(vs)@,vs@,acq@,ld,SNAPSHOT);
    if actual==expected {
        proof {ThreadView::contains_trans(vs@,old(vs)@,s.b.cells[id].last.end);}
        return (None,Ghost(read),Err(Tracked(token)));
    }
    assert(retry::missed(read));
    proof {excludes_expected(read);}
    let before=refresh_submit::<T>(expected,actual,id,Tracked(&*s),Tracked(&token),Ghost(read));
    if before[7]<8 {return (Some(before),Ghost(read),Err(Tracked(token)));}
    let ghost word=s.word;
    let result=abort_slot::<T>(Ghost(word),id,Tracked(s),Tracked(token));
    (Some(before),Ghost(read),Ok(result))
}
}
