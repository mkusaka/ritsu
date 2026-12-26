// An Acquire load may return an older history entry. All prior images
// are structurally valid. A sealed image implies the current one is sealed.
include!("box_progress.rs");
verus! {
fn observe<T>(a:&PAtomicWeakU64,Tracked(s):Tracked<&Machine<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:([u8;8],Ghost<nat>))
    requires live(s),a.loc()==s.b.layout.fifo,
    ensures packed::snapshot(out.0),out.0[7]>=8 ==> s.word[7]>=8,
        final(vs)@.contains(old(vs)@),
        s.fifo.base<=out.1@<=s.fifo.last,
        s.fifo.p.get_timestamp(old(vs)@).is_some() ==> s.fifo.p.get_timestamp(old(vs)@).unwrap()<=out.1@,
        s.fifo.p.hist().get(out.1@).unwrap().0==spec_u64_from_le_bytes(out.0@),
        final(vs)@.contains(s.fifo.p.hist().get(out.1@).unwrap().1),
        out.1@==s.fifo.last ==> out.0==s.word,
{
    let (word,_,Ghost(ld))=queue_atomic!(observe a,
        verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(&s.fifo.p)));
    let bytes=packed::decode(word);
    proof {
        let t=ld.timestamp;
        assert(s.fifo.p.hist().contains_timestamp(t));
        assert(s.fifo.p.hist().get(t)==Some((word,ld.message_view)));
        assert(s.fifo.base<=t<=s.fifo.last);
        assert(image(s.fifo.p.hist().get(t).unwrap().0,s.word[7]>=8));
        assert(image(word,s.word[7]>=8));
        let w=choose|x:[u8;8]| #[trigger] packed::snapshot(x) && spec_u64_from_le_bytes(x@)==word
            && (x[7]>=8 ==> s.word[7]>=8);
        vstd::bytes::lemma_auto_spec_u64_to_from_le_bytes();
        assert(vstd::bytes::spec_u64_to_le_bytes(spec_u64_from_le_bytes(w@))==w@);
        assert(bytes =~= w);
        same_word(bytes,s.word);
    }
    (bytes,Ghost(ld.timestamp))
}
}
