// Publication and claims advance one FIFO history. They preserve the
// mask permission and every free slot's recycle message.
include!("box_machine.rs");
verus! {
proof fn same_word(a:[u8;8],b:[u8;8])
    ensures spec_u64_from_le_bytes(a@)==spec_u64_from_le_bytes(b@) ==> a==b,
{
    vstd::bytes::lemma_auto_spec_u64_to_from_le_bytes();
    assert(vstd::bytes::spec_u64_to_le_bytes(spec_u64_from_le_bytes(a@))==a@);
    assert(vstd::bytes::spec_u64_to_le_bytes(spec_u64_from_le_bytes(b@))==b@);
    if spec_u64_from_le_bytes(a@)==spec_u64_from_le_bytes(b@) {assert(a =~= b);}
}
fn send<T>(a:&PAtomicWeakU64,before:[u8;8],id:u8,local:bool,Tracked(s):Tracked<&mut Machine<T>>,
    Tracked(lease):Tracked<Lease>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:Result<[u8;8],(u64,Tracked<Lease>)>)
    requires live(old(s)),a.loc()==old(s).b.layout.fifo,packed::writable(before),before[7]<8,
        old(s).b.cells.dom().contains(id),held(&old(s).b.ledger,&lease,id,Phase::Initialized),
        old(vs)@.contains(old(s).b.cells[id].last.end),
    ensures follows(*old(s),*final(s),None),
        live(final(s)),final(s).b.layout==old(s).b.layout,final(s).mask==old(s).mask,
        final(s).bits==old(s).bits,final(s).b.cells==old(s).b.cells,
        match out {
            Ok(after)=>old(s).word==before && final(s).word==after && final(s).b.ledger.auth@[id]==Phase::Published
                && ticket(id)(spec_u64_from_le_bytes(after@)),
            Err((actual,t))=>actual!=spec_u64_from_le_bytes(before@) && *final(s)==*old(s) && t@==lease,
        },
{
    proof {same_word(before,s.word);}
    let result=submit::<T>(a,before,id,local,Tracked(&mut s.b),Tracked(lease),
        Tracked(&mut s.fifo.p),Tracked(vs),Ghost(s.fifo.base),Ghost(s.fifo.last),
        Ghost(s.bits&127),Ghost(spec_u64_from_le_bytes(s.word@)));
    proof {
        if let Ok(after)=result {
            s.fifo.last=s.fifo.last+1;
            s.word=after;
            packed::shape(s.bits&127,s.word,s.b.ledger.auth@);
            remember(&old(s).fifo,&s.fifo,old(s).word,s.word);
            preserve_free(&old(s).b,&s.b,id,msg(&s.mask));
            preserve_room(old(s),s,id);
        }
    }
    result
}

fn receive_slot<T>(a:&PAtomicWeakU64,before:[u8;8],peer:bool,oldest:bool,
    Tracked(s):Tracked<&mut Machine<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:Result<Option<([u8;8],u8,Tracked<Lease>)>,u64>)
    requires live(old(s)),a.loc()==old(s).b.layout.fifo,packed::snapshot(before),
    ensures follows(*old(s),*final(s),match out {Ok(Some((_,i,_)))=>Some(i),_=>None}),
        live(final(s)),final(s).b.layout==old(s).b.layout,final(s).mask==old(s).mask,
        final(s).bits==old(s).bits,final(s).b.cells==old(s).b.cells,
        match out {
            Ok(Some((after,id,t)))=> {
                &&& final(s).word==after && old(s).word==before && (before[7]>=8)==(after[7]>=8)
                &&& old(s).b.ledger.auth@[id]==Phase::Published
                &&& held(&final(s).b.ledger,&t@,id,Phase::Claimed)
                &&& closing_action(old(s).b.ledger.auth@,final(s).b.ledger.auth@,Some(id))
                &&& peer ==> packed::movable(before,oldest,id)
                &&& match final(s).b.edges[id] {
                    Edge::Taking(c)=>c.end==final(vs)@ && c.after==final(s).fifo.p,
                    _=>false,
                }
            },
            Ok(None)=>packed::idle(before,peer) && *final(s)==*old(s),
            Err(actual)=>actual!=spec_u64_from_le_bytes(before@) && *final(s)==*old(s),
        },
{
    proof {same_word(before,s.word);}
    let result=take::<T>(a,before,peer,oldest,Tracked(&mut s.b),Tracked(&mut s.fifo.p),
        Tracked(vs),Ghost(s.fifo.base),Ghost(s.fifo.last),Ghost(s.bits&127),
        Ghost(spec_u64_from_le_bytes(s.word@)));
    proof {
        if let Ok(Some((after,id,t)))=&result {
            let id=*id;
            t.borrow().agree(&s.b.ledger.auth);
            assert(corresponds(&s.b,id));
            assert(aligned(&s.b.ledger,s.b.cells,s.b.layout,id));
            assert(s.b.ledger.auth@[id]==Phase::Claimed);
            s.fifo.last=s.fifo.last+1;
            s.word=*after;
            packed::shape(s.bits&127,s.word,s.b.ledger.auth@);
            remember(&old(s).fifo,&s.fifo,old(s).word,s.word);
            preserve_free(&old(s).b,&s.b,id,msg(&s.mask));
            preserve_room(old(s),s,id);
        }
    }
    result
}
}
