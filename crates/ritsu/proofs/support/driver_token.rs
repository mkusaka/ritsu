// scripts/driver-token.py inserts the production operations.
// One modification order. Callers publish before notify.
use vstd::prelude::*;
fn main() {}

verus! {
// CONSTANTS

// The owner sleeps until the next deadline. `kernel` is when the timerfd goes
// off. An old expiration was at most `now`. One that is still ahead and early
// enough stays, which costs one early return.
fn alarm(set:&mut Option<u64>,kernel:&mut Option<u64>,due:u64,now:u64)
    requires now<due,*old(set)==*old(kernel),
    ensures *final(set)==*final(kernel),
        final(kernel).is_some(),now<final(kernel).unwrap()<=due,
        old(kernel).is_some() && now<old(kernel).unwrap()<=due ==> *final(kernel)==*old(kernel),
        *final(kernel)==*old(kernel) || *final(kernel)==Some(due),
{
    // ALARM
}

fn filter_mark(input:u64,low:u64,step:usize,words:usize)->(out:u64)
    requires 0<words,step<=words,
    ensures out==if step==0 {input & !low}
        else if step==words {input & low} else {input},
{
    let mut bits=input;
    // FILTER_MARK
    bits
}

spec fn set_bit(bits:u64,k:u64)->bool { (bits >> k) & 1u64==1u64 }

// An observation of one selected word. The caller proves that padding
// bits are clear, including on the last partial word.
fn first_mark(index:usize,bits:u64,queues:usize)->(out:Option<usize>)
    requires index as int*64<queues,
        forall|k:u64| k<64 && #[trigger] set_bit(bits,k) ==> index as int*64+k<queues,
    ensures out.is_some()==(bits!=0),
        out.is_some() ==> ({
            let i=out.unwrap();
            &&& index as int*64<=i<index as int*64+64 && i<queues
            &&& set_bit(bits,(i-index as int*64) as u64)
            &&& forall|j:u64| #[trigger] set_bit(bits,j) && j<64 ==> i<=index as int*64+j
        }),
{
    if bits==0 {return None;}
    let offset=bits.trailing_zeros();
    proof {
        vstd::std_specs::bits::axiom_u64_trailing_zeros(bits);
        assert(offset<64);
        assert(set_bit(bits,offset as u64));
        assert(index as int*64+offset<queues);
        assert forall|j:u64| #[trigger] set_bit(bits,j) && j<64 implies offset<=j by {
            if j<offset {assert((bits>>j)&1u64==0u64);}
        }
    }
    // SELECT_MARK
}

spec fn distance(from:usize,target:usize,count:usize)->int {
    if from<=target {target-from} else {count-from+target}
}

// One iteration of Inbox::pop. For an unremoved target, every earlier
// marked lane skipped or visited consumes at least one unit of distance.
fn visit_mark(from:usize,shard:usize,target:usize,count:usize)->(next:usize)
    requires from<count,shard<count,target<count,shard!=target,
        distance(from,shard,count)<=distance(from,target,count),
    ensures next<count,0<=distance(next,target,count)<distance(from,target,count),
        distance(next,target,count)+1+distance(from,shard,count)==distance(from,target,count),
{
    // ADVANCE_MARK
}

proof fn upper_bit(bits:u64,start:u64,k:u64,low:u64)
    requires start<64,k<64,low==sub(1u64<<start,1u64),
    ensures set_bit(bits & !low,k)==(start<=k && set_bit(bits,k)),
{
    assert(((bits & !low)>>k)&1u64==1u64 <==> start<=k && (bits>>k)&1u64==1u64)
        by(bit_vector) requires start<64,k<64,low==sub(1u64<<start,1u64);
}

