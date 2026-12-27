include!("admission.rs");
mod storage {
    include!("storage.rs");
    verus! {
    pub(super) fn extract<T>(v:&mut Option<T>)->(out:Option<T>)
        ensures out==*old(v),final(v).is_none(),
    { remove(v) }
    }
}
use storage::extract as remove;
include!("../src/admission_links.rs");
verus! {
const END:usize=usize::MAX;
}

macro_rules! check_links {
    (struct Link<T> $fields:tt
     $(#[$attr:meta])* pub struct AdmissionDeque<T> $queue:tt
     impl<T> AdmissionDeque<T> {
         $(#[$push_doc:meta])* pub fn push_back(&mut $s:ident,$v:ident:T,$m:ident:bool) $push:block
         fn unlink(&mut $q:ident,$i:ident:usize)->Option<T> $remove:block
         $(#[$pop_doc:meta])* pub fn pop_front(&mut $p:ident)->Option<T> $pop:block
         $(#[$steal_doc:meta])* pub fn steal(&mut $t:ident)->Option<T> $steal:block
     }) => {
        verus! {
            struct Link<T> $fields
            pub struct AdmissionDeque<T> $queue
            impl<T> AdmissionDeque<T> {
                pub closed spec fn stored(&self)->usize { self.len }
                fn push_back(&mut $s,$v:T,$m:bool)
                    requires can_push(old($s)),
                    ensures appended(old($s),final($s),$v,$m),
                $push
                fn unlink(&mut $q,$i:usize)->(out:Option<T>)
                    requires can_unlink(old($q),$i),
                    ensures detached(old($q),final($q),$i,out),
                $remove
                fn pop_front(&mut $p)->(out:Option<T>)
                    requires can_unlink(old($p),old($p).head),
                    ensures detached(old($p),final($p),old($p).head,out),
                $pop
                fn steal(&mut $t)->(out:Option<T>)
                    requires can_unlink(old($t),old($t).newest),
                    ensures detached(old($t),final($t),old($t).newest,out),
                $steal
            }
        }
    };
}
admission_links!(check_links);
verus! {
spec fn can_push<T>(q:&AdmissionDeque<T>)->bool {
    &&& q.cells.len()<END && q.len<END && q.movable<END
    &&& q.tail==END || q.tail<q.cells.len()
    &&& q.free==END || (q.free<q.cells.len() && q.free!=q.tail && q.cells[q.free as int].value.is_none())
}
spec fn fresh<T>(q:&AdmissionDeque<T>)->usize {
    if q.free==END {q.cells.len() as usize} else {q.free}
}
spec fn appended<T>(a:&AdmissionDeque<T>,b:&AdmissionDeque<T>,x:T,m:bool)->bool {
    let id=fresh(a);
    &&& b.cells.len()==a.cells.len()+(if a.free==END {1int} else {0int})
    &&& b.len==a.len+1 && b.movable==a.movable+(if m {1int} else {0int})
    &&& b.head==(if a.tail==END {id} else {a.head})
    &&& b.tail==id && b.newest==(if m {id} else {a.newest})
    &&& b.free==(if a.free==END {END} else {a.cells[id as int].next})
    &&& b.cells[id as int]==Link{value:Some(x),previous:a.tail,next:END,
        previous_movable:a.newest,movable:m}
    &&& forall|j:int| 0<=j<a.cells.len() && j!=id ==> #[trigger] b.cells[j]==
        if j==a.tail {Link{next:id,..a.cells[j]}} else {a.cells[j]}
}
spec fn can_unlink<T>(q:&AdmissionDeque<T>,id:usize)->bool {
    if id==END {true} else {
        let node=q.cells[id as int];
        &&& id<q.cells.len() && q.len>0
        &&& node.movable ==> q.movable>0
        &&& node.previous==END || (node.previous<q.cells.len() && node.previous!=id)
        &&& node.next==END || (node.next<q.cells.len() && node.next!=id && node.next!=node.previous)
    }
}
spec fn detached<T>(a:&AdmissionDeque<T>,b:&AdmissionDeque<T>,id:usize,v:Option<T>)->bool {
    if id==END {*a==*b && v.is_none()} else {
        let node=a.cells[id as int];
        let left=node.previous;
        let right=node.next;
        &&& v==node.value
        &&& a.cells.len()==b.cells.len()
        &&& b.len+1==a.len && b.free==id
        &&& b.head==(if left==END {right} else {a.head})
        &&& b.tail==(if right==END {left} else {a.tail})
        &&& b.movable+(if node.movable {1int} else {0int})==a.movable
        &&& b.newest==(if !node.movable {a.newest} else if b.movable==0 {END}
            else if id==a.newest {node.previous_movable} else {a.newest})
        &&& forall|j:int| 0<=j<a.cells.len() ==> #[trigger] b.cells[j]==
            if j==id {Link{value:None,next:a.free,..node}}
            else if j==left {Link{next:right,..a.cells[j]}}
            else if j==right {Link{previous:left,..a.cells[j]}}
            else {a.cells[j]}
    }
}
}

verus! {
spec fn edge(s:Seq<usize>,i:int)->usize {
    if 0<=i<s.len() {s[i]} else {END}
}
spec fn occupied<T>(q:&AdmissionDeque<T>,s:Seq<usize>,i:int)->bool {
    let id=s[i] as int;
    &&& id<q.cells.len()
    &&& q.cells[id].value.is_some()
    &&& q.cells[id].previous==edge(s,i-1)
    &&& q.cells[id].next==edge(s,i+1)
}
spec fn vacant<T>(q:&AdmissionDeque<T>,f:Seq<usize>,i:int)->bool {
    let id=f[i] as int;
    &&& id<q.cells.len()
    &&& q.cells[id].value.is_none()
    &&& q.cells[id].next==edge(f,i+1)
}
spec fn linked<T>(q:&AdmissionDeque<T>,s:Seq<usize>,f:Seq<usize>)->bool {
    &&& q.head==edge(s,0) && q.tail==edge(s,s.len()-1) && q.free==edge(f,0)
    &&& q.len==s.len() && s.len()+f.len()==q.cells.len()
    &&& s.no_duplicates() && f.no_duplicates()
    &&& forall|i:int| 0<=i<s.len() ==> #[trigger] occupied(q,s,i)
    &&& forall|i:int| 0<=i<f.len() ==> #[trigger] vacant(q,f,i)
}
spec fn remaining(f:Seq<usize>)->Seq<usize> {
    if f.len()==0 {f} else {f.skip(1)}
}

proof fn disjoint<T>(q:&AdmissionDeque<T>,s:Seq<usize>,f:Seq<usize>,i:int,j:int)
    requires linked(q,s,f),0<=i<s.len(),0<=j<f.len(),
    ensures s[i]!=f[j],
{
    assert(occupied(q,s,i));
    assert(vacant(q,f,j));
}

proof fn appended_links<T>(a:&AdmissionDeque<T>,b:&AdmissionDeque<T>,
    s:Seq<usize>,f:Seq<usize>,x:T,m:bool)
    requires linked(a,s,f),appended(a,b,x,m),
    ensures linked(b,s.push(fresh(a)),remaining(f)),!s.contains(fresh(a)),
        forall|i:int| 0<=i<s.len() ==> #[trigger] b.cells[s[i] as int].value==a.cells[s[i] as int].value,
{
    let id=fresh(a);
    let out=s.push(id);
    let free=remaining(f);
    if f.len()>0 {
        assert(vacant(a,f,0));
        assert(id==f[0]);
        assert(free.no_duplicates());
    }
    if s.len()>0 {assert(occupied(a,s,s.len()-1));}
    assert forall|i:int|0<=i<s.len() implies #[trigger] s[i]!=id by {
        assert(occupied(a,s,i));
        if f.len()>0 {disjoint(a,s,f,i,0);}
    }
    assert(!s.contains(id));
    assert(out.no_duplicates());
    assert forall|i:int|0<=i<out.len() implies #[trigger] occupied(b,out,i) by {
        if i<s.len() {
            assert(occupied(a,s,i));
            assert(out[i]==s[i]);
            assert((s[i]==a.tail)==(i==s.len()-1));
            assert(b.cells[s[i] as int].value==a.cells[s[i] as int].value);
        }
    }
    assert forall|i:int|0<=i<free.len() implies #[trigger] vacant(b,free,i) by {
        assert(vacant(a,f,i+1));
        assert(free[i]==f[i+1]);
        if s.len()>0 {disjoint(a,s,f,s.len()-1,i+1);}
        assert(b.cells[free[i] as int]==a.cells[free[i] as int]);
    }
    assert forall|i:int| 0<=i<s.len() implies #[trigger] b.cells[s[i] as int].value==a.cells[s[i] as int].value by {
        assert(occupied(a,s,i));
    }
}
}

