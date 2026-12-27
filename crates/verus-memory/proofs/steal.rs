include!("erase.rs");
include!("support/erase_prefix.rs");
include!("../src/steal_steps.rs");
verus! {
spec fn chooses<T>(q:Seq<T>,accept:spec_fn(T)->bool,index:Option<usize>)->bool {
    match index {
        Some(i)=>i<q.len() && accept(q[i as int]) &&
            forall|j:int| i<j<q.len() ==> !accept(#[trigger] q[j]),
        None=>forall|j:int|0<=j<q.len() ==> !accept(#[trigger] q[j]),
    }
}
}
macro_rules! scan {
    (fn newest_slot<T,F:FnMut(&T)->bool>($s:ident:&[Option<T>],$h:ident:usize,$n:ident:usize,
        mut $f:ident:F)->Option<usize> {
        let mut $i:ident=$len:ident;
        let $split:ident=$edge:expr;
        while $upper:ident>$limit:ident $wrapped:block
        while $k:ident>0 $body:block
        None
    }) => {
        verus! {
            fn newest_slot<T,F:Fn(&T)->bool>($s:&[Option<T>],$h:usize,$n:usize,$f:F,
                Ghost(q):Ghost<Seq<T>>,Ghost(accept):Ghost<spec_fn(T)->bool>)->(out:Option<usize>)
                requires represents($s@,$h,$n,q),
                    forall|x:&T| #[trigger] $f.requires((x,)),
                    forall|x:&T,y:bool| #[trigger] $f.ensures((x,),y) ==> y==accept(*x),
                ensures chooses(q,accept,out),
            {
                let mut $i=$len;
                let $split=$edge;
                while $upper>$limit
                    invariant $i<=$n,$split==$s.len()-$h,represents($s@,$h,$n,q),
                        forall|x:&T| #[trigger] $f.requires((x,)),
                        forall|x:&T,y:bool| #[trigger] $f.ensures((x,),y) ==> y==accept(*x),
                        forall|j:int| $i<=j<q.len() ==> !accept(#[trigger] q[j]),
                    decreases $i,
                {
                    assert($s@[pos($h as int,$i-1,$s.len() as int)]==Some(q[$i-1]));
                    $wrapped
                }
                while $k>0
                    invariant $i<=$n,$i<=$split,$split==$s.len()-$h,represents($s@,$h,$n,q),
                        forall|x:&T| #[trigger] $f.requires((x,)),
                        forall|x:&T,y:bool| #[trigger] $f.ensures((x,),y) ==> y==accept(*x),
                        forall|j:int| $i<=j<q.len() ==> !accept(#[trigger] q[j]),
                    decreases $i,
                {
                    assert($s@[pos($h as int,$i-1,$s.len() as int)]==Some(q[$i-1]));
                    $body
                }
                None
            }
        }
    };
}
steal_steps!(scan);

verus! {
fn steal<T,F:Fn(&T)->bool>(slots:&mut [Option<T>],head:&mut usize,len:&mut usize,eligible:F,
    Ghost(q):Ghost<Seq<T>>,Ghost(accept):Ghost<spec_fn(T)->bool>)->(out:Option<T>)
    requires represents(old(slots)@,*old(head),*old(len),q),
        forall|x:&T| #[trigger] eligible.requires((x,)),
        forall|x:&T,y:bool| #[trigger] eligible.ensures((x,),y) ==> y==accept(*x),
    ensures final(slots).len()==old(slots).len(),
        if out.is_none() {
            chooses(q,accept,None) && final(slots)@==old(slots)@ &&
                *final(head)==*old(head) && *final(len)==*old(len)
        } else {
            *final(len)+1==*old(len) &&
            exists|i:usize| #[trigger] chooses(q,accept,Some(i)) && out==Some(q[i as int])
                && represents(final(slots)@,*final(head),*final(len),q.remove(i as int))
        },
{
    let choice=newest_slot(slots,*head,*len,eligible,Ghost(q),Ghost(accept));
    let selected=match choice {None=>return None, Some(i)=>i};
    let out=remove_choice(slots,head,len,selected,Ghost(q));
    assert(chooses(q,accept,Some(selected)));
    out
}
}

verus! {
fn remove_choice<T>(slots:&mut [Option<T>],head:&mut usize,len:&mut usize,
    selected:usize,Ghost(q):Ghost<Seq<T>>)->(out:Option<T>)
    requires represents(old(slots)@,*old(head),*old(len),q),selected<*old(len),
    ensures out==Some(q[selected as int]),*final(len)+1==*old(len),
        final(slots).len()==old(slots).len(),
        represents(final(slots)@,*final(head),*final(len),q.remove(selected as int)),
{
    remove_selected!(selected,*len,
        verus_exec_expr!({
            let value=dequeue(slots,head,len,Ghost(q));
            proof {q.remove_ensures(0);assert(q.skip(1) =~= q.remove(0));}
            value
        }),
        verus_exec_expr!({
            assert(selected<=*len-1-selected);
            erase_prefix(slots,head,len,selected,Ghost(q))
        }),
        verus_exec_expr!({
            assert(*len-1-selected<=selected);
            erase_slot(slots,*head,len,selected,Ghost(q))
        }),
    )
}
}
