// The initial snapshots may lag the frontier. A historical seal is
// persistent and every ticket image is safe for speculative selection.
include!("inline_consume.rs");
verus! {
fn observe<T>(q:&Inline<T>,Tracked(s):Tracked<&State<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:([u8;8],Ghost<nat>))
    requires coherent(q,s),
    ensures packed::snapshot(out.0),out.0[7]>=8 ==> s.bytes[7]>=8,
        final(vs)@.contains(old(vs)@),s.fifo.base<=out.1@<=s.fifo.last,
        !past(&s.fifo,Some(old(vs)@),out.1@),
        s.fifo.p.hist().get(out.1@).unwrap().0==spec_u64_from_le_bytes(out.0@),
        final(vs)@.contains(s.fifo.p.hist().get(out.1@).unwrap().1),
        out.1@==s.fifo.last ==> out.0==s.bytes,
{
    let (word,_,Ghost(ld))=queue_atomic!(observe q.fifo,
        verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(&s.fifo.p)));
    let bytes=packed::decode(word);
    proof {
        let t=ld.timestamp;
        assert(s.fifo.p.hist().contains_timestamp(t));
        assert(s.fifo.p.hist().get(t)==Some((word,ld.message_view)));
        assert(s.fifo.base<=t<=s.fifo.last);
        assert(image(s.fifo.p.hist().get(t).unwrap().0,s.bytes[7]>=8));
        let w=choose|x:[u8;8]| #[trigger] packed::snapshot(x) && spec_u64_from_le_bytes(x@)==word
            && (x[7]>=8 ==> s.bytes[7]>=8);
        vstd::bytes::lemma_auto_spec_u64_to_from_le_bytes();
        assert(vstd::bytes::spec_u64_to_le_bytes(spec_u64_from_le_bytes(w@))==w@);
        assert(bytes =~= w);
        if t==s.fifo.last {same_fifo(bytes,s.bytes);}
    }
    (bytes,Ghost(ld.timestamp))
}

fn observe_mask<T>(q:&Inline<T>,Tracked(s):Tracked<&State<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:(u8,Ghost<nat>))
    requires coherent(q,s),
    ensures s.mask.p.get_timestamp(old(vs)@).is_some() ==>
            s.mask.p.get_timestamp(old(vs)@).unwrap()<=out.1@,
        out.0>=128 ==> s.bits>=128,final(vs)@.contains(old(vs)@),
        s.mask.base<=out.1@<=s.mask.last,s.mask.p.hist().get(out.1@).unwrap().0==out.0,
{
    let (bits,_,Ghost(ld))=queue_atomic!(available q.mask,
        verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(&s.mask.p)));
    proof {
        assert(s.mask.p.hist().contains_timestamp(ld.timestamp));
        assert(s.mask.p.hist().get(ld.timestamp)==Some((bits,ld.message_view)));
    }
    (bits,Ghost(ld.timestamp))
}
}
