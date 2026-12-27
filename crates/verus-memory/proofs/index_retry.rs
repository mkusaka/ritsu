// Every environment step summarizes the successful updates between two
// observations. We allow arbitrary live slot partitions, including a
// recycled slot with the same byte ID. The final iteration is quiet.
include!("transport_close.rs");
verus! {
type SlotState=(u8,Map<u8,Phase>);
spec fn states(words:Seq<[u8;8]>,views:Seq<SlotState>)->bool {
    &&& words.len()==views.len()
    &&& words.len()>0
    &&& forall|i:int| 0<=i<words.len() ==> live_word(views[i].0,#[trigger] words[i],views[i].1)
}
spec fn target(i:int,n:nat)->int { if i+1<n {i+1} else {i} }

fn claim_until_quiet(
    cell:&PAtomicU64,Tracked(p):Tracked<&mut PermissionU64>,
    words:&Vec<[u8;8]>,Ghost(views):Ghost<Seq<SlotState>>,steal:bool,oldest:bool,
)->(out:(usize,Option<u8>))
    requires states(words@,views),old(p).id()==cell.id(),old(p).value()==encoded(words@[0]),
    ensures final(p).id()==cell.id(),out.0<words.len(),
        forall|k:int| 0<=k<out.0 ==> #[trigger] words@[k]!=words@[k+1],
        ({
            let i=out.0 as int;
            let j=target(i,words@.len());
            let v=views[j];
            match out.1 {
                None=>final(p).value()==encoded(words@[j]) &&
                    (if steal || oldest {blocked(words@[i])} else {len(words@[i])==0}),
                Some(id)=>words@[i]==words@[j] && id<7 && v.1[id]==Phase::Published
                    && exists|after:[u8;8]| #[trigger] encoded(after)==final(p).value()
                        && live_word(v.0,after,v.1.insert(id,Phase::Claimed))
                        && (if oldest {matched_oldest(words@[j],after,id)} else {matched(words@[j],after,id,steal)}),
            }
        }),
{
    let mut current=cell.load(Tracked(&*p));
    let mut i=0usize;
    loop
        invariant states(words@,views),i<words.len(),p.id()==cell.id(),
            p.value()==current,current==encoded(words@[i as int]),
            forall|k:int|0<=k<i ==> #[trigger] words@[k]!=words@[k+1],
        decreases words.len()-i,
    {
        let seen=snapshot(current);
        proof {injective(seen,words@[i as int]);}
        let j=if i+1<words.len() {i+1} else {i};
        let now=words[j];
        let ghost v=views[j as int];
        if i<j {
            // A single swap stands for the net interference, not a
            // production store to the queue.
            let _=cell.swap(Tracked(&mut *p),u64_from_le_bytes(&now));
        }
        let attempt=if oldest {
            oldest_attempt(cell,Tracked(&mut *p),seen,Ghost(now),Ghost(v.0),Ghost(v.1))
        } else {
            claim_attempt(cell,Tracked(&mut *p),seen,steal,Ghost(now),Ghost(v.0),Ghost(v.1))
        };
        if let Some(answer)=refresh_word!(current,attempt) {
            return (i,answer);
        }
        assert(current==encoded(now));
        assert(words@[i as int]!=words@[j as int]);
        i+=1;
    }
}
}

verus! {
// Publication retains its initialized slot through every failed CAS.
// Closure is monotone. If a publisher loses to close, its own payload
// remains available for return to the caller.
spec fn stable(words:Seq<[u8;8]>,views:Seq<SlotState>,id:u8,seal:bool)->bool {
    &&& states(words,views)
    &&& forall |k:int,j:int| 0<=k<=j<words.len() && j==k+1 && closed(#[trigger] words[k]) ==>
        closed(#[trigger] words[j])
    &&& !seal ==> id<7 && forall|k:int|0<=k<views.len()==>
        #[trigger] views[k].1[id]==Phase::Initialized
}

spec fn submission(seen:[u8;8],now:[u8;8],v:SlotState,id:u8,local:bool,seal:bool,ok:bool,value:u64)->bool {
    if !ok {
        &&& closed(seen) && closed(now)
        &&& value==encoded(now)
        &&& !seal ==> live_word(v.0,now,v.1.insert(id,Phase::Returned))
    } else {
        &&& seen==now && !closed(seen)
        &&& seal ==> exists|after:[u8;8]| #[trigger] encoded(after)==value
            && live_word(v.0,after,v.1) && closed(after) && ids(after)==ids(now)
        &&& !seal ==> exists|after:[u8;8]| #[trigger] encoded(after)==value
            && live_word(v.0,after,v.1.insert(id,Phase::Published))
            && !closed(after) && (local || !blocked(after))
            && contents(after)==contents(now).push(if local {(id+128) as u8} else {id})
            && len(after)==len(now)+1
    }
}
#[verifier::spinoff_prover]
fn publish_or_close_until_quiet(
    cell:&PAtomicU64,Tracked(p):Tracked<&mut PermissionU64>,
    words:&Vec<[u8;8]>,Ghost(views):Ghost<Seq<SlotState>>,id:u8,local:bool,seal:bool,
)->(out:(usize,bool))
    requires stable(words@,views,id,seal),old(p).id()==cell.id(),old(p).value()==encoded(words@[0]),
    ensures final(p).id()==cell.id(),out.0<words.len(),
        forall|k:int|0<=k<out.0 ==> #[trigger] words@[k]!=words@[k+1],
        submission(words@[out.0 as int],words@[target(out.0 as int,words@.len())],
            views[target(out.0 as int,words@.len())],id,local,seal,out.1,final(p).value()),
{
    let mut current=cell.load(Tracked(&*p));
    let mut i=0usize;
    loop
        invariant stable(words@,views,id,seal),i<words.len(),p.id()==cell.id(),
            p.value()==current,current==encoded(words@[i as int]),
            forall|k:int|0<=k<i ==> #[trigger] words@[k]!=words@[k+1],
        decreases words.len()-i,
    {
        let seen=snapshot(current);
        proof {injective(seen,words@[i as int]);}
        let j=if i+1<words.len() {i+1} else {i};
        let now=words[j];
        let ghost v=views[j as int];
        let ghost previous=views[i as int];
        if i<j {
            let _=cell.swap(Tracked(&mut *p),u64_from_le_bytes(&now));
        }
        assert(live_word(previous.0,seen,previous.1));
        assert(live_word(v.0,now,v.1));
        assert(closed(seen) ==> closed(now));
        assert(!seal ==> previous.1[id]==Phase::Initialized && v.1[id]==Phase::Initialized);
        let attempt=if seal {
            close_attempt(cell,Tracked(&mut *p),seen,Ghost(previous),Ghost(now),Ghost(v.0),Ghost(v.1))
        } else {
            publish_attempt(cell,Tracked(&mut *p),seen,id,local,Ghost(previous),Ghost(now),Ghost(v.0),Ghost(v.1))
        };
        if let Some(answer)=refresh_word!(current,attempt) {
            return (i,answer);
        }
        assert(current==encoded(now));
        assert(words@[i as int]!=words@[j as int]);
        i+=1;
    }
}
}

verus! {
type MaskView=([u8;8],Map<u8,Phase>);
spec fn masks_ok(words:Seq<u8>,views:Seq<MaskView>)->bool {
    &&& words.len()>0
    &&& words.len()==views.len()
    &&& forall|i:int|0<=i<words.len() ==> live_word(low(#[trigger] words[i]),views[i].0,views[i].1)
    &&& forall|i:int|0<=i && i+1<words.len() && #[trigger] words[i]>=128 ==> words[i+1]>=128
}

// One speculative mask observation per iteration. A successful CAS
// acts on the latest ownership partition, even across mask ABA.
#[verifier::spinoff_prover]
fn reserve_until_quiet(
    cell:&PAtomicU8,Tracked(p):Tracked<&mut PermissionU8>,
    words:&Vec<u8>,Ghost(views):Ghost<Seq<MaskView>>,
)->(out:(usize,Option<u8>))
    requires masks_ok(words@,views),old(p).id()==cell.id(),old(p).value()==words@[0],
    ensures final(p).id()==cell.id(),out.0<words.len(),
        forall|k:int|0<=k<out.0 ==> #[trigger] words@[k]!=words@[k+1] && 0<words@[k]<128,
        ({
            let i=out.0 as int;
            let j=target(i,words@.len());
            let v=views[j];
            match out.1 {
                None=>(words@[i]==0 || words@[i]>=128) && final(p).value()==words@[j],
                Some(id)=>words@[i]==words@[j] && 0<words@[j]<128 && id<7
                    && id==choose_slot(words@[j]).0 && final(p).value()==choose_slot(words@[j]).1
                    && v.1[id]==Phase::Free
                    && live_word(final(p).value(),v.0,v.1.insert(id,Phase::Reserved)),
            }
        }),
{
    let mut current=cell.load(Tracked(&*p));
    let mut i=0usize;
    loop
        invariant masks_ok(words@,views),i<words.len(),p.id()==cell.id(),
            p.value()==current,current==words@[i as int],
            forall|k:int|0<=k<i ==> #[trigger] words@[k]!=words@[k+1] && 0<words@[k]<128,
        decreases words.len()-i,
    {
        let j=if i+1<words.len() {i+1} else {i};
        let now=words[j];
        let ghost v=views[j as int];
        if i<j {
            // Summarize intervening successful writes, as in claim_until_quiet.
            let _=cell.swap(Tracked(&mut *p),now);
        }
        assert(current>=128 ==> now>=128);
        assert(live_word(low(now),v.0,v.1));
        proof {projection_mask(now,0);}
        let attempt=if now>=128 {
            rejected_reservation(cell,Tracked(&mut *p),current)
        } else {
            reserve_attempt(cell,Tracked(&mut *p),current,Ghost(v.0),Ghost(v.1))
        };
        if let Some(answer)=refresh_word!(current,attempt) {
            return (i,answer);
        }
        assert(current==now);
        assert(0<words@[i as int]<128);
        assert(words@[i as int]!=words@[j as int]);
        i+=1;
    }
}
}
