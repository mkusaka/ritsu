include!("listener.rs");
include!("../src/primitives/inline_event_steps.rs");

verus! {
spec fn members<W>(head:Head<W>,tail:Map<u128,W>)->Map<u128,W> {
    match head { Some((k,w))=>tail.insert(k,w), None=>tail }
}
spec fn fifo<W>(head:Head<W>,tail:Map<u128,W>)->bool {
    head.is_some() ==> forall|j:u128| #[trigger] tail.contains_key(j) ==> head.unwrap().0<j
}
}

macro_rules! event_contract {
    (fn subscribe_event<W>($a:ident:&mut Head<W>,$q:ident:&mut Tail<W>,$n:ident:&mut u128,$v:ident:W)->u128 $book:block
     fn refresh_event<W>($b:ident:&mut Head<W>,$r:ident:&mut Tail<W>,$k:ident:&mut u128,$w:ident:W)->Result<W,W> $poll:block
     fn cancel_event<W>($c:ident:&mut Head<W>,$s:ident:&mut Tail<W>,$i:ident:u128)->Option<W> $cancel:block
     fn select_event<W>($d:ident:&mut Head<W>,$t:ident:&mut Tail<W>)->Head<W> $select:block
     fn detach_event<W>($e:ident:&mut Head<W>,$u:ident:&mut Tail<W>)->(Head<W>,Tail<W>) $detach:block) => {
        verus! {
            fn subscribe_event<W>($a:&mut Head<W>,$q:&mut Tail<W>,$n:&mut u128,$v:W)->(out:u128)
                requires btree_map_wf(old($q)),fifo(*old($a),old($q)@),
                    fresh(members(*old($a),old($q)@),*old($n)),*old($n)<u128::MAX,
                ensures btree_map_wf(final($q)),fifo(*final($a),final($q)@),
                    out==*old($n),*final($n)==out+1,
                    fresh(members(*final($a),final($q)@),*final($n)),
                    members(*final($a),final($q)@)==members(*old($a),old($q)@).insert(out,$v),
            {
                assert forall|j:u128| #[trigger] $q@.contains_key(j) implies j < *$n by {
                    assert(members(*$a,$q@).contains_key(j));
                }
                assert($a.is_some() ==> members(*$a,$q@).contains_key($a.unwrap().0));
                let id=$book;
                assert(members(*$a,$q@) =~= members(*old($a),old($q)@).insert(id,$v));
                id
            }
            fn refresh_event<W>($b:&mut Head<W>,$r:&mut Tail<W>,$k:&mut u128,$w:W)->(out:Result<W,W>)
                requires btree_map_wf(old($r)),fifo(*old($b),old($r)@),*old($k)<u128::MAX,
                ensures btree_map_wf(final($r)),fifo(*final($b),final($r)@),
                    members(*final($b),final($r)@).dom()==members(*old($b),old($r)@).dom(),
                    if members(*old($b),old($r)@).contains_key(*old($k)) {
                        *final($k)==*old($k) && out==Ok::<W,W>(members(*old($b),old($r)@)[*old($k)])
                        && members(*final($b),final($r)@)==members(*old($b),old($r)@).insert(*old($k),$w)
                    } else {
                        *final($k)==u128::MAX && out==Err::<W,W>($w)
                        && members(*final($b),final($r)@)==members(*old($b),old($r)@)
                    },
            {
                let out=$poll;
                assert(members(*$b,$r@).dom() =~= members(*old($b),old($r)@).dom());
                assert(out.is_ok() ==> members(*$b,$r@) =~= members(*old($b),old($r)@).insert(*old($k),$w));
                out
            }
            fn cancel_event<W>($c:&mut Head<W>,$s:&mut Tail<W>,$i:u128)->(out:Option<W>)
                requires btree_map_wf(old($s)),fifo(*old($c),old($s)@),
                ensures btree_map_wf(final($s)),fifo(*final($c),final($s)@),
                    members(*final($c),final($s)@)==members(*old($c),old($s)@).remove($i),
                    out==if members(*old($c),old($s)@).contains_key($i) {
                        Some(members(*old($c),old($s)@)[$i]) } else { None },
            {
                let out=$cancel;
                assert(members(*$c,$s@) =~= members(*old($c),old($s)@).remove($i));
                out
            }
            fn select_event<W>($d:&mut Head<W>,$t:&mut Tail<W>)->(out:Head<W>)
                requires btree_map_wf(old($t)),fifo(*old($d),old($t)@),
                ensures btree_map_wf(final($t)),fifo(*final($d),final($t)@),
                    match out {
                        Some((id,w))=>members(*old($d),old($t)@).contains_key(id) &&
                            w==members(*old($d),old($t)@)[id] &&
                            members(*final($d),final($t)@)==members(*old($d),old($t)@).remove(id) &&
                            forall|j:u128| #[trigger] members(*old($d),old($t)@).contains_key(j) ==> id<=j,
                        None=>members(*old($d),old($t)@)==Map::<u128,W>::empty() && members(*final($d),final($t)@)==Map::<u128,W>::empty()
                    },
            {
                let out=$select;
                assert(out.is_some() ==> members(*$d,$t@) =~= members(*old($d),old($t)@).remove(out.unwrap().0));
                out
            }
            fn detach_event<W>($e:&mut Head<W>,$u:&mut Tail<W>)->(out:(Head<W>,Tail<W>))
                requires btree_map_wf(old($u)),fifo(*old($e),old($u)@),
                ensures btree_map_wf(final($u)),fifo(*final($e),final($u)@),btree_map_wf(&out.1),
                    fifo(out.0,out.1@),members(out.0,out.1@)==members(*old($e),old($u)@),
                    members(*final($e),final($u)@)==Map::<u128,W>::empty(),
            $detach
        }
    }
}
inline_event_steps!(event_contract);