verus! {
spec fn before_pos(j:int,k:int)->int {if j<k {j} else {j+1}}
proof fn removed_links<T>(a:&AdmissionDeque<T>,b:&AdmissionDeque<T>,
    s:Seq<usize>,f:Seq<usize>,k:int,v:Option<T>)
    requires linked(a,s,f),0<=k<s.len(),detached(a,b,s[k],v),
    ensures linked(b,s.remove(k),seq![s[k]]+f),v==a.cells[s[k] as int].value,v.is_some(),
        forall|i:int| 0<=i<s.len() && i!=k ==>
            #[trigger] b.cells[s[i] as int].value==a.cells[s[i] as int].value,
{
    let id=s[k];
    let out=s.remove(k);
    let free=seq![id]+f;
    s.remove_ensures(k);
    assert(occupied(a,s,k));
    let left=edge(s,k-1);
    let right=edge(s,k+1);
    if k>0 {assert(occupied(a,s,k-1));}
    if k+1<s.len() {assert(occupied(a,s,k+1));}
    assert(out.no_duplicates()) by {
        assert forall|i:int,j:int| 0<=i<out.len() && 0<=j<out.len() && i!=j implies
            #[trigger] out[i]!=#[trigger] out[j] by {
            assert(out[i]==s[before_pos(i,k)] && out[j]==s[before_pos(j,k)]);
            assert(s[before_pos(i,k)]!=s[before_pos(j,k)]);
        }
    }
    assert forall|i:int| 0<=i<out.len() implies #[trigger] occupied(b,out,i) by {
        let p=before_pos(i,k);
        assert(occupied(a,s,p));
        assert(out[i]==s[p] && s[p]!=id);
        assert((s[p]==left)==(p==k-1));
        assert((s[p]==right)==(p==k+1));
        assert(b.cells[s[p] as int].value==a.cells[s[p] as int].value);
        if i>0 {assert(out[i-1]==s[before_pos(i-1,k)]);}
        if i+1<out.len() {assert(out[i+1]==s[before_pos(i+1,k)]);}
    }
    assert forall|i:int| 0<=i<f.len() implies #[trigger] f[i]!=id by {
        disjoint(a,s,f,k,i);
    }
    assert(free.no_duplicates());
    assert forall|i:int| 0<=i<free.len() implies #[trigger] vacant(b,free,i) by {
        if i>0 {
            assert(vacant(a,f,i-1));
            assert(free[i]==f[i-1]);
            if k>0 {disjoint(a,s,f,k-1,i-1);}
            if k+1<s.len() {disjoint(a,s,f,k+1,i-1);}
            assert(b.cells[free[i] as int]==a.cells[free[i] as int]);
        }
    }
    assert forall|i:int| 0<=i<s.len() && i!=k implies
        #[trigger] b.cells[s[i] as int].value==a.cells[s[i] as int].value by {
        assert(occupied(a,s,i));
    }
}
}

