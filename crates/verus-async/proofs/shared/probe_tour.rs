// Charge a cursor advance to the distance to the target. The number
// of allocated words remains fixed while the active extent may grow.
verus! {
#[derive(Clone,Copy)]
pub struct Tour {
    pub search:Search,
    pub distance:nat,
    pub words:nat,
}

pub open spec fn routed(s:Tour)->bool {
    valid(s.search) && s.distance<s.words
}
pub open spec fn visit()->spec_fn(Tour,Tour)->bool {
    |s:Tour,t:Tour|routed(s) && routed(t) && s.words==t.words && !s.search.selected &&
        (attempt()(s.search,t.search) ||
            (s.search==t.search && (t.distance<s.distance || cfg!(stuck_cursor_control))))
}
pub open spec fn turns(s:Tour)->nat {
    if s.search.selected {0nat}
    else {((rank(s.search)-1)*s.words+s.distance+1) as nat}
}

pub proof fn route_bound(s:Tour)
    requires routed(s),
    ensures turns(s)<=13*s.words,(turns(s)==0)==s.search.selected,
{
    if !s.search.selected {
        assert(1<=rank(s.search)<=13);
        let k=rank(s.search);
        let w=s.words;
        assert((k-1)*w<=12*w) by(nonlinear_arith) requires 1<=k<=13;
    }
}

pub proof fn advance_tour(s:Tour,t:Tour)
    requires visit()(s,t),
    ensures turns(t)<turns(s),
{
    route_bound(s);
    if attempt()(s.search,t.search) {
        decreases_on_attempt(s.search,t.search);
        if !t.search.selected {
            let a=rank(s.search);
            let b=rank(t.search);
            let w=s.words;
            assert(1<=b<a);
            assert((b-1)*w+w<=(a-1)*w) by(nonlinear_arith) requires 1<=b<a;
        }
    }
}
}