verus! {
// Track three separately allocated callbacks across inline replacement,
// cancellation vs selection, detach, and stale withdrawal after reuse.
fn observer_ownership<T>(a:T,b:T,c:T,drop_first:bool)->(out:(T,T,T))
    ensures out==(a,b,c),
{
    let (first,Tracked(pa))=PPtr::new(a);
    let (replacement,Tracked(pb))=PPtr::new(b);
    let (second,Tracked(pc))=PPtr::new(c);
    let mut head=None;
    let mut tail=BTreeMap::<u128,PPtr<T>>::new();
    let mut next=0u128;
    assert(fresh(members(head,tail@),next));
    let mut id=subscribe_event(&mut head,&mut tail,&mut next,first);
    let key=subscribe_event(&mut head,&mut tail,&mut next,second);
    let previous=match refresh_event(&mut head,&mut tail,&mut id,replacement) {
        Ok(w)=>w,Err(w)=>{assert(false);w}
    };
    let prior=previous.into_inner(Tracked(pa));
    let removed=if drop_first {
        cancel_event(&mut head,&mut tail,id).unwrap()
    } else {
        let (selected,slot)=select_event(&mut head,&mut tail).unwrap();
        assert(selected==id);
        slot
    };
    assert(members(head,tail@) =~= Map::<u128,PPtr<T>>::empty().insert(key,second));
    let (mut h,mut t)=detach_event(&mut head,&mut tail);
    assert(members(h,t@).contains_key(key));
    let (other,w)=select_event(&mut h,&mut t).unwrap();
    assert(other==key);
    assert(fresh(members(head,tail@),next));
    let reentry=subscribe_event(&mut head,&mut tail,&mut next,w);
    let stale=cancel_event(&mut head,&mut tail,key);
    assert(stale.is_none());
    let last=cancel_event(&mut head,&mut tail,reentry).unwrap();
    (prior,removed.into_inner(Tracked(pb)),last.into_inner(Tracked(pc)))
}
}

include!("../src/primitives/empty_event.rs");
macro_rules! verify_empty {
    (fn empty_event<W>($h:ident:&Head<W>,$t:ident:&Tail<W>)->bool $body:block) => {
        verus! {
            fn empty_event<W>($h:&Head<W>,$t:&Tail<W>)->(skip:bool)
                requires btree_map_wf($t),
                ensures skip <==> members(*$h,$t@).is_empty(),
            $body
        }
    };
}
empty_event_step!(verify_empty);