// Inputs may vary arbitrarily across visits. While an unremoved target
// is visible in the starting word's upper half, stale lower candidates
// cannot make the bounded owner scan miss that target.
fn service_upper(inputs:&Vec<u64>,from:usize,target:usize,count:usize)->(visits:usize)
    requires from<=target<count<=64,inputs.len()>=count,
        forall|i:int| 0<=i<count ==> set_bit(#[trigger] inputs@[i],target as u64),
    ensures 1<=visits<=target-from+1,visits<=count,
{
    let mut cursor=from;
    let mut i=0usize;
    loop
        invariant from<=cursor<=target<count<=64,inputs.len()>=count,
            i<=cursor-from,forall|j:int| 0<=j<count ==> set_bit(#[trigger] inputs@[j],target as u64),
        decreases target-cursor,
    {
        let input=inputs[i];
        let start=cursor as u64;
        assert((1u64<<start)>0u64) by(bit_vector) requires start<64;
        // LOW_MASK
        let bits=filter_mark(input,low,0,1);
        proof {
            upper_bit(input,start,target as u64,low);
            assert(set_bit(input,target as u64));
            assert(set_bit(bits,target as u64));
            assert(bits!=0) by {
                if bits==0 {
                    let k=target as u64;
                    assert((0u64>>k)&1u64==0u64) by(bit_vector);
                }
            }
        }
        let lane=first_mark(0,bits,64).unwrap();
        proof {
            upper_bit(input,start,lane as u64,low);
            assert(set_bit(bits,lane as u64));
            assert(cursor<=lane<=target);
        }
        if lane==target {return i+1;}
        cursor=visit_mark(cursor,lane,target,count);
        i+=1;
    }
}

// A bit present at both reads of the split word survives one mask.
// A concurrent insertion after its half was scanned needs notification.
fn split_mark(first:u64,last:u64,low:u64,words:usize)->(out:u64)
    requires words>0,
    ensures (out & (first & last))==(first & last),
        first==last ==> out==first,
{
    let upper=filter_mark(first,low,0,words);
    let lower=filter_mark(last,low,words,words);
    assert((((first & !low) | (last & low)) & (first & last))==(first & last)) by(bit_vector);
    assert(((first & !low) | (first & low))==first) by(bit_vector);
    upper | lower
}

// Witness the visit of any other word before the split word repeats.
// Express the unreduced index to separate ring arithmetic from masks.
fn mark_distance(first:usize,target:usize,words:usize)->(out:usize)
    requires first<words,target<words,target!=first,2*words<=usize::MAX,
    ensures 0<out<words,first+out<=usize::MAX,
        first+out==if target>first {target as int} else {words+target},
{
    if target>first {target-first} else {words-first+target}
}

// Projection of usize::div_ceil after checking Marks::new. Avoid a
// count+63 intermediate so the projection also covers usize::MAX.
fn mark_size(count:usize)->(words:usize)
    ensures (words==0)==(count==0),2*words<=usize::MAX,
        count>0 ==> (words as int-1)*64<count<=words as int*64,
{
    if count==0 {return 0;}
    assert(usize::MAX>=64);
    1+(count-1)/64
}

fn mark_word(first:usize,step:usize,words:usize)->(out:usize)
    requires first<words,step<=words,2*words<=usize::MAX,
    ensures out<words,out==if first+step<words {first+step} else {first+step-words},
{
    // MARK_INDEX
    proof {
        if first+step<words {
            vstd::arithmetic::div_mod::lemma_small_mod((first+step) as nat,words as nat);
        } else {
            let x=first+step-words;
            vstd::arithmetic::div_mod::lemma_small_mod(x as nat,words as nat);
            vstd::arithmetic::div_mod::lemma_mod_add_multiples_vanish(x,words as int);
        }
    }
    index
}

// The starting word is visited twice. Route the target to the half
// that contains it, or visit its entire word in the middle of the scan.
fn target_turn(first:usize,start:u64,target:usize,bit:u64,words:usize)->(step:usize)
    requires first<words,target<words,start<64,bit<64,2*words<=usize::MAX,
    ensures step<=words,
        (step==0)==(target==first && start<=bit),
        (step==words)==(target==first && bit<start),
        first+step==if first<target || (first==target && start<=bit)
            {target as int} else {words+target},
{
    if first==target {if bit<start {words} else {0}}
    else {mark_distance(first,target,words)}
}

#[verifier::spinoff_prover]
proof fn eligible_bit(input:u64,start:u64,k:u64,low:u64,step:usize,words:usize,masked:u64)
    requires start<64,k<64,low==sub(1u64<<start,1u64),step<=words,words>0,
        masked==if step==0 {input & !low} else if step==words {input & low} else {input},
    ensures set_bit(masked,k)==(set_bit(input,k) && (step!=0 || start<=k) && (step!=words || k<start)),
{
    if step==0 {upper_bit(input,start,k,low);}
    if step==words {
        assert(((input & low)>>k)&1u64==1u64 <==> k<start && (input>>k)&1u64==1u64)
            by(bit_vector) requires start<64,k<64,low==sub(1u64<<start,1u64);
    }
}

spec fn cyclic_index(first:usize,step:usize,words:usize)->int {
    if first+step<words {first+step} else {first+step-words}
}

spec fn padded(bits:u64,index:int,count:usize)->bool {
    forall|k:u64| k<64 && #[trigger] set_bit(bits,k) ==> index*64+k<count
}

// Compare offsets in lane units, not machine words. The last word may
// be short, so the wrap cost is the actual queue count.
proof fn earlier(first:usize,start:u64,target:usize,bit:u64,words:usize,count:usize,
        step:usize,turn:usize,index:usize,k:u64)
    requires first<words,target<words,start<64,bit<64,k<64,step<=turn<=words,
        first*64+start<count,target*64+bit<count,index*64+k<count,
        first+turn==if first<target || (first==target && start<=bit)
            {target as int} else {words+target},
        index==cyclic_index(first,step,words),
        step==0 ==> start<=k,step==words ==> k<start,step==turn ==> k<=bit,
    ensures distance((first*64+start) as usize,(index*64+k) as usize,count)
        <=distance((first*64+start) as usize,(target*64+bit) as usize,count),
{
    assert((index*64+k<first*64+start)==(first+step>=words));
    assert((target*64+bit<first*64+start)==(first+turn>=words));
    if first+step<words && first+turn>=words {
        assert(index*64+k<count);
    } else {
        assert(index*64+k<=target*64+bit);
    }
}

#[verifier::spinoff_prover]
fn scan_to_mark(first:usize,start:u64,target:usize,bit:u64,count:usize,words:usize,
        inputs:&Vec<u64>)->(out:(usize,usize))
    requires first<words,target<words,start<64,bit<64,
        (words as int-1)*64<count<=words as int*64,2*words<=usize::MAX,
        first*64+start<count,target*64+bit<count,
        inputs.len()==words+1,
        forall|i:int| 0<=i<=words ==> padded(#[trigger] inputs@[i],
            cyclic_index(first,i as usize,words),count),
        forall|i:int| 0<=i<=words && (i!=0 || start<=bit) && (i!=words || bit<start)
            && cyclic_index(first,i as usize,words)==target
            ==> set_bit(#[trigger] inputs@[i],bit),
    ensures out.0<count,out.1<=words,distance((first*64+start) as usize,out.0,count)
        <=distance((first*64+start) as usize,(target*64+bit) as usize,count),
        ({
            let base=cyclic_index(first,out.1,words)*64;
            &&& base<=out.0<base+64
            &&& set_bit(inputs@[out.1 as int],(out.0-base) as u64)
        }),
{
    let turn=target_turn(first,start,target,bit,words);
    assert((1u64<<start)>0u64) by(bit_vector) requires start<64;
    // LOW_MASK
    let mut step=0usize;
    loop
        invariant
            first<words,target<words,start<64,bit<64,
            (words as int-1)*64<count<=words as int*64,2*words<=usize::MAX,
            first*64+start<count,target*64+bit<count,low==sub(1u64<<start,1u64),
            step<=turn<=words,(turn==0)==(target==first && start<=bit),
            (turn==words)==(target==first && bit<start),
            first+turn==if first<target || (first==target && start<=bit)
                {target as int} else {words+target},
            inputs.len()==words+1,
            forall|i:int| 0<=i<=words ==> padded(#[trigger] inputs@[i],
                cyclic_index(first,i as usize,words),count),
            forall|i:int| 0<=i<=words && (i!=0 || start<=bit) && (i!=words || bit<start)
            && cyclic_index(first,i as usize,words)==target
                ==> set_bit(#[trigger] inputs@[i],bit),
        decreases words-step,
    {
        let index=mark_word(first,step,words);
        let input=inputs[step];
        let masked=filter_mark(input,low,step,words);
        proof {
            assert(padded(input,index as int,count));
            assert forall|k:u64| k<64 && #[trigger] set_bit(masked,k) implies index as int*64+k<count by {
                eligible_bit(input,start,k,low,step,words,masked);
                assert(set_bit(input,k));
            }
            if step==turn {
                assert(index==target);
                assert(set_bit(input,bit));
                eligible_bit(input,start,bit,low,step,words,masked);
                assert(set_bit(masked,bit));
                assert(masked!=0) by {
                    if masked==0 {assert((0u64>>bit)&1u64==0u64) by(bit_vector);}
                }
            }
        }
        if let Some(lane)=first_mark(index,masked,count) {
            proof {
                let k=(lane-index as int*64) as u64;
                assert(set_bit(masked,k));
                eligible_bit(input,start,k,low,step,words,masked);
                if step==turn {
                    assert(set_bit(masked,bit));
                    assert(k<=bit);
                }
                earlier(first,start,target,bit,words,count,step,turn,index,k);
            }
            return (lane,step);
        }
        assert(step<turn);
        step+=1;
    }
}

// Consume one scan and advance the owner. Only the observation at
// which the target could be selected has to show its bit.
#[verifier::spinoff_prover]
fn service_turn(from:usize,target:usize,count:usize,words:usize,inputs:&Vec<u64>)
    ->(out:(usize,Option<usize>))
    requires from<count,target<count,words>0,
        (words as int-1)*64<count<=words as int*64,2*words<=usize::MAX,
        inputs.len()==words+1,
        forall|i:int| 0<=i<=words ==> padded(#[trigger] inputs@[i],
            cyclic_index((from/64) as usize,i as usize,words),count),
        forall|i:int| 0<=i<=words && (i!=0 || from%64<=target%64)
            && (i!=words || target%64<from%64)
            && cyclic_index((from/64) as usize,i as usize,words)==target/64
            ==> set_bit(#[trigger] inputs@[i],(target%64) as u64),
    ensures out.0<count,out.1.is_none()==(out.0==target),
        out.1.is_some() ==> out.1.unwrap()<count
            && 0<=distance(out.1.unwrap(),target,count)<distance(from,target,count),
{
    // MARK_START
    let goal=target/64;
    let bit=(target%64) as u64;
    assert(first*64+start==from && goal*64+bit==target);
    let (selected,_)=scan_to_mark(first,start,goal,bit,count,words,inputs);
    if selected==target {return (selected,None);}
    let next=visit_mark(from,selected,target,count);
    (selected,Some(next))
}

proof fn finite_skips(starts:Seq<usize>,count:usize,target:usize,n:nat)
    requires n<starts.len(),target<count,
        forall|i:int| 0<=i<starts.len() ==> #[trigger] starts[i]<count,
        forall|i:int| 0<i<starts.len() ==> distance(#[trigger] starts[i],target,count)
            <distance(starts[i-1],target,count),
    ensures distance(starts[n as int],target,count)+n<=distance(starts[0],target,count),
        n<count,
    decreases n,
{
    assert(starts[0]<count && starts[n as int]<count);
    if n>0 {finite_skips(starts,count,target,(n-1) as nat);}
}

// Concurrent producers may set any lanes, including this one, after
// the clear. No other retire is modeled in this interval.
fn retire_mark(word:u64,mask:u64,concurrent:u64,empty:bool)->(out:(bool,u64))
    ensures out.0 == !empty,
        out.1==if empty { (word & !mask) | concurrent }
               else { ((word & !mask) | concurrent) | mask },
        (out.1 & concurrent)==concurrent,
        (out.1 & !mask)==((word | concurrent) & !mask),
        !empty ==> (out.1 & mask)==mask,
{
    assert((((word & !mask) | concurrent) & concurrent)==concurrent) by(bit_vector);
    assert(((((word & !mask) | concurrent) | mask) & concurrent)==concurrent) by(bit_vector);
    assert((((word & !mask) | concurrent) & !mask)==((word | concurrent) & !mask)) by(bit_vector);
    assert(((((word & !mask) | concurrent) | mask) & !mask)==((word | concurrent) & !mask)) by(bit_vector);
    assert(((((word & !mask) | concurrent) | mask) & mask)==mask) by(bit_vector);
    // RETIRE_MARK
}

fn post_mark(word:u64,mask:u64)->(out:u64)
    ensures out==word | mask,
{
    // POST_MARK
}

// Only the addressed position can differ from the union of the old
// marks and those published by peers during a retirement.
#[verifier::spinoff_prover]
proof fn frame_bit(word:u64,peers:u64,after:u64,offset:u64,k:u64)
    requires offset<64,k<64,k!=offset,
        (after & !(1u64<<offset))==((word | peers) & !(1u64<<offset)),
    ensures set_bit(after,k)==(set_bit(word,k) || set_bit(peers,k)),
{
    assert((((after>>k)&1u64)==1u64) <==>
        (((word>>k)&1u64)==1u64 || ((peers>>k)&1u64)==1u64)) by(bit_vector)
        requires offset<64,k<64,k!=offset,
            (after & !(1u64<<offset))==((word | peers) & !(1u64<<offset));
}

#[verifier::spinoff_prover]
fn mark_edit(queue:usize,count:usize,word:u64,peers:u64,retiring:bool,empty:bool)->(after:u64)
    requires queue<count,padded(word,(queue/64) as int,count),padded(peers,(queue/64) as int,count),
        !retiring ==> peers==0,
    ensures padded(after,(queue/64) as int,count),
        !retiring || !empty ==> set_bit(after,(queue%64) as u64),
        forall|k:u64| k<64 && k!=queue%64 ==> (#[trigger] set_bit(after,k))
            ==(set_bit(word,k) || set_bit(peers,k)),
{
    // QUEUE_MASK
    let after=if retiring {retire_mark(word,mask,peers,empty).1} else {post_mark(word,mask)};
    proof {
        if !retiring {
            assert(((word | mask) & !mask)==((word | peers) & !mask)) by(bit_vector) requires peers==0;
            assert(((word | mask) & mask)==mask) by(bit_vector);
        }
        if !retiring || !empty {
            assert(((after>>offset)&1u64)==1u64) by(bit_vector)
                requires (after & mask)==mask,mask==1u64<<offset,offset<64;
        }
        assert forall|k:u64| k<64 && k!=queue%64 implies (#[trigger] set_bit(after,k))
            ==(set_bit(word,k) || set_bit(peers,k)) by {
            frame_bit(word,peers,after,offset,k);
        }
        assert forall|k:u64| k<64 && #[trigger] set_bit(after,k) implies queue/64*64+k<count by {
            if k==offset {assert(queue/64*64+k==queue);}
            else {assert(set_bit(word,k) || set_bit(peers,k));}
        }
    }
    after
}

spec fn in_word(item:(usize,bool,bool,Option<usize>),index:usize,count:usize)->bool {
    &&& item.0<count && item.0/64==index
    &&& item.3.is_some() ==> item.1 && item.3.unwrap()<count && item.3.unwrap()/64==index
}

// Every edit starts at an actual lane. One concurrent set can occur in
// the clear/recheck window. Other sets compose as separate edits.
fn replay_marks(index:usize,count:usize,trace:&Vec<(usize,bool,bool,Option<usize>)>)->(out:u64)
    requires index as int*64<count,
        forall|j:int| 0<=j<trace.len() ==> in_word(#[trigger] trace@[j],index,count),
    ensures padded(out,index as int,count),
{
    proof {
        assert forall|k:u64| k<64 implies !(#[trigger] set_bit(0u64,k)) by {
            assert((0u64>>k)&1u64==0u64) by(bit_vector);
        }
    }
    let mut word=0u64;
    let mut i=0usize;
    while i<trace.len()
        invariant i<=trace.len(),padded(word,index as int,count),padded(0u64,index as int,count),
            forall|j:int| 0<=j<trace.len() ==> in_word(#[trigger] trace@[j],index,count),
        decreases trace.len()-i,
    {
        let (queue,retiring,empty,arrival)=trace[i];
        let peers=match arrival {
            Some(peer)=>mark_edit(peer,count,0,0,false,false),
            None=>0,
        };
        word=mark_edit(queue,count,word,peers,retiring,empty);
        i+=1;
    }
    word
}

const TURNS:u8=255;
// An unsuccessful wait still counts as an attempt. The clock and OS
// are external. No claim bounds the length of a single task poll.
fn turn(initial:u8,elapsed_us:u128,vacant:bool)->(out:(bool,u8))
    requires 1<=initial<=TURNS,
    ensures out.0==(!vacant && (initial==1 || elapsed_us>=50)),
        1<=out.1<=TURNS,
        out.0 ==> out.1==TURNS,
        vacant ==> out.1==initial,
        !vacant && !out.0 ==> out.1+1==initial && elapsed_us<50,
{
    let mut left=initial;
    // TURN
}

fn swap(cell:&mut u8,value:u8)->(prior:u8)
    ensures prior==*old(cell),*final(cell)==value,
{
    let before=*cell;
    *cell=value;
    before
}

fn cas(cell:&mut u8,expected:u8,value:u8)->(won:bool)
    ensures won==(*old(cell)==expected),
        *final(cell)==if won {value} else {*old(cell)},
{
    if *cell==expected {*cell=value;true} else {false}
}

fn notify(cell:&mut u8)->(interrupt:bool)
    ensures interrupt==(*old(cell)==PARKED),*final(cell)==NOTIFIED,
{
    // NOTIFY
}

fn prepare(cell:&mut u8,race:bool)->(park:bool)
    requires *old(cell)==EMPTY || *old(cell)==NOTIFIED,
    ensures park==(*old(cell)==EMPTY),*final(cell)==if park {PARKED} else {EMPTY},
{
    // PREPARE
}

fn resume(cell:&mut u8)
    ensures *final(cell)==EMPTY,
{
    // RESUME
}

#[derive(Copy,Clone)]
enum Action { Prepare(bool), Notify, Resume }

fn run(trace:&Vec<Action>)->(out:(bool,bool,bool,u8))
    ensures out.0 && out.1 ==> out.2,
        !out.0 && out.1 ==> out.3==NOTIFIED,
{
    let mut token=EMPTY;
    let mut sleeping=false;
    let mut work=false;
    let mut interrupt=false;
    let mut i=0usize;
    while i<trace.len()
        invariant i<=trace.len(),interrupt==(sleeping && work),
            token==if work {NOTIFIED} else if sleeping {PARKED} else {EMPTY},
        decreases trace.len()-i,
    {
        match trace[i] {
            Action::Prepare(race)=>{
                if sleeping {break;}
                sleeping=prepare(&mut token,race);
                assert(sleeping==!work);
                work=false;
            },
            Action::Notify=>{
                let request=notify(&mut token);
                assert(request==(sleeping && !work));
                interrupt=interrupt || request;
                work=true;
            },
            Action::Resume=>{
                if !sleeping {break;}
                resume(&mut token);
                sleeping=false;
                work=false;
                interrupt=false;
            },
        }
        i+=1;
    }
    (sleeping,work,interrupt,token)
}

// The owner and watchdog fences are ordered. If the watchdog misses
// the active owner, its announcement must be visible or already claimed.
// One epoch starts at the announcement and ends before the next one.
fn claim(rest:&mut bool,observed:bool)->(request:bool)
    ensures request==(observed && *old(rest)),
        *final(rest)==(*old(rest) && !observed),
{
    // CLAIM
}

fn finish_rest(rest:&mut bool)->(claimed:bool)
    ensures claimed==! *old(rest), ! *final(rest),
{
    // FINISH_REST
}

// A delayed owner may have passed its load before this epoch. A fresh
// owner reads the live flag. Both compete for the very same exchange.
fn contenders(rest:&mut bool,trace:&Vec<bool>,prior:bool)->(issued:bool)
    requires prior==! *old(rest),
    ensures issued==! *final(rest), prior ==> issued,
        issued==(prior || trace.len()>0),
{
    let mut issued=prior;
    let mut i=0usize;
    while i<trace.len()
        invariant i<=trace.len(),issued==! *rest,issued==(prior || i>0),
        decreases trace.len()-i,
    {
        let observed=trace[i] || *rest;
        let request=claim(rest,observed);
        assert(!(issued && request));
        issued=issued || request;
        i+=1;
    }
    issued
}

// Owners which sampled true before withdrawal may still reach the
// exchange, but none can take the withdrawn announcement.
fn withdrawn(rest:&mut bool,late:&Vec<bool>)->(issued:bool)
    requires ! *old(rest),
    ensures !issued,! *final(rest),
{
    let mut result=false;
    let mut i=0usize;
    while i<late.len()
        invariant i<=late.len(),!result,! *rest,
        decreases late.len()-i,
    {
        let request=claim(rest,late[i]);
        result=result || request;
        i+=1;
    }
    result
}

fn watchdog(quiet:bool,during:&Vec<bool>,after:&Vec<bool>)->(out:(bool,bool,bool))
    ensures out.0==quiet,
        !out.0 ==> (out.1==(during.len()>0) && !out.2),
        out.0 ==> (out.1==out.2),
        out.0 ==> (out.1==(during.len()>0 || after.len()>0)),
{
    let mut rest=false;
    // ANNOUNCE
    let early=contenders(&mut rest,during,false);
    // DECIDE
    if !sleep {
        let late=withdrawn(&mut rest,after);
        return (false,early,late);
    }
    let issued=contenders(&mut rest,after,early);
    let claimed=finish_rest(&mut rest);
    (true,issued,claimed)
}
}

verus! {

// One attended owner stays awake from its wake through the scan.
// Ranks on different locations are compared only via the SC fences.
fn active_owner(watch:usize,owner:usize,wake:usize,scanned:usize,
    joined:usize,checked:usize,announced:usize,sampled:usize,parked:bool,attended:bool,observed:bool,
    prior:bool,racing:&Vec<bool>)->(out:(bool,bool,bool))
    requires watch!=owner,
        owner<watch ==> scanned>=wake && checked>=joined,
        watch<owner ==> sampled>=announced,
        scanned>=wake ==> !parked,checked>=joined ==> attended,
        sampled>=announced && !prior ==> observed,
    ensures out.0 ==> out.1 && out.2,
{
    let quiet=// QUIET_MARK
    if !quiet {return (false,false,false);}
    let mut rest=!prior;
    let peer=contenders(&mut rest,racing,prior);
    let ours=claim(&mut rest,observed);
    let requested=peer || ours;
    let ended=finish_rest(&mut rest);
    (true,requested,ended)
}
}
