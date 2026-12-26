// A single receiver owns the word until closure. Depth records an
// observed prefix, not an assertion that no producer is publishing.
verus! {
#[derive(Clone,Copy)]
pub struct Search {
    pub ahead:nat,
    pub depth:nat,
    pub selected:bool,
}

pub open spec fn valid(s:Search)->bool {
    s.selected || s.ahead<s.depth<=7
}
pub open spec fn rank(s:Search)->nat {
    if s.selected {0} else {(2*s.ahead+8-s.depth) as nat}
}
pub open spec fn miss(s:Search,t:Search)->bool {
    !s.selected && !t.selected && s.ahead==t.ahead &&
        (s.depth<t.depth || (cfg!(same_probe_control) && s.depth==t.depth))
}
pub open spec fn take(s:Search,t:Search)->bool {
    !s.selected && if s.ahead==0 {t.selected}
        else {!t.selected && s.ahead==t.ahead+1 && s.depth<=t.depth+1}
}
pub open spec fn attempt()->spec_fn(Search,Search)->bool {
    |s:Search,t:Search|valid(s) && valid(t) && (miss(s,t) || take(s,t))
}
pub proof fn decreases_on_attempt(s:Search,t:Search)
    requires attempt()(s,t),
    ensures rank(t)<rank(s)<=13,
{}
}
