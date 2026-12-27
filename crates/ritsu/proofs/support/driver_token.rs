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
