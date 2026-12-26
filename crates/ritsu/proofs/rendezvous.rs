include!("wait_queue.rs");
include!("../src/channel/rendezvous_steps.rs");
use vstd::simple_pptr::PPtr;

verus! {
spec fn head<W>(queue:Map<u128,W>, id:u128, observer:W)->bool {
    queue.contains_key(id) && queue[id]==observer
        && forall|j:u128| #[trigger] queue.contains_key(j) ==> id<=j
}
}
macro_rules! checked_match {
    (fn deposit<T>($m:ident:&mut BTreeMap<u128,T>,$k:ident:u128,$x:ident:T) $deposit:block
     fn deliver<T,W>($r:ident:&mut BTreeMap<u128,W>,$d:ident:&mut BTreeMap<u128,T>,$v:ident:T)->Result<W,T> $deliver:block
     fn accept<T,W>($w:ident:&mut BTreeMap<u128,W>,$a:ident:&mut BTreeMap<u128,T>)->Option<(W,T)> $accept:block) => {
        verus! {
            fn deposit<T>($m:&mut BTreeMap<u128,T>,$k:u128,$x:T)
                requires btree_map_wf(old($m)), !old($m)@.contains_key($k),
                ensures btree_map_wf(final($m)), final($m)@==old($m)@.insert($k,$x),
            $deposit

            fn deliver<T,W>($r:&mut BTreeMap<u128,W>,$d:&mut BTreeMap<u128,T>,$v:T)->(out:Result<W,T>)
                requires btree_map_wf(old($r)),btree_map_wf(old($d)),old($r)@.dom().disjoint(old($d)@.dom()),
                ensures btree_map_wf(final($r)),btree_map_wf(final($d)),final($r)@.dom().disjoint(final($d)@.dom()),
                  match out {
                    Ok(observer)=>exists|id:u128| head(old($r)@,id,observer)
                        && final($r)@==#[trigger] old($r)@.remove(id)
                        && final($d)@==old($d)@.insert(id,$v),
                    Err(value)=>value==$v && old($r)@==Map::<u128,W>::empty()
                        && final($r)@==old($r)@ && final($d)@==old($d)@,
                  },
            $deliver

            fn accept<T,W>($w:&mut BTreeMap<u128,W>,$a:&mut BTreeMap<u128,T>)->(out:Option<(W,T)>)
                requires btree_map_wf(old($w)),btree_map_wf(old($a)),old($w)@.dom()==old($a)@.dom(),
                ensures btree_map_wf(final($w)),btree_map_wf(final($a)),final($w)@.dom()==final($a)@.dom(),
                  match out {
                    Some((observer,value))=>exists|id:u128| head(old($w)@,id,observer)
                        && final($w)@==#[trigger] old($w)@.remove(id)
                        && value==old($a)@[id] && final($a)@==old($a)@.remove(id),
                    None=>old($w)@==Map::<u128,W>::empty()
                        && final($w)@==old($w)@ && final($a)@==old($a)@,
                  },
            $accept
        }
    }
}
rendezvous_steps!(checked_match);

verus! {
fn offer_lifetime<T>(value:T,closed:bool)->(out:T)
    ensures out==value,
{
    let (p,Tracked(owned))=PPtr::new(value);
    let mut writers=BTreeMap::new();
    let mut offers=BTreeMap::new();
    let mut next=0u128;
    assert(fresh(writers@,next));
    let key=book(&mut writers,&mut next,());
    deposit(&mut offers,key,p);
    let recovered=if closed {
        let batch=detach(&mut writers);
        assert(batch@.contains_key(key));
        withdraw(&mut offers,key).unwrap()
    } else {
        assert(writers@.dom() =~= offers@.dom());
        let pair=accept(&mut writers,&mut offers);
        assert(!Map::<u128,()>::empty().contains_key(key));
        assert(pair.is_some());
        let ghost id=choose|id:u128|head(Map::<u128,()>::empty().insert(key,()),id,pair.unwrap().0)
            && writers@==#[trigger] Map::<u128,()>::empty().insert(key,()).remove(id)
            && pair.unwrap().1==Map::<u128,PPtr<T>>::empty().insert(key,p)[id]
            && offers@==Map::<u128,PPtr<T>>::empty().insert(key,p).remove(id);
        assert(id==key);
        pair.unwrap().1
    };
    let again=withdraw(&mut offers,key);
    assert(again.is_none());
    recovered.into_inner(Tracked(owned))
}
}
