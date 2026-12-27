include!("uring.rs");
include!("../src/drain_steps.rs");
include!("support/remaining.rs");

macro_rules! verify_observe_marker {
    (fn observe_marker($c:ident:&mut bool,$a:ident:bool,$t:ident:u64,$r:ident:i32)->bool $body:block) => {
        verus! {
            fn observe_marker($c:&mut bool,$a:bool,$t:u64,$r:i32)->(seen:bool)
                ensures seen==($a && $t==u64::MAX && $r==0),
                    *final($c)==(*old($c) || seen),
            $body
        }
    };
}
observe_marker_steps!(verify_observe_marker);

macro_rules! verify_retire {
    (fn retire_prefix<T,F:Fn(T)>($s:ident:&mut [Option<T>],$c:ident:bool,$f:ident:F)->usize {
        if !$ok:ident $early:block
        let mut $i:ident=0usize;
        let mut $r:ident=0usize;
        while $index:ident<$a:ident.len() $body:block
        $out:ident
    }) => {
        verus! {
            fn retire_prefix<T,F:Fn(T)>($s:&mut [Option<T>],$c:bool,$f:F)->(count:usize)
                requires forall|j:int| 0<=j<old($s).len() && (#[trigger] old($s)@[j]).is_some()
                    ==> $f.requires((old($s)@[j].unwrap(),)),
                ensures final($s).len()==old($s).len(),
                    if $c {
                        count==remaining(old($s)@,old($s)@.len())
                        && forall|j:int|0<=j<final($s).len() ==> (#[trigger] final($s)@[j]).is_none()
                    } else {count==0 && final($s)@==old($s)@},
            {
                if !$ok $early
                let mut $i=0usize;
                let mut $r=0usize;
                while $index<$a.len()
                    invariant $c,$r<=$i<=$s.len(),$s.len()==old($s).len(),
                        $r==remaining(old($s)@,$i as nat),
                        forall|j:int|0<=j<$i ==> (#[trigger] $s@[j]).is_none(),
                        forall|j:int|$i<=j<$s.len() ==> #[trigger] $s@[j]==old($s)@[j],
                        forall|j:int|0<=j<old($s).len() && (#[trigger] old($s)@[j]).is_some()
                            ==> $f.requires((old($s)@[j].unwrap(),)),
                    decreases $s.len()-$i,
                $body
                $out
            }
        }
    };
}
retire_steps!(verify_retire);

macro_rules! verify_tail {
    (fn frozen_cut($n:ident:usize,$e:ident:bool,$p:ident:usize)->usize $cut:block
     fn return_suffix<T,F:Fn(T)>($s:ident:&mut [Option<T>],$k:ident:usize,$f:ident:F) {
        let mut $i:ident=$start:ident;
        while $index:ident<$a:ident.len() $body:block
    }) => {
        verus! {
            fn frozen_cut($n:usize,$e:bool,$p:usize)->(out:usize)
                ensures out<=$n,out==if $e {consumed_prefix_spec($n,$p)}else{0int},
            $cut
            fn return_suffix<T,F:Fn(T)>($s:&mut [Option<T>],$k:usize,$f:F)
                requires $k<=old($s).len(),
                    forall|j:int| $k<=j<old($s).len() && (#[trigger] old($s)@[j]).is_some()
                        ==> $f.requires((old($s)@[j].unwrap(),)),
                ensures final($s).len()==old($s).len(),
                    forall|j:int| 0<=j<final($s).len() ==> #[trigger] final($s)@[j]==
                        if j<$k {old($s)@[j]} else {None},
            {
                let mut $i=$start;
                while $index<$a.len()
                    invariant $k<=$i<=$s.len(),$s.len()==old($s).len(),
                        forall|j:int|0<=j<$s.len() ==> #[trigger] $s@[j]==
                            if $k<=j<$i {None} else {old($s)@[j]},
                        forall|j:int|$k<=j<old($s).len() && (#[trigger] old($s)@[j]).is_some()
                            ==> $f.requires((old($s)@[j].unwrap(),)),
                    decreases $s.len()-$i,
                $body
            }
        }
    };
}
tail_steps!(verify_tail);

verus! {
spec fn claimed<T>(before:Seq<Option<T>>,token:u64,tag:spec_fn(T)->u64,after:Seq<Option<T>>,out:Option<T>)->bool {
    let i=token as int % 256;
    let hit=i<before.len() && before[i].is_some() && tag(before[i].unwrap())==token;
    &&& out==if hit {before[i]} else {None}
    &&& after =~= if hit {before.update(i,None)} else {before}
}
}

macro_rules! verify_batch_claim {
    (fn claim_batch<T,F:Fn(&T)->u64>($s:ident:&mut [Option<T>],$t:ident:u64,$f:ident:F)->Option<T> $body:block) => {
        verus! {
            fn claim_batch<T,F:Fn(&T)->u64>($s:&mut [Option<T>],$t:u64,$f:F,
                Ghost(tag_spec):Ghost<spec_fn(T)->u64>)->(out:Option<T>)
                requires forall|x:&T| #[trigger] $f.requires((x,)),
                    forall|x:&T,y:u64| #[trigger] $f.ensures((x,),y) ==> y==tag_spec(*x),
                ensures claimed(old($s)@,$t,tag_spec,final($s)@,out),
            $body
        }
    };
}
batch_claim_steps!(verify_batch_claim);

verus! {
struct Entry<T> {token:u64, payload:T}

spec fn received<T>(original:Option<Entry<T>>,i:int,history:Seq<u64>,end:int)->bool {
    &&& original.is_some()
    &&& original.unwrap().token as int % 256==i
    &&& exists|j:int|0<=j<end && #[trigger] history[j]==original.unwrap().token
}

// The receipt order can include foreign tags, stale generations and
// repeats. The receiver never gains access to the unentered suffix.
fn consume_history<T>(slots:&mut [Option<Entry<T>>],history:&[u64])
    ensures final(slots).len()==old(slots).len(),
        forall|j:int|0<=j<old(slots).len() ==> #[trigger] final(slots)@[j]==
            if received(old(slots)@[j],j,history@,history.len() as int) {None} else {old(slots)@[j]},
{
    let mut k=0usize;
    while k<history.len()
        invariant k<=history.len(),slots.len()==old(slots).len(),
            forall|j:int|0<=j<old(slots).len() ==> #[trigger] slots@[j]==
                if received(old(slots)@[j],j,history@,k as int) {None} else {old(slots)@[j]},
        decreases history.len()-k,
    {
        let ghost before=slots@;
        let t=history[k];
        let ghost project=|x:Entry<T>| x.token;
        let get=|x:&Entry<T>| ->(y:u64) ensures y==x.token, {x.token};
        let item=claim_batch(slots,t,get,Ghost(project));
        proof {
            assert forall|j:int|0<=j<old(slots).len() implies #[trigger] slots@[j]==
                if received(old(slots)@[j],j,history@,k+1) {None} else {old(slots)@[j]} by {
                let v=old(slots)@[j];
                if v.is_some() && v.unwrap().token==t && j==t as int%256 {
                    assert(history@[k as int]==v.unwrap().token);
                    assert(received(v,j,history@,k+1));
                } else if received(v,j,history@,k+1) {
                    let h=choose|h:int|0<=h<k+1 && #[trigger] history@[h]==v.unwrap().token;
                    assert(h<k);
                    assert(received(v,j,history@,k as int));
                }
            }
        }
        k+=1;
    }
}
}

verus! {
// Views of a frozen batch after an initial visible CQ scan, withdrawal
// and the later reaper pass. No marker may cover a partial submission.
fn frozen_batch<T,F:Fn(Entry<T>),G:Fn(Entry<T>)>(slots:&mut [Option<Entry<T>>],
    entered:bool,pending:usize,early:&[u64],late:&[u64],marker:bool,tail:F,dispose:G)
    ->(count:usize)
    requires forall|x:Entry<T>| #[trigger] tail.requires((x,)),
        forall|x:Entry<T>| #[trigger] dispose.requires((x,)),
    ensures final(slots).len()==old(slots).len(),
        forall|i:int|0<=i<old(slots).len() ==> #[trigger] final(slots)@[i]==
            if !entered || i>=consumed_prefix_spec(old(slots).len(),pending)
                || received(old(slots)@[i],i,early@,early.len() as int)
                || received(old(slots)@[i],i,late@,late.len() as int)
                || (marker && pending==0) {None} else {old(slots)@[i]},
        !entered || pending!=0 || !marker ==> count==0,
{
    let n=slots.len();
    let cut=frozen_cut(n,entered,pending);
    {
        let (prefix,_)=slots.split_at_mut(cut);
        consume_history(prefix,early);
    }
    assert forall|i:int|0<=i<n implies #[trigger] slots@[i]==
        if i<cut && received(old(slots)@[i],i,early@,early.len() as int)
        {None} else {old(slots)@[i]} by {}
    return_suffix(slots,cut,tail);
    let ghost after_early=slots@;
    let armed=entered && can_fence(n,cut,pending);
    let confirmed=armed && marker;
    let count;
    {
        let (prefix,_)=slots.split_at_mut(cut);
        consume_history(prefix,late);
        count=retire_prefix(prefix,confirmed,dispose);
    }
    assert forall|i:int|0<=i<n implies #[trigger] slots@[i]==
        if i>=cut || received(old(slots)@[i],i,early@,early.len() as int)
            || received(old(slots)@[i],i,late@,late.len() as int)
            || confirmed {None} else {old(slots)@[i]} by {
        if i<cut {
            assert(after_early[i]==if received(old(slots)@[i],i,early@,early.len() as int)
                {None} else {old(slots)@[i]});
        }
    }
    count
}
}

macro_rules! check_pending {
    (fn pending_prefix<T>($s:ident:&[Option<T>],$k:ident:usize)->bool {
        let mut $i:ident=0usize;
        while $index:ident<$end:ident $body:block
        false
    }) => {
        verus! {
            fn pending_prefix<T>($s:&[Option<T>],$k:usize)->(out:bool)
                requires $k<=$s.len(),
                ensures out <==> remaining($s@,$k as nat)>0,
            {
                proof { no_hidden($s@,$k as nat); }
                let mut $i=0usize;
                while $index<$end
                    invariant $i<=$k<=$s.len(),
                        remaining($s@,$k as nat)==0 <==>
                            forall|j:int|0<=j<$k ==> (#[trigger] $s@[j]).is_none(),
                        forall|j:int|0<=j<$i ==> (#[trigger] $s@[j]).is_none(),
                    decreases $k-$i,
                $body
                false
            }
        }
    };
}
pending_steps!(check_pending);

verus! {
proof fn suffix_removed<T>(v:Seq<Option<T>>,cut:nat)
    requires cut<=v.len(),forall|j:int|cut<=j<v.len() ==> (#[trigger] v[j]).is_none(),
    ensures remaining(v,v.len())==0 <==> remaining(v,cut)==0,
{
    no_hidden(v,v.len());
    no_hidden(v,cut);
    assert(remaining(v,cut)==0 ==> forall|j:int|0<=j<v.len() ==> (#[trigger] v[j]).is_none());
}
}

macro_rules! verify_debit {
    (fn debit<T>($x:ident:Option<T>,$n:ident:&mut usize)->Option<T> $body:block) => {
        verus! {
            fn debit<T>($x:Option<T>,$n:&mut usize)->(out:Option<T>)
                requires $x.is_some() ==> *old($n)>0,
                ensures out==$x,
                    *final($n) as int + (if out.is_some() {1int} else {0int}) == *old($n),
            $body
        }
    };
}
debit_steps!(verify_debit);

verus! {
proof fn subtract_claim<T>(v:Seq<Option<T>>,i:int,end:nat)
    requires 0<=i<v.len(),v[i].is_some(),end<=v.len(),
    ensures remaining(v.update(i,None),end)+(if i<end {1nat} else {0nat})==remaining(v,end),
    decreases end,
{
    if end>0 {
        subtract_claim(v,i,(end-1) as nat);
        assert(v.update(i,None)[end-1]==if i==end-1 {None} else {v[end-1]});
    }
}

// A CQE consumes an outstanding credit exactly when the full tag
// matches a live slot. Empty, stale and duplicate hits have no effect.
fn active_cqe<T>(slots:&mut [Option<Entry<T>>],token:u64,left:&mut usize)->(out:Option<Entry<T>>)
    requires *old(left)==remaining(old(slots)@,old(slots)@.len()),
    ensures *final(left)==remaining(final(slots)@,final(slots)@.len()),
        *final(left)==0 <==> forall|i:int|0<=i<final(slots).len() ==> (#[trigger] final(slots)@[i]).is_none(),
        claimed(old(slots)@,token,|x:Entry<T>|x.token,final(slots)@,out),
        *final(left) as int + (if out.is_some() {1int} else {0int}) == *old(left),
{
    let ghost project=|x:Entry<T>| x.token;
    let get=|x:&Entry<T>| ->(y:u64) ensures y==x.token, {x.token};
    let item=claim_batch(slots,token,get,Ghost(project));
    proof {
        if item.is_some() {
            let i=token as int%256;
            subtract_claim(old(slots)@,i,old(slots)@.len());
        }
        no_hidden(slots@,slots@.len());
    }
    debit(item,left)
}
}

verus! {
// Last preparation before a fatal submit. Cancellation and empty transfers
// consume no slot. The callback must bind a submitted owner to its input tag.
fn stage_and_freeze<T,P:FnOnce(u64)->Option<Entry<T>>,F:Fn(Entry<T>),G:Fn(Entry<T>)>(
    slots:&mut Vec<Option<Entry<T>>>, epoch:u64, prepare:P, Ghost(owner):Ghost<Option<T>>,
    entered:bool,pending:usize,early:&[u64],late:&[u64],marker:bool,tail:F,dispose:G)
    requires
        old(slots).len()<256,epoch<u64::MAX/256,
        forall|tag:u64| #[trigger] prepare.requires((tag,)),
        forall|tag:u64,val:Option<Entry<T>>| #[trigger] prepare.ensures((tag,),val)
            ==> val==if owner.is_some() {Some(Entry{token:tag,payload:owner.unwrap()})} else {None},
        forall|x:Entry<T>| #[trigger] tail.requires((x,)),
        forall|x:Entry<T>| #[trigger] dispose.requires((x,)),
    ensures
        final(slots).len()==old(slots).len()+if owner.is_some() {1int} else {0int},
        forall|j:int|0<=j<final(slots).len() ==> {
            let original=if j<old(slots).len() {old(slots)@[j]}
                else {Some(Entry{token:(epoch*256+j) as u64,payload:owner.unwrap()})};
            #[trigger] final(slots)@[j]==
                if !entered || j>=consumed_prefix_spec(final(slots).len(),pending)
                    || received(original,j,early@,early.len() as int)
                    || received(original,j,late@,late.len() as int)
                    || (marker && pending==0) {None} else {original}
        },
{
    let ok=stage_one(slots,epoch,prepare);
    assert(ok);
    let ghost n=old(slots).len() as int;
    let ghost tag=(epoch*256+n) as u64;
    assert(owner.is_some() ==> slots@[n]==Some(Entry{token:tag,payload:owner.unwrap()}));
    assert forall|i:int| 0<=i<n implies #[trigger] slots@[i]==old(slots)@[i] by {}
    frozen_batch(slots.as_mut_slice(),entered,pending,early,late,marker,tail,dispose);
}
}

verus! {
// One arbitrary active receipt and its replay. The kernel has already
// finished writing the selected image. Unmatched slots retain both rights.
fn reclaim_active<T>(slots:&mut [Option<Entry<FlightRight<T>>>],left:&mut usize,
    token:u64,Ghost(image):Ghost<Seq<T>>)->(out:Option<T>)
    requires size_of::<T>()>0,image.len()==old(slots).len(),
        *old(left)==remaining(old(slots)@,old(slots)@.len()),
        forall|j:int|0<=j<old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
            ==> holds(old(slots)@[j].unwrap().payload,image[j]),
    ensures
        *final(left)==remaining(final(slots)@,final(slots)@.len()),
        *final(left) as int+(if out.is_some() {1int} else {0int})==*old(left),
        {
            let i=token as int%256;
            let hit=i<old(slots).len() && old(slots)@[i].is_some()
                && old(slots)@[i].unwrap().token==token;
            &&& out==if hit {Some(image[i])} else {None}
            &&& final(slots)@==if hit {old(slots)@.update(i,None)} else {old(slots)@}
        },
        forall|j:int|0<=j<final(slots).len() && (#[trigger] final(slots)@[j]).is_some()
            ==> holds(final(slots)@[j].unwrap().payload,image[j]),
{
    let ghost i=token as int%256;
    let item=active_cqe(slots,token,left);
    let value=match item {
        Some(entry)=>Some(release_payload(entry.payload,Ghost(image[i]))),
        None=>None,
    };
    let ghost after=slots@;
    let replay=active_cqe(slots,token,left);
    assert(replay.is_none());
    assert(slots@==after);
    value
}
}

verus! {
proof fn full_debt<T>(v:Seq<Option<T>>,n:nat)
    requires n<=v.len(),forall|j:int|0<=j<n ==> (#[trigger] v[j]).is_some(),
    ensures remaining(v,n)==n,
    decreases n,
{
    if n>0 {full_debt(v,(n-1) as nat);}
}

// Prepare the last write in a compacted burst, then deliver its CQE
// before any earlier slot. Other images and permissions remain unchanged.
fn staged_write<T,P:FnOnce(u64)->Option<Entry<FlightRight<T>>>>(
    slots:&mut Vec<Option<Entry<FlightRight<T>>>>,epoch:u64,prepare:P,
    Ghost(image):Ghost<Seq<T>>)->(out:T)
    requires size_of::<T>()>0,old(slots).len()<256,epoch<u64::MAX/256,
        image.len()==old(slots).len()+1,
        forall|j:int|0<=j<old(slots).len() ==> (#[trigger] old(slots)@[j]).is_some()
            && holds(old(slots)@[j].unwrap().payload,image[j]),
        forall|tag:u64| #[trigger] prepare.requires((tag,)),
        forall|tag:u64,v:Option<Entry<FlightRight<T>>>| #[trigger] prepare.ensures((tag,),v)
            ==> v.is_some() && v.unwrap().token==tag && holds(v.unwrap().payload,image.last()),
    ensures out==image.last(),final(slots)@==old(slots)@.push(None),
{
    let n=slots.len();
    let ok=stage_one(slots,epoch,prepare);
    assert(ok);
    let token=epoch*256+n as u64;
    assert(token as int%256==n) by(nonlinear_arith)
        requires token==epoch*256+n,0<=n<256;
    assert(slots.len()==n+1);
    assert forall|j:int|0<=j<slots.len() implies (#[trigger] slots@[j]).is_some()
        && holds(slots@[j].unwrap().payload,image[j]) by {
        if j<n {assert(slots@[j]==old(slots)@[j]);}
    }
    proof {full_debt(slots@,slots@.len());}
    let mut left=slots.len();
    let value=reclaim_active(slots.as_mut_slice(),&mut left,token,Ghost(image));
    assert(left==n);
    assert(slots@ =~= old(slots)@.push(None));
    value.unwrap()
}
}

verus! {
// Even a callback with no callable input is admissible at exhaustion.
// It cannot take ownership of an untagged request.
fn no_tag_no_prepare<T,P:FnOnce(u64)->Option<T>>(
    slots:&mut Vec<Option<T>>, epoch:u64, prepare:P)
    requires epoch>=u64::MAX/256 || old(slots).len()>=256,
    ensures final(slots)@==old(slots)@,
{
    let ok=stage_one(slots,epoch,prepare);
    assert(!ok);
}
}

mod recovery_budget {
    include!("ring_settlement.rs");
    verus! {
    pub(super) fn unresolved<T>(slots:&[Option<T>])->(out:bool)
        ensures !out <==> forall|j:int|0<=j<slots.len() ==> (#[trigger] slots@[j]).is_none(),
    {
        observed::count(slots)!=0
    }

    // Count the live array in place. No second copy of a raw permission.
    pub(super) fn finish_scan<T>(capacity:usize,depth:usize,slots:&[Option<T>],exited:bool)
        ->(out:(usize,Option<usize>))
        requires 0<depth<=capacity,slots.len()<=depth,
        ensures out.0+(if out.1.is_some() {out.1.unwrap() as int} else {0int})==capacity,
            out.1.is_none() <==> exited &&
                (forall|j:int|0<=j<slots.len() ==> (#[trigger] slots@[j]).is_none()),
    {
        let mut free=capacity-depth;
        let mut charge=Some(depth);
        batch(&mut free,&mut charge,exited,slots,Ghost(0));
        (free,charge)
    }

    pub(super) fn settle_survivors<T>(capacity:usize,depth:usize,prev:&[Option<T>],
        live:&[Option<T>],exited:bool)->(out:(usize,Option<usize>))
        requires 0<depth<=capacity,prev.len()<=depth,live.len()==prev.len(),
            forall|i:int|0<=i<live.len() && (#[trigger] live@[i]).is_some()
                ==> prev@[i]==live@[i],
        ensures out.0+(if out.1.is_none() {0int} else {out.1.unwrap() as int})==capacity,
            out.1.is_none() <==> exited &&
                (forall|i:int|0<=i<live.len() ==> (#[trigger] live@[i]).is_none()),
    {
        rescan(capacity,depth,prev,live,false,exited)
    }
    }
}

verus! {
// Failed, duplicate or unrelated completions do not establish quiescence.
// Assume the queued NOP follows the same frozen prefix and the observed
// depth is the acquired SQ depth after its entry attempt.
spec fn drain_seen(events:Seq<(u64,i32)>,end:int)->bool {
    exists|i:int|0<=i<end && #[trigger] events[i]==(u64::MAX,0i32)
}

fn scan_marker(queued:bool,sq_depth:usize,events:&[(u64,i32)])->(confirmed:bool)
    ensures confirmed <==> queued && sq_depth==0 &&
        drain_seen(events@,events.len() as int),
{
    let prior=if queued {Marker::Queued} else {Marker::Absent};
    let armed=matches!(marker_state(prior,sq_depth),Marker::Armed);
    assert(armed==(queued && sq_depth==0));
    let mut i=0usize;
    let mut confirmed=false;
    while i<events.len()
        invariant i<=events.len(),confirmed==(armed && drain_seen(events@,i as int)),
        decreases events.len()-i,
    {
        let (tag,rc)=events[i];
        let result=if cfg!(negative_marker_control) {0i32} else {rc};
        if observe_marker(&mut confirmed,armed,tag,result) {
            assert(events@[i as int]==(u64::MAX,0i32));
        }
        proof {
            if armed && drain_seen(events@,i+1) {
                let j=choose|j:int|0<=j<i+1 && #[trigger] events@[j]==(u64::MAX,0i32);
                if j<i {assert(drain_seen(events@,i as int));}
                else {assert(j==i);}
            }
            if confirmed {assert(drain_seen(events@,i+1));}
        }
        i+=1;
    }
    confirmed
}

// Verification-only buffer. Feed the same CQE sequence to the data
// matcher and drain scan. The reserved marker tag cannot match a flight.
spec fn tags(events:Seq<(u64,i32)>)->Seq<u64> {
    Seq::new(events.len(),|i:int|events[i].0)
}

fn project_tags(events:&[(u64,i32)])->(out:Vec<u64>)
    ensures out@==tags(events@),
{
    let mut out=Vec::new();
    let mut i=0usize;
    while i<events.len()
        invariant i==out.len(),i<=events.len(),
            forall|j:int|0<=j<i ==> #[trigger] out@[j]==events@[j].0,
        decreases events.len()-i,
    {
        let (tag,_)=events[i];
        let value=if cfg!(forget_tag_control) {u64::MAX} else {tag};
        out.push(value);
        assert(out@[i as int]==events@[i as int].0);
        i+=1;
    }
    assert(out@ =~= tags(events@));
    out
}

// A prior snapshot is a verification witness. Derive its relation to
// the final scan from the actual frozen cut, claims and drain.
fn frozen_charge<T,F:Fn(Entry<T>),G:Fn(Entry<T>)>(slots:&mut [Option<Entry<T>>],
    entered:bool,pending:usize,early:&[u64],queued:bool,sq_depth:usize,
    events:&[(u64,i32)],tail:F,dispose:G,
    capacity:usize,depth:usize,exited:bool,prev:&[Option<Entry<T>>])->(refunded:bool)
    requires forall|x:Entry<T>| #[trigger] tail.requires((x,)),
        forall|x:Entry<T>| #[trigger] dispose.requires((x,)),
        forall|j:int|0<=j<prev.len() && (#[trigger] prev@[j]).is_some()
            ==> prev@[j].unwrap().token<u64::MAX,
        old(slots)@==prev@,prev.len()<=depth,0<depth<=capacity,
    ensures refunded <==> exited && (forall|i:int|0<=i<prev.len() ==>
            (#[trigger] prev@[i]).is_none() || !entered ||
            i>=consumed_prefix_spec(prev.len(),pending) ||
            received(prev@[i],i,early@,early.len() as int) ||
            received(prev@[i],i,tags(events@),events.len() as int) || (queued && sq_depth==0 && pending==0 &&
                drain_seen(events@,events.len() as int))),
{
    let late=project_tags(events);
    let marker=scan_marker(queued,sq_depth,events);
    frozen_batch(slots,entered,pending,early,late.as_slice(),marker,tail,dispose);
    assert forall|i:int|0<=i<slots.len() && (#[trigger] slots@[i]).is_some()
        implies prev@[i]==slots@[i] by {}
    let (_free,charge)=recovery_budget::settle_survivors(capacity,depth,prev,slots,exited);
    let refunded=if cfg!(drain_exit_control) {exited} else {charge.is_none()};
    assert(refunded==charge.is_none());
    proof {
    if refunded {
        assert forall|i:int|0<=i<prev.len() implies
            (#[trigger] prev@[i]).is_none() || !entered ||
            i>=consumed_prefix_spec(prev.len(),pending) ||
            received(prev@[i],i,early@,early.len() as int) ||
            received(prev@[i],i,tags(events@),events.len() as int) || (queued && sq_depth==0 && pending==0 &&
                drain_seen(events@,events.len() as int)) by {
            assert(slots@[i].is_none());
        }
    } else if exited && (forall|i:int|0<=i<prev.len() ==>
            (#[trigger] prev@[i]).is_none() || !entered ||
            i>=consumed_prefix_spec(prev.len(),pending) ||
            received(prev@[i],i,early@,early.len() as int) ||
            received(prev@[i],i,tags(events@),events.len() as int) || (queued && sq_depth==0 && pending==0 &&
                drain_seen(events@,events.len() as int))) {
        assert forall|i:int|0<=i<slots.len() implies (#[trigger] slots@[i]).is_none() by {
            let original=prev@[i];
            assert(original.is_none() || !entered ||
                i>=consumed_prefix_spec(prev.len(),pending) ||
                received(original,i,early@,early.len() as int) ||
                received(original,i,tags(events@),events.len() as int) || (queued && sq_depth==0 && pending==0 &&
                drain_seen(events@,events.len() as int)));
        }
        assert(false);
    }
    }
    refunded
}
}

verus! {
struct Window {
    armed:bool,
    events:Vec<(u64,i32)>,
}

spec fn accounted<T>(entry:Option<Entry<T>>,i:int,pending:usize,
    windows:Seq<Window>,n:nat)->bool
    recommends n<=windows.len(),
    decreases n,
{
    if n==0 {false} else {
        let w=windows[n-1];
        accounted(entry,i,pending,windows,(n-1) as nat)
        || received(entry,i,tags(w.events@),w.events.len() as int)
        || (pending==0 && w.armed && drain_seen(w.events@,w.events.len() as int))
    }
}

// One pass in CQ order, including the suffix after a successful marker.
// The entry claim is the ownership-changing part of complete.
fn dispatch_window<T,F:Fn(Entry<T>)>(slots:&mut [Option<Entry<T>>],armed:bool,events:&[(u64,i32)],dispose:F)
    ->(out:(bool,usize))
    requires forall|j:int|0<=j<old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
        ==> dispose.requires((old(slots)@[j].unwrap(),)),
        forall|j:int|0<=j<old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
        ==> old(slots)@[j].unwrap().token<u64::MAX,
    ensures out.1 as int+remaining(final(slots)@,final(slots)@.len())==remaining(old(slots)@,old(slots)@.len()),
        out.0==(armed && drain_seen(events@,events.len() as int)),
        final(slots).len()==old(slots).len(),
        forall|j:int|0<=j<old(slots).len() ==> #[trigger] final(slots)@[j]==
            if received(old(slots)@[j],j,tags(events@),events.len() as int) {None} else {old(slots)@[j]},
{
    let ghost ids=tags(events@);
    let mut confirmed=false;
    let mut delivered=0usize;
    let mut k=0usize;
    while k<events.len()
        invariant k<=events.len(),slots.len()==old(slots).len(),
            confirmed==(armed && drain_seen(events@,k as int)),
            delivered<=k,
            forall|j:int|0<=j<old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
                ==> dispose.requires((old(slots)@[j].unwrap(),)),
            delivered as int+remaining(slots@,slots@.len())==remaining(old(slots)@,old(slots)@.len()),
            ids==tags(events@),
            forall|j:int|0<=j<old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
                ==> old(slots)@[j].unwrap().token<u64::MAX,
            forall|j:int|0<=j<old(slots).len() ==> #[trigger] slots@[j]==
                if received(old(slots)@[j],j,ids,k as int) {None} else {old(slots)@[j]},
        decreases events.len()-k,
    {
        let ghost before=slots@;
        let (tag,rc)=events[k];
        assert(ids[k as int]==tag);
        let seen=observe_marker(&mut confirmed,armed,tag,rc);
        let skip=if cfg!(skip_after_marker_control) {confirmed} else {seen};
        assert(!skip || tag==u64::MAX);
        if !skip {
            let ghost project=|x:Entry<T>| x.token;
            let get=|x:&Entry<T>| ->(y:u64) ensures y==x.token, {x.token};
            let item=claim_batch(slots,tag,get,Ghost(project));
            if let Some(entry)=item {
                proof {
                    let j=tag as int%256;
                    subtract_claim(before,j,before.len());
                    assert(old(slots)@[j]==Some(entry));
                }
                dispose(entry);
                delivered+=1;
            }
        }
        proof {
            if armed && drain_seen(events@,k+1) {
                let h=choose|h:int|0<=h<k+1 && #[trigger] events@[h]==(u64::MAX,0i32);
                if h<k {assert(drain_seen(events@,k as int));}
                else {assert(h==k);}
            }
            if confirmed {assert(drain_seen(events@,k+1));}
            assert forall|j:int|0<=j<old(slots).len() implies #[trigger] slots@[j]==
                if received(old(slots)@[j],j,ids,k+1) {None} else {old(slots)@[j]} by {
                let v=old(slots)@[j];
                if v.is_some() && v.unwrap().token==tag && j==tag as int%256 {
                    assert(!skip);
                    assert(received(v,j,ids,k+1));
                } else if received(v,j,ids,k+1) {
                    let h=choose|h:int|0<=h<k+1 && #[trigger] ids[h]==v.unwrap().token;
                    assert(h<k);
                    assert(received(v,j,ids,k as int));
                }
            }
        }
        k+=1;
    }
    (confirmed,delivered)
}

// Start after withdrawal of the unentered suffix. The empty suffix
// may still be present. The charge is still for the original ring depth.
fn reaper_windows<T>(slots:&mut [Option<Entry<T>>],prev:&[Option<Entry<T>>],
    pending:usize,windows:&Vec<Window>,capacity:usize,depth:usize,exited:bool)
    ->(refunded:bool)
    requires old(slots).len()==prev.len(),prev.len()<=depth,0<depth<=capacity,
        forall|j:int|0<=j<prev.len() && (#[trigger] old(slots)@[j]).is_some()
            ==> old(slots)@[j]==prev@[j],
        forall|j:int|0<=j<prev.len() && (#[trigger] prev@[j]).is_some()
            ==> prev@[j].unwrap().token<u64::MAX,
    ensures final(slots).len()==prev.len(),
        forall|j:int|0<=j<prev.len() ==> #[trigger] final(slots)@[j]==
            if accounted(old(slots)@[j],j,pending,windows@,windows.len() as nat)
            {None} else {old(slots)@[j]},
        refunded <==> exited &&
            (forall|j:int|0<=j<prev.len() ==> (#[trigger] final(slots)@[j]).is_none()),
{
    let mut i=0usize;
    while i<windows.len()
        invariant i<=windows.len(),slots.len()==prev.len(),old(slots).len()==prev.len(),
            forall|j:int|0<=j<prev.len() && (#[trigger] old(slots)@[j]).is_some()
                ==> old(slots)@[j]==prev@[j],
            forall|j:int|0<=j<prev.len() && (#[trigger] prev@[j]).is_some()
                ==> prev@[j].unwrap().token<u64::MAX,
            forall|j:int|0<=j<prev.len() ==> #[trigger] slots@[j]==
                if accounted(old(slots)@[j],j,pending,windows@,i as nat)
                {None} else {old(slots)@[j]},
        decreases windows.len()-i,
    {
        let ghost before=slots@;
        let w=&windows[i];
        let ghost ids=tags(w.events@);
        assert forall|j:int|0<=j<prev.len() && (#[trigger] slots@[j]).is_some()
            implies slots@[j].unwrap().token<u64::MAX by {
            assert(old(slots)@[j]==prev@[j]);
        }
        let (success,delivered)=dispatch_window(slots,w.armed,w.events.as_slice(),|_x:Entry<T>| {});
        let retire=success && (pending==0 || cfg!(partial_reap_control));
        assert(!retire || pending==0);
        let ghost after=slots@;
        let dispose=|_x:Entry<T>| {};
        let retired=retire_prefix(slots,retire,dispose);
        proof {
            no_hidden(slots@,slots@.len());
            let reported=if cfg!(charge_receipt_twice) {retired as int+delivered} else {retired as int};
            assert(reported+delivered+remaining(slots@,slots@.len())==remaining(before,before.len()));
        }
        assert forall|j:int|0<=j<prev.len() implies #[trigger] slots@[j]==
            if accounted(old(slots)@[j],j,pending,windows@,(i+1) as nat)
            {None} else {old(slots)@[j]} by {
            let v=old(slots)@[j];
            if accounted(v,j,pending,windows@,i as nat) {
                assert(before[j].is_none());
                assert(after[j].is_none());
            } else {
                assert(before[j]==v);
                assert(after[j]==if received(v,j,ids,w.events.len() as int) {None} else {v});
            }
        }
        i+=1;
    }
    assert forall|j:int|0<=j<prev.len() && (#[trigger] slots@[j]).is_some()
        implies prev@[j]==slots@[j] by {}
    let (_,charge)=recovery_budget::settle_survivors(capacity,depth,prev,slots,exited);
    charge.is_none()
}
}

verus! {
fn freeze_to_exit<T,F:Fn(Entry<T>)>(slots:&mut [Option<Entry<T>>],
    prev:&[Option<Entry<T>>],entered:bool,pending:usize,early:&[u64],tail:F,
    windows:&Vec<Window>,capacity:usize,depth:usize,exited:bool)->(refund:bool)
    requires old(slots)@==prev@,prev.len()<=depth,0<depth<=capacity,
        forall|x:Entry<T>| #[trigger] tail.requires((x,)),
        forall|j:int|0<=j<prev.len() && (#[trigger] prev@[j]).is_some()
            ==> prev@[j].unwrap().token<u64::MAX,
    ensures final(slots).len()==prev.len(),
        forall|j:int|0<=j<prev.len() ==> #[trigger] final(slots)@[j]==
            if !entered || j>=consumed_prefix_spec(prev.len(),pending)
                || received(prev@[j],j,early@,early.len() as int)
                || accounted(prev@[j],j,pending,windows@,windows.len() as nat)
                {None} else {prev@[j]},
        refund <==> exited &&
            (forall|j:int|0<=j<prev.len() ==> (#[trigger] final(slots)@[j]).is_none()),
{
    let empty=Vec::<u64>::new();
    let dispose=|_x:Entry<T>| {};
    frozen_batch(slots,entered,pending,early,empty.as_slice(),false,tail,dispose);
    assert forall|j:int|0<=j<prev.len() && (#[trigger] slots@[j]).is_some()
        implies prev@[j]==slots@[j] by {}
    let ghost survivors=slots@;
    let exit=if cfg!(premature_refund_control) {true} else {exited};
    let refund=reaper_windows(slots,prev,pending,windows,capacity,depth,exit);
    assert(!refund || exited);
    assert forall|j:int|0<=j<prev.len() implies #[trigger] slots@[j]==
        if !entered || j>=consumed_prefix_spec(prev.len(),pending)
            || received(prev@[j],j,early@,early.len() as int)
            || accounted(prev@[j],j,pending,windows@,windows.len() as nat)
            {None} else {prev@[j]} by {
        assert(!received(prev@[j],j,empty@,0));
        if survivors[j].is_none() {assert(slots@[j].is_none());}
        else {assert(survivors[j]==prev@[j]);}
    }
    refund
}
}

// At the disconnected write cut each live slot still owns the allocation
// and the kernel has no right to modify its initial image. A matching
// receipt or the confirmed fence ends the borrow before deallocation.
verus! {
spec fn releasable<T>(x:Entry<FlightRight<T>>)->bool {
    holds(x.payload,x.payload.bytes@.value()) && size_of::<T>()>0
}

fn reclaim_terminal<T>(x:Entry<FlightRight<T>>)
    requires releasable(x),
{
    let ghost value=x.payload.bytes@.value();
    let released=release_payload(x.payload,Ghost(value));
    assert(released==value);
}

fn disconnected_window<T>(slots:&mut [Option<Entry<FlightRight<T>>>],
    total:usize,pending:usize,pushed:bool,after_enter:usize,
    events:&[(u64,i32)],Ghost(image):Ghost<Seq<T>>)->(out:(usize,usize))
    requires size_of::<T>()>0,image.len()==old(slots).len(),
        forall|j:int|0<=j<old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
            ==> old(slots)@[j].unwrap().token<u64::MAX
                && holds(old(slots)@[j].unwrap().payload,image[j]),
    ensures final(slots).len()==old(slots).len(),
        out.0 as int+out.1+remaining(final(slots)@,final(slots)@.len())
            ==remaining(old(slots)@,old(slots)@.len()),
        forall|j:int|0<=j<old(slots).len() ==> #[trigger] final(slots)@[j]==
            if (total==old(slots).len() && pending==0 && pushed && after_enter==0
                && drain_seen(events@,events.len() as int))
                || received(old(slots)@[j],j,tags(events@),events.len() as int)
            {None} else {old(slots)@[j]},
        forall|j:int|0<=j<final(slots).len() && (#[trigger] final(slots)@[j]).is_some()
            ==> holds(final(slots)@[j].unwrap().payload,image[j]),
{
    let queued=can_fence(total,slots.len(),pending) && pushed;
    let prior=if queued {Marker::Queued} else {Marker::Absent};
    let armed=matches!(marker_state(prior,after_enter),Marker::Armed);
    assert(armed==(total==slots.len() && pending==0 && pushed && after_enter==0));
    let finish=|x:Entry<FlightRight<T>>| requires releasable(x), {reclaim_terminal(x)};
    assert forall|j:int|0<=j<slots.len() && (#[trigger] slots@[j]).is_some()
        implies finish.requires((slots@[j].unwrap(),)) by {
        assert(releasable(slots@[j].unwrap()));
    }
    let (success,delivered)=dispatch_window(slots,armed,events,finish);
    let drain=|x:Entry<FlightRight<T>>| requires releasable(x), {reclaim_terminal(x)};
    assert forall|j:int|0<=j<slots.len() && (#[trigger] slots@[j]).is_some()
        implies drain.requires((slots@[j].unwrap(),)) by {
        assert(slots@[j]==old(slots)@[j]);
        assert(releasable(slots@[j].unwrap()));
    }
    let confirmed=if cfg!(armed_is_terminal_control) {armed} else {success};
    assert(!confirmed || success);
    let retired=retire_prefix(slots,confirmed,drain);
    proof { no_hidden(slots@,slots@.len()); }
    (delivered,retired)
}
}

verus! {
struct PhysicalScan {
    sq_depth:usize,
    backup_push:bool,
    backup_before:usize,
    backup_depth:usize,
    events:Vec<(u64,i32)>,
}

// One queued drain, possibly interrupted across several scans.
// Once armed, further SQ observations cannot revoke the original fence.
fn disconnected_history<T>(slots:&mut [Option<Entry<FlightRight<T>>>],
    total:usize,pending:usize,pushed:bool,passes:&Vec<PhysicalScan>,
    capacity:usize,depth:usize,exited:bool,Ghost(image):Ghost<Seq<T>>)
    ->(out:(usize,Option<usize>))
    requires size_of::<T>()>0,image.len()==old(slots).len(),
        old(slots).len()<=total<=depth,0<depth<=capacity,
        forall|j:int|0<=j<old(slots).len() && (#[trigger] old(slots)@[j]).is_some()
            ==> old(slots)@[j].unwrap().token<u64::MAX
                && holds(old(slots)@[j].unwrap().payload,image[j]),
    ensures final(slots).len()==old(slots).len(),
        forall|j:int|0<=j<final(slots).len() && (#[trigger] final(slots)@[j]).is_some()
            ==> final(slots)@[j]==old(slots)@[j]
                && holds(final(slots)@[j].unwrap().payload,image[j]),
        out.0+(if out.1.is_some() {out.1.unwrap() as int} else {0int})==capacity,
        out.1.is_none() <==> exited &&
            (forall|j:int|0<=j<final(slots).len() ==> (#[trigger] final(slots)@[j]).is_none()),
{
    let eligible=can_fence(total,slots.len(),pending) && pushed;
    let mut state=if eligible {Marker::Queued} else {Marker::Absent};
    let mut i=0usize;
    let ghost mut released=0nat;
    let mut backup=Marker::Absent;
    let mut scans=5u8;
    let ghost mut charged=0nat;
    let ghost mut attempted=false;
    while i<passes.len()
        invariant i<=passes.len(),slots.len()==old(slots).len(),
            size_of::<T>()>0,image.len()==slots.len(),
            scans+charged==5,attempted==(scans==0),
            backup!=Marker::Absent ==> state==Marker::Armed && attempted,
            state!=Marker::Absent ==> total==slots.len() && pending==0 && pushed,
            released+remaining(slots@,slots@.len())==remaining(old(slots)@,old(slots)@.len()),
            forall|j:int|0<=j<slots.len() && (#[trigger] slots@[j]).is_some()
                ==> slots@[j]==old(slots)@[j] && slots@[j].unwrap().token<u64::MAX
                    && holds(slots@[j].unwrap().payload,image[j]),
        decreases passes.len()-i,
    {
        let w=&passes[i];
        let prior=state;
        let live=!matches!(prior,Marker::Absent);
        let depth_seen=if matches!(prior,Marker::Armed) {0usize} else {w.sq_depth};
        state=marker_state(prior,w.sq_depth);
        assert((state==Marker::Armed)==(live && depth_seen==0));
        let ghost prev=slots@;
        let (data,bulk)=disconnected_window(slots,total,pending,live,depth_seen,
            w.events.as_slice(),Ghost(image));
        proof {
            released=released+data as nat+bulk as nat;
            assert forall|j:int|0<=j<slots.len() && (#[trigger] slots@[j]).is_some()
                implies slots@[j]==old(slots)@[j] && slots@[j].unwrap().token<u64::MAX by {
                assert(slots@[j]==prev[j]);
            }
        }
        if recovery_budget::unresolved(slots) {
            let old_left=scans;
            let queued=backup;
            let armed=matches!(state,Marker::Armed);
            if cfg!(early_backup_control) && armed && scans==5 {scans=4;}
            let issue=|kind:Marker| ->(out:Marker)
                ensures kind==Marker::Absent && !w.backup_push ==> out==Marker::Absent,
            {
                if matches!(kind,Marker::Absent) && !w.backup_push {Marker::Absent}
                else {advance_marker(Marker::Queued,w.backup_before,|| w.backup_depth)}
            };
            backup=backup_step(state,queued,&mut scans,issue);
            proof {
                if armed && old_left>0 {charged=charged+1;}
                assert(scans+charged==5);
                if armed && old_left==1 {
                    assert(!attempted && queued==Marker::Absent);
                    attempted=true;
                    assert(!w.backup_push ==> backup==Marker::Absent);
                }
                if queued==Marker::Armed {assert(backup==Marker::Armed);}
            }
        }
        i+=1;
    }
    let done=if cfg!(scan_equals_exit_control) {true} else {exited};
    let result=recovery_budget::finish_scan(capacity,depth,slots,done);
    assert(result.1.is_some() || exited);
    result
}
}
