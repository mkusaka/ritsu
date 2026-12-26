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
