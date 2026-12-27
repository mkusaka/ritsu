include!("storage.rs");
include!("../src/ring_steps.rs");
verus! {
spec fn pos(h:int,i:int,c:int)->int {
    if h+i<c {h+i} else {h+i-c}
}
spec fn represents<T>(v:Seq<Option<T>>,h:usize,n:usize,q:Seq<T>)->bool {
    &&& if v.len()==0 {h==0} else {h<v.len()}
    &&& q.len()==n && n<=v.len()
    &&& forall|i:int| 0<=i<v.len() ==> #[trigger] v[pos(h as int,i,v.len() as int)]
        == if i<n {Some(q[i])} else {None}
}
}

verus! {
proof fn new_ring<T>(v:Seq<Option<T>>)
    requires forall|i:int| 0<=i<v.len() ==> #[trigger] v[i].is_none(),
    ensures represents(v,0,0,Seq::empty()),
{
    assert forall|i:int| 0<=i<v.len() implies #[trigger] v[pos(0,i,v.len() as int)]==None::<T> by {
        assert(pos(0,i,v.len() as int)==i);
    }
}

fn enqueue<T>(slots:&mut [Option<T>],head:usize,len:&mut usize,x:T,Ghost(q):Ghost<Seq<T>>)
    ->(out:Result<(),T>)
    requires represents(old(slots)@,head,*old(len),q),
    ensures final(slots).len()==old(slots).len(),
        if *old(len)==old(slots).len() {
            out==Err::<(),T>(x) && represents(final(slots)@,head,*final(len),q)
        } else {
            out==Ok::<(),T>(()) && represents(final(slots)@,head,*final(len),q.push(x))
        },
{
    let ghost h=head as int;
    let ghost c=slots.len() as int;
    let ghost n=*len as int;
    proof {
        if n<c { assert(slots@[pos(h,n,c)].is_none()); }
    }
    let result=push_slot(slots,head,len,x);
    proof {
        if n<c {
            assert forall|i:int| 0<=i<c implies #[trigger] slots@[pos(h,i,c)]==
                if i<*len {Some(q.push(x)[i])} else {None} by {
                assert(0<=pos(h,i,c)<c);
                if i!=n {
                    assert(pos(h,i,c)!=pos(h,n,c));
                    assert(old(slots)@[pos(h,i,c)]==slots@[pos(h,i,c)]);
                }
            }
        }
    }
    result
}

fn dequeue<T>(slots:&mut [Option<T>],head:&mut usize,len:&mut usize,Ghost(q):Ghost<Seq<T>>)
    ->(out:Option<T>)
    requires represents(old(slots)@,*old(head),*old(len),q),
    ensures final(slots).len()==old(slots).len(),
        if q.len()==0 {
            out.is_none() && represents(final(slots)@,*final(head),*final(len),q)
        } else {
            out==Some(q[0]) && represents(final(slots)@,*final(head),*final(len),q.skip(1))
        },
{
    let ghost h=*head as int;
    let ghost c=slots.len() as int;
    let result=pop_slot(slots,head,len);
    proof {
        if q.len()>0 {
            assert(pos(h,0,c)==h);
            assert(old(slots)@[pos(h,0,c)]==Some(q[0]));
            assert forall|i:int| 0<=i<c implies #[trigger] slots@[pos(*head as int,i,c)]==
                if i<*len {Some(q.skip(1)[i])} else {None} by {
                if i+1<c {
                    assert(pos(*head as int,i,c)==pos(h,i+1,c));
                    assert(pos(h,i+1,c)!=h);
                    assert(slots@[pos(*head as int,i,c)]==old(slots)@[pos(h,i+1,c)]);
                } else {
                    assert(pos(*head as int,i,c)==h);
                }
            }
        }
    }
    result
}
}
