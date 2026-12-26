include!("listener.rs");
include!("../src/primitives/reset_steps.rs");
include!("../src/permit_steps.rs");

macro_rules! reset_client {
    (fn enter<W>($q:ident:&mut BTreeMap<u128,Option<W>>, $n:ident:&mut u128, $r:ident:bool)->u128 $enter:block
     fn raise<W>($m:ident:&mut BTreeMap<u128,W>, $a:ident:&mut bool)->Option<BTreeMap<u128,W>> $raise:block
     fn reset_flag($s:ident:&mut bool)->bool $reset:block
     fn take_signal($f:ident:&mut usize)->bool $take:block
     fn merge_signal($c:ident:bool,$u:ident:usize)->bool $merge:block) => {
        verus! {
            fn enter<W>($q:&mut BTreeMap<u128,Option<W>>, $n:&mut u128, $r:bool)->(ticket:u128)
                requires btree_map_wf(old($q)), fresh(old($q)@,*old($n)), *old($n)<u128::MAX,
                ensures btree_map_wf(final($q)),fresh(final($q)@,*final($n)),
                    if $r {ticket==u128::MAX && *final($n)==*old($n) && final($q)@==old($q)@}
                    else {ticket==*old($n) && *final($n)==ticket+1 && final($q)@==old($q)@.insert(ticket,None)},
            $enter
            fn raise<W>($m:&mut BTreeMap<u128,W>, $a:&mut bool)->(batch:Option<BTreeMap<u128,W>>)
                requires btree_map_wf(old($m)), *old($a) ==> old($m)@==Map::<u128,W>::empty(),
                ensures btree_map_wf(final($m)),*final($a),final($m)@==Map::<u128,W>::empty(),
                    if *old($a) {batch.is_none()} else {batch.is_some() && btree_map_wf(&batch.unwrap()) && batch.unwrap()@==old($m)@},
            $raise
            fn reset_flag($s:&mut bool)->(out:bool)
                ensures !*final($s),out==*old($s),
            $reset
            fn take_signal($f:&mut usize)->(out:bool)
                ensures out==(*old($f)>0), *final($f) + (if out {1int} else {0int}) == *old($f),
            $take
            fn merge_signal($c:bool,$u:usize)->(out:bool)
                ensures out==($c && $u>0),
            $merge
        }
    }
}
reset_steps!(reset_client);

macro_rules! credit_client {
    (fn release_credit($f:ident:usize,$w:ident:bool)->(usize,bool) $body:block) => {
        verus! {
            fn release_credit($f:usize,$w:bool)->(out:(usize,bool))
                requires $f<usize::MAX,
                ensures out.1==$w, out.0==if $w {$f as int} else {$f+1},
            $body
        }
    }
}
permit_steps!(credit_client);

verus! {
fn pulse<W>(old:W, new:W) -> (out:(W,W))
    ensures out==(old,new),
{
    let mut q=BTreeMap::<u128,Option<W>>::new();
    let mut raised=false;
    let mut next=0u128;
    assert(fresh(q@,next));
    let mut id=enter(&mut q,&mut next,raised);
    let bound=poll_listener(&mut q,&mut id,Some(old));
    assert(bound==Ok::<_,Option<W>>(None));
    let mut batch=raise(&mut q,&mut raised).unwrap();
    let repeated=raise(&mut q,&mut raised);
    assert(repeated.is_none());
    assert(fresh(q@,next));
    let immediate=enter(&mut q,&mut next,raised);
    let live=listening(immediate);
    assert(!live);
    let changed=reset_flag(&mut raised);
    assert(changed);
    let later=enter(&mut q,&mut next,raised);
    let unused=match poll_listener(&mut q,&mut id,Some(new)) {
        Err(value)=>value.unwrap(), Ok(value) => {assert(false); value.unwrap()}
    };
    assert(q@.contains_key(later));
    let prior=withdraw(&mut batch,0u128).unwrap().unwrap();
    (prior,unused)
}

fn auto(free:usize, waiting:bool) -> (out:(usize,bool))
    requires free<=1, waiting ==> free==0,
    ensures out.1==waiting, out.0==(if waiting {0usize} else {1usize}),
{
    if merge_signal(true,free) { return (free,false); }
    release_credit(free,waiting)
}
}