verus! {
spec fn in_order(s:Seq<usize>,m:Seq<usize>,i:int,j:int)->bool {
    s.index_of(m[i])<s.index_of(m[j])
}
spec fn mobile<T>(q:&AdmissionDeque<T>,s:Seq<usize>,m:Seq<usize>,i:int)->bool {
    &&& s.contains(m[i])
    &&& q.cells[m[i] as int].movable
    &&& i>0 ==> q.cells[m[i] as int].previous_movable==m[i-1]
}
spec fn classified<T>(q:&AdmissionDeque<T>,s:Seq<usize>,m:Seq<usize>)->bool {
    &&& q.movable==m.len() && q.newest==edge(m,m.len()-1)
    &&& m.no_duplicates() && m.len()<=s.len()
    &&& forall|i:int| 0<=i<m.len() ==> #[trigger] mobile(q,s,m,i)
    &&& forall|i:int,j:int| 0<=i<j<m.len() ==> #[trigger] in_order(s,m,i,j)
    &&& forall|k:int| 0<=k<s.len() && #[trigger] q.cells[s[k] as int].movable ==> m.contains(s[k])
}
spec fn added(s:Seq<usize>,m:Seq<usize>,id:usize,moveable:bool)->Seq<usize> {
    if moveable {m.push(id)} else {m}
}
proof fn at_id(s:Seq<usize>,i:int)
    requires 0<=i<s.len(),s.no_duplicates(),
    ensures s.index_of(s[i])==i,
{
    assert(s.contains(s[i]));
    let p=s.index_of(s[i]);
    assert(0<=p<s.len() && s[p]==s[i]);
}
proof fn append_offset(s:Seq<usize>,out:Seq<usize>,id:usize)
    requires s.contains(id),out.no_duplicates(),out.len()==s.len()+1,
        forall|i:int|0<=i<s.len() ==> #[trigger] out[i]==s[i],
    ensures out.index_of(id)==s.index_of(id),0<=s.index_of(id)<s.len(),
{
    let p=s.index_of(id);
    at_id(out,p);
}
proof fn append_class<T>(a:&AdmissionDeque<T>,b:&AdmissionDeque<T>,
    s:Seq<usize>,f:Seq<usize>,m:Seq<usize>,x:T,flag:bool)
    requires linked(a,s,f),classified(a,s,m),appended(a,b,x,flag),
    ensures classified(b,s.push(fresh(a)),added(s,m,fresh(a),flag)),
{
    appended_links(a,b,s,f,x,flag);
    let id=fresh(a);
    let out=s.push(id);
    let next=added(s,m,id,flag);
    assert forall|i:int|0<=i<m.len() implies #[trigger] m[i]!=id by {
        assert(mobile(a,s,m,i));
    }
    assert(next.no_duplicates());
    assert forall|i:int| 0<=i<next.len() implies #[trigger] mobile(b,out,next,i) by {
        if i<m.len() {
            assert(mobile(a,s,m,i));
            let k=s.index_of(m[i]);
            assert(occupied(a,s,k));
            assert(out[k]==m[i]);
            assert(b.cells[m[i] as int].movable);
        } else {
            assert(out[s.len() as int]==next[i]);
        }
    }
    assert forall|i:int,j:int| 0<=i<j<next.len() implies #[trigger] in_order(out,next,i,j) by {
        assert(mobile(a,s,m,i));
        append_offset(s,out,m[i]);
        if j<m.len() {
            assert(in_order(s,m,i,j));
            assert(mobile(a,s,m,j));
            append_offset(s,out,m[j]);
        } else {
            at_id(out,s.len() as int);
        }
    }
    assert forall|k:int|0<=k<out.len() && #[trigger] b.cells[out[k] as int].movable
        implies next.contains(out[k]) by {
        if k<s.len() {
            assert(occupied(a,s,k));
            assert(a.cells[s[k] as int].movable);
            assert(m.contains(s[k]));
            let i=m.index_of(s[k]);
            assert(next[i]==out[k]);
        } else {assert(next[m.len() as int]==id);}
    }
}
}

