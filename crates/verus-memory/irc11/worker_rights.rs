// Each live strong handle owns one nonduplicable point in the
// authoritative map. Numeric address or count equality is insufficient.
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};
verus! {
type Handle=GhostPointsTo<nat,()>;
tracked struct Owners {
    tracked auth:GhostMapAuth<nat,()>,
    tracked pt:AtomicPointsTo<usize>,
    ghost fresh:nat,
    ghost base:nat,
    ghost cuts:Seq<Rmw<usize>>,
}
impl Owners {
    spec fn size(&self)->nat {self.auth@.dom().len()}
    spec fn valid(&self,cell:&PAtomicWeakUsize)->bool {
        &&& self.pt.loc()==cell.loc() && self.size()<=usize::MAX
        &&& forall|k:nat| #[trigger] self.auth@.dom().contains(k) ==> k<self.fresh
        &&& if self.size()>0 {
            recording(self.cuts,self.pt,self.base,self.size() as usize)
        } else {
            frontier(self.pt,self.base,self.base+self.cuts.len(),0usize)
            && counted(CountHistory{cuts:self.cuts,last:self.cuts.len()-1})
        }
    }
}

fn create_ref()->(out:(PAtomicWeakUsize,Tracked<Owners>,Tracked<Handle>,Tracked<ViewSeen>))
    ensures out.1@.valid(&out.0),out.1@.size()==1,out.1@.auth.id()==out.2@.id(),
{
    let (cell,Tracked(pt),view,base)=PAtomicWeakUsize::new(1);
    let tracked (mut auth,_)=GhostMapAuth::<nat,()>::new(Map::empty());
    let tracked first=auth.insert(0nat,());
    proof {
        assert(auth@.dom() =~= set![0nat]);
        assert(frontier(pt,base@,base@,1usize));
    }
    let tracked owners=Owners{auth,pt,base:base@,fresh:1,cuts:Seq::empty()};
    (cell,Tracked(owners),Tracked(first),view)
}

fn clone_ref(cell:&PAtomicWeakUsize,Tracked(s):Tracked<&mut Owners>,Tracked(h):Tracked<&Handle>,
        Tracked(view):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>)
        ->(out:Tracked<Handle>)
    requires old(s).valid(cell),old(s).auth.id()==h.id(),old(s).size()<usize::MAX,
    ensures final(s).valid(cell),final(s).size()==old(s).size()+1,
        final(s).auth.id()==old(s).auth.id(),out@.id()==h.id(),out@.key()!=h.key(),
        final(s).auth@==old(s).auth@.insert(out@.key(),()),
        !old(s).auth@.dom().contains(out@.key()),final(s).fresh==old(s).fresh+1,
{
    proof {
        h.agree(&s.auth);
        assert(s.size()>0);
    }
    let ghost start=view@;
    let ghost prior=s.pt;
    let (before,acq,op)=cell.fetch_add_wrapping(1,Ordering::Relaxed,Tracked(view),Tracked(rel),Tracked(&mut s.pt));
    let ghost c=Rmw{before:prior,after:s.pt,previous:before,next:vstd::wrapping::usize_specs::wrapping_add(before,1),
        start,end:view@,release:rel@,acquire:acq@@,op:op@,order:Ordering::Relaxed};
    let ghost key=s.fresh;
    proof {
        extend(c,s.base,s.base+s.cuts.len(),s.size() as usize);
        record(s.cuts,c,s.base);
        s.cuts=s.cuts.push(c);
        assert(!s.auth@.dom().contains(key));
    }
    let tracked fresh=s.auth.insert(key,());
    proof {
        s.fresh=key+1;
        assert(s.auth@.dom() =~= old(s).auth@.dom().insert(key));
        assert forall|k:nat| #[trigger] s.auth@.dom().contains(k) implies k<s.fresh by {
            if k!=key {assert(old(s).auth@.dom().contains(k));}
        }
    }
    Tracked(fresh)
}

fn drop_ref(cell:&PAtomicWeakUsize,Tracked(s):Tracked<&mut Owners>,Tracked(h):Tracked<Handle>,
        Tracked(view):Tracked<&mut ViewSeen>,Tracked(rel):Tracked<ReleaseViewSeen>)
        ->(out:Option<Tracked<ViewSeen>>)
    requires old(s).valid(cell),old(s).auth.id()==h.id(),
    ensures final(s).valid(cell),final(s).size()+1==old(s).size(),
        final(s).auth.id()==old(s).auth.id(),final(s).auth@==old(s).auth@.remove(h.key()),
        final(s).fresh==old(s).fresh,out.is_some()==(final(s).size()==0),out.is_some() ==> out.unwrap()@@.contains(old(view)@),
{
    proof {
        h.agree(&s.auth);
        assert(s.size()>0);
    }
    let ghost key=h.key();
    let ghost count=s.size();
    let (out,cut)=drop_count(cell,Tracked(&mut s.pt),Tracked(view),Tracked(rel),Ghost(s.cuts),Ghost(s.base),Ghost(count as usize));
    proof {
        s.cuts=s.cuts.push(cut@);
        s.auth.delete_points_to(h);
        assert(s.auth@.dom() =~= old(s).auth@.dom().remove(key));
        assert forall|k:nat| #[trigger] s.auth@.dom().contains(k) implies k<s.fresh by {
            assert(old(s).auth@.dom().contains(k));
        }
    }
    out
}
}

verus! {
// A wake clone can outlive the owner. After the count returns to
// one, the exclusive release belongs to the surviving clone.
fn escaped_clone<F>(payload:super::Payload<F>)
    requires payload.owns(),payload.perm@.value().is_none(),
{
    let (cell,Tracked(mut owners),first,Tracked(mut view))=create_ref();
    let tracked rel=ReleaseViewSeen::new();
    let (weak,Tracked(mut anchors),implicit,Tracked(mut observed))=create_ref();
    let explicit=clone_ref(&weak,Tracked(&mut anchors),Tracked(implicit.borrow()),Tracked(&mut observed),Tracked(rel));
    let second=clone_ref(&cell,Tracked(&mut owners),Tracked(first.borrow()),Tracked(&mut view),Tracked(rel));
    let owner=drop_ref(&cell,Tracked(&mut owners),first,Tracked(&mut view),Tracked(rel));
    assert(owner.is_none() && owners.size()==1);
    let third=clone_ref(&cell,Tracked(&mut owners),Tracked(second.borrow()),Tracked(&mut view),Tracked(rel));
    let previous=drop_ref(&cell,Tracked(&mut owners),second,Tracked(&mut view),Tracked(rel));
    assert(previous.is_none() && owners.size()==1);
    let last=drop_ref(&cell,Tracked(&mut owners),third,Tracked(&mut view),Tracked(rel));
    assert(last.is_some() && owners.size()==0);
    let Tracked(mut fence)=last.unwrap();
    let anchor=drop_ref(&weak,Tracked(&mut anchors),implicit,Tracked(&mut fence),Tracked(rel));
    assert(anchor.is_none() && anchors.size()==1);
    let final_weak=drop_ref(&weak,Tracked(&mut anchors),explicit,Tracked(&mut observed),Tracked(rel));
    assert(final_weak.is_some() && anchors.size()==0);
    payload.reclaim();
}
}
