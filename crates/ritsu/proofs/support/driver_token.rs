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