verus! {
proof fn first_movable<T>(q:&AdmissionDeque<T>,s:Seq<usize>,m:Seq<usize>)
    requires classified(q,s,m),s.no_duplicates(),0<s.len(),q.cells[s[0] as int].movable,
    ensures m.len()>0,m[0]==s[0],
{
    assert(m.contains(s[0]));
    let i=m.index_of(s[0]);
    assert(0<=i<m.len() && m[i]==s[0]);
    if i>0 {
        assert(mobile(q,s,m,0));
        assert(0<=s.index_of(m[0]));
        at_id(s,0);
        assert(in_order(s,m,0,i));
    }
}
spec fn remaining_mobile<T>(a:&AdmissionDeque<T>,s:Seq<usize>,m:Seq<usize>,k:int)->Seq<usize> {
    if !a.cells[s[k] as int].movable {m}
    else if k==0 {m.skip(1)}
    else {m.drop_last()}
}
proof fn shift_offset(s:Seq<usize>,out:Seq<usize>,id:usize,k:int)
    requires s.no_duplicates(),s.contains(id),0<=k<s.len(),s[k]!=id,
        out==s.remove(k),out.no_duplicates(),
    ensures out.contains(id),
        out.index_of(id)==if s.index_of(id)<k {s.index_of(id)} else {s.index_of(id)-1},
        s.index_of(id)!=k,
{
    s.remove_ensures(k);
    let i=s.index_of(id);
    assert(0<=i<s.len() && s[i]==id);
    let j=if i<k {i} else {i-1};
    assert(out[j]==id);
    at_id(out,j);
}
// Keep set cardinality out of the quantified link-repair query.
#[verifier::spinoff_prover]
proof fn mobile_cardinality<T>(b:&AdmissionDeque<T>,out:Seq<usize>,next:Seq<usize>)
    requires out.no_duplicates(),next.no_duplicates(),
        forall|i:int| 0<=i<next.len() ==> #[trigger] mobile(b,out,next,i),
    ensures next.len()<=out.len(),
{
    assert(next.to_set().subset_of(out.to_set())) by {
        assert forall|z:usize| next.to_set().contains(z) implies #[trigger] out.to_set().contains(z) by {
            let p=next.index_of(z);
            assert(mobile(b,out,next,p));
        }
    }
    next.unique_seq_to_set();
    out.unique_seq_to_set();
    vstd::set_lib::lemma_len_subset(next.to_set(),out.to_set());
}

