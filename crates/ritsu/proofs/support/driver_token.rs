// scripts/driver-token.py inserts the production operations.
// One modification order. Callers publish before notify.
use vstd::prelude::*;
fn main() {}

verus! {
// CONSTANTS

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

// An unsuccessful wait still counts as an attempt. The clock and OS
// are external. No claim bounds the length of a single task poll.
fn turn(initial:u8,elapsed_us:u128)->(out:(bool,u8))
    requires 1<=initial<=32,
    ensures out.0==(initial==1 || elapsed_us>=50),
        1<=out.1<=32,
        out.0 ==> out.1==32,
        !out.0 ==> out.1+1==initial && elapsed_us<50,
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

fn watchdog(quiet:bool,during:&Vec<bool>,after:&Vec<bool>)->(out:(bool,bool,bool))
    ensures out.0==quiet,
        out.0 ==> (out.1==out.2),
        out.0 ==> (out.1==(during.len()>0 || after.len()>0)),
{
    let mut rest=false;
    // ANNOUNCE
    let early=contenders(&mut rest,during,false);
    // DECIDE
    if !sleep {return (false,early,false);}
    let issued=contenders(&mut rest,after,early);
    let claimed=finish_rest(&mut rest);
    (true,issued,claimed)
}
}
