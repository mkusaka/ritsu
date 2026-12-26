// Shared by the verus-tla service proof and the iRC11 worker history.
verus! {
pub enum Abort {
    Captured, Owed, Published(nat), Claimed, Cleaning, Resolved, Taken,
}

pub open spec fn rank(s:Abort)->nat {
    match s {
        Abort::Captured=>12, Abort::Owed=>11, Abort::Published(n)=>n+4,
        Abort::Claimed=>3, Abort::Cleaning=>2, Abort::Resolved=>1, Abort::Taken=>0,
    }
}
pub open spec fn legal(s:Abort)->bool {
    match s { Abort::Published(n)=>n<7, _=>true }
}
pub open spec fn posting()->spec_fn(Abort,Abort)->bool {
    |s:Abort,t:Abort|match s {
        Abort::Captured=>t==Abort::Owed,
        Abort::Owed=>match t {Abort::Published(n)=>n<7,_=>false},
        _=>s==t,
    }
}
pub open spec fn owner_service()->spec_fn(Abort,Abort)->bool {
    |s:Abort,t:Abort|match s {
        Abort::Published(n)=>t==if n==0 {Abort::Claimed} else if cfg!(stuck_predecessor_control) {s} else {Abort::Published((n-1) as nat)},
        Abort::Claimed=>t==Abort::Cleaning,
        Abort::Cleaning=>t==Abort::Resolved,
        _=>s==t,
    }
}
pub open spec fn parent()->spec_fn(Abort,Abort)->bool {
    |s:Abort,t:Abort|if s==Abort::Resolved {t==Abort::Taken} else {s==t}
}
pub open spec fn next()->spec_fn(Abort,Abort)->bool {
    |s:Abort,t:Abort|s==t || posting()(s,t) || owner_service()(s,t) || parent()(s,t)
}
}