#[verifier::spinoff_prover]
proof fn remove_class<T>(a:&AdmissionDeque<T>,b:&AdmissionDeque<T>,s:Seq<usize>,
    f:Seq<usize>,m:Seq<usize>,k:int,v:Option<T>)
    requires linked(a,s,f),classified(a,s,m),0<=k<s.len(),
        k==0 || (m.len()>0 && s[k]==m.last()),detached(a,b,s[k],v),
    ensures classified(b,s.remove(k),remaining_mobile(a,s,m,k)),
{
    removed_links(a,b,s,f,k,v);
    s.remove_ensures(k);
    let id=s[k];
    assert(occupied(a,s,k));
    let flag=a.cells[id as int].movable;
    let next=remaining_mobile(a,s,m,k);
    let out=s.remove(k);
    let d=if flag && k==0 {1int} else {0int};
    if flag {
        if k==0 {
            first_movable(a,s,m);
        } else {
            assert(mobile(a,s,m,m.len()-1));
        }
    } else {
        assert forall|i:int|0<=i<m.len() implies #[trigger] m[i]!=id by {
            assert(mobile(a,s,m,i));
        }
    }
    assert(next.no_duplicates());
    assert forall|i:int| 0<=i<next.len() implies #[trigger] mobile(b,out,next,i) by {
        let j=i+d;
        assert(next[i]==m[j]);
        assert(mobile(a,s,m,j));
        assert(m[j]!=id);
        shift_offset(s,out,m[j],k);
        assert(occupied(a,s,s.index_of(m[j])));
        assert(b.cells[m[j] as int].movable);
        if i>0 {assert(next[i-1]==m[j-1]);}
    }
    assert forall|i:int,j:int| 0<=i<j<next.len() implies #[trigger] in_order(out,next,i,j) by {
        assert(in_order(s,m,i+d,j+d));
        assert(mobile(a,s,m,i+d));
        assert(mobile(a,s,m,j+d));
        assert(m[i+d]!=id && m[j+d]!=id);
        shift_offset(s,out,m[i+d],k);
        shift_offset(s,out,m[j+d],k);
    }
    assert forall|i:int|0<=i<out.len() && #[trigger] b.cells[out[i] as int].movable
        implies next.contains(out[i]) by {
        let p=before_pos(i,k);
        assert(occupied(a,s,p));
        assert(out[i]==s[p] && s[p]!=id);
        assert(a.cells[s[p] as int].movable);
        assert(m.contains(s[p]));
        let j=m.index_of(s[p]);
        assert(0<=j<m.len() && m[j]==s[p]);
        assert(next[j-d]==out[i]);
    }
    if flag && next.len()>0 && k==0 {
        assert(m[0]!=m[m.len()-1]);
    }
    if k!=0 { assert(mobile(a,s,m,m.len()-1)); }
    assert(b.newest==edge(next,next.len()-1));
    assert(b.movable==next.len());
    mobile_cardinality(b,out,next);
}
}

