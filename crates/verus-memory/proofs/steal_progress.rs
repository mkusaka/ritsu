#![feature(proc_macro_hygiene)]
include!("support/steal.rs");
include!("support/queue_service.rs");

verus! {
fn push<T>(slots:&mut [Option<T>],head:usize,len:&mut usize,x:T,Ghost(q):Ghost<Seq<T>>)
    ->(out:Result<(),T>)
    requires represents(old(slots)@,head,*old(len),q),
    ensures exists|next:Seq<T>| #[trigger] represents(final(slots)@,head,*final(len),next)
        && edit(q,None,next) && (out.is_err() ==> next==q && out==Err::<(),T>(x)),
{
    let out=enqueue(slots,head,len,x,Ghost(q));
    if out.is_ok() {
        assert(edit(q,None,q.push(x)));
    } else {
        assert(edit(q,None,q));
    }
    out
}

fn owner<T>(slots:&mut [Option<T>],head:&mut usize,len:&mut usize,Ghost(q):Ghost<Seq<T>>)
    ->(out:Option<T>)
    requires represents(old(slots)@,*old(head),*old(len),q),
    ensures if q.len()==0 {
        out.is_none() && represents(final(slots)@,*final(head),*final(len),q) && edit(q,None,q)
    } else {
        out==Some(q[0]) && represents(final(slots)@,*final(head),*final(len),q.skip(1))
            && edit(q,Some(0int),q.skip(1))
    },
{
    let result=dequeue(slots,head,len,Ghost(q));
    proof {if q.len()>0 {q.remove_ensures(0);assert(q.skip(1) =~= q.remove(0));}}
    result
}

fn thief<T,F:Fn(&T)->bool>(slots:&mut [Option<T>],head:&mut usize,len:&mut usize,eligible:F,
    Ghost(q):Ghost<Seq<T>>,Ghost(accept):Ghost<spec_fn(T)->bool>)->(out:Option<T>)
    requires represents(old(slots)@,*old(head),*old(len),q),
        forall|x:&T| #[trigger] eligible.requires((x,)),
        forall|x:&T,y:bool| #[trigger] eligible.ensures((x,),y) ==> y==accept(*x),
    ensures if out.is_none() {
        represents(final(slots)@,*final(head),*final(len),q) && edit(q,None,q)
    } else {
        exists|k:int| 0<=k<q.len() && out==Some(q[k]) &&
            #[trigger] edit(q,Some(k),q.remove(k)) &&
            represents(final(slots)@,*final(head),*final(len),q.remove(k))
    },
{
    let result=steal(slots,head,len,eligible,Ghost(q),Ghost(accept));
    proof {
        if result.is_some() {
            let i=choose|i:usize| #[trigger] chooses(q,accept,Some(i)) && result==Some(q[i as int])
                && represents(slots@,*head,*len,q.remove(i as int));
            assert(edit(q,Some(i as int),q.remove(i as int)));
        }
    }
    result
}
}

include!("support/scan_history.rs");