verus! {
spec fn good<T>(q:&AdmissionDeque<T>,s:Seq<usize>,f:Seq<usize>,m:Seq<usize>)->bool {
    linked(q,s,f) && classified(q,s,m)
}

fn empty<T>()->(out:AdmissionDeque<T>)
    ensures good(&out,Seq::empty(),Seq::empty(),Seq::empty()),
{
    reserved_links(0)
}

fn submit<T>(q:&mut AdmissionDeque<T>,value:T,flag:bool,
    Ghost(s):Ghost<Seq<usize>>,Ghost(f):Ghost<Seq<usize>>,Ghost(m):Ghost<Seq<usize>>)
    requires good(old(q),s,f,m),old(q).cells.len()<usize::MAX,
    ensures good(final(q),s.push(fresh(old(q))),remaining(f),added(s,m,fresh(old(q)),flag)),
        final(q).cells[fresh(old(q)) as int].value==Some(value),
        final(q).cells[fresh(old(q)) as int].movable==flag,
        forall|i:int| 0<=i<s.len() ==>
            #[trigger] final(q).cells[s[i] as int].movable==old(q).cells[s[i] as int].movable,
        forall|i:int| 0<=i<s.len() ==> #[trigger] final(q).cells[s[i] as int].value==old(q).cells[s[i] as int].value,
{
    proof {
        if s.len()>0 {assert(occupied(q,s,s.len()-1));}
        if f.len()>0 {
            assert(vacant(q,f,0));
            if s.len()>0 {disjoint(q,s,f,s.len()-1,0);}
        }
        assert(can_push(q));
    }
    q.push_back(value,flag);
    let clear_idle=q.len()==1;
    proof {
        appended_links(old(q),q,s,f,value,flag);
        append_class(old(q),q,s,f,m,value,flag);
        assert(clear_idle==(s.len()==0));
        assert forall|i:int|0<=i<s.len() implies
            #[trigger] q.cells[s[i] as int].movable==old(q).cells[s[i] as int].movable by {
            assert(occupied(old(q),s,i));
            assert(s[i]!=fresh(old(q)));
        }
    }
}
spec fn selection<T>(q:&AdmissionDeque<T>,s:Seq<usize>,m:Seq<usize>,steal:bool)->int {
    if !steal {0} else if m.len()==0 {-1} else {s.index_of(q.newest)}
}
fn receive<T>(q:&mut AdmissionDeque<T>,steal:bool,Ghost(s):Ghost<Seq<usize>>,
    Ghost(f):Ghost<Seq<usize>>,Ghost(m):Ghost<Seq<usize>>)->(v:Option<T>)
    requires good(old(q),s,f,m),
    ensures ({
        let k=selection(old(q),s,m,steal);
        if 0<=k<s.len() {
            &&& v==old(q).cells[s[k] as int].value && v.is_some()
            &&& good(final(q),s.remove(k),seq![s[k]]+f,remaining_mobile(old(q),s,m,k))
            &&& forall|i:int|0<=i<s.len() && i!=k ==>
                #[trigger] final(q).cells[s[i] as int].value==old(q).cells[s[i] as int].value
            &&& forall|i:int|0<=i<s.len() && i!=k ==>
                #[trigger] final(q).cells[s[i] as int].movable==old(q).cells[s[i] as int].movable
            &&& steal ==> old(q).cells[s[k] as int].movable &&
                forall|i:int|k<i<s.len() ==> !#[trigger] old(q).cells[s[i] as int].movable
        } else { *old(q)==*final(q) && v.is_none() }
    }),
{
    let ghost k=selection(q,s,m,steal);
    let ghost id=if steal {q.newest} else {q.head};
    proof {
        if steal && m.len()>0 {
            assert(mobile(q,s,m,m.len()-1));
            assert(0<=k<s.len() && s[k]==id);
            at_id(s,k);
            assert forall|i:int|k<i<s.len() implies !#[trigger] q.cells[s[i] as int].movable by {
                if q.cells[s[i] as int].movable {
                    assert(m.contains(s[i]));
                    let j=m.index_of(s[i]);
                    assert(0<=j<m.len()-1);
                    assert(in_order(s,m,j,m.len()-1));
                    at_id(s,i);
                }
            }
        }
        if 0<=k<s.len() {
            assert(occupied(q,s,k));
            if k>0 { assert(occupied(q,s,k-1)); }
            if k+1<s.len() { assert(occupied(q,s,k+1)); }
            if q.cells[id as int].movable { assert(m.contains(id)); }
            assert(can_unlink(q,id));
        } else {assert(id==END);}
    }
    let out=if steal {q.steal()} else {q.pop_front()};
    let more=!q.is_empty();
    proof {
        if 0<=k<s.len() {
            removed_links(old(q),q,s,f,k,out);
            remove_class(old(q),q,s,f,m,k,out);
            assert(more==(s.len()>1));
            assert forall|i:int|0<=i<s.len() && i!=k implies
                #[trigger] q.cells[s[i] as int].movable==old(q).cells[s[i] as int].movable by {
                assert(occupied(old(q),s,i));
                assert(s[i]!=s[k]);
            }
        } else {
            assert(more==(s.len()>0));
        }
    }
    out
}
}
