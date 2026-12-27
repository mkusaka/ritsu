// Equal payloads may produce different answers at successive probes.
// None models an interrupted callback, without modeling Rust unwinding.
verus! {
spec fn stops(replies:Seq<Option<bool>>,i:usize,reply:Option<bool>)->bool {
    &&& i<replies.len()
    &&& replies[replies.len()-1-i]==reply
    &&& forall|k:int|0<=k<replies.len()-1-i ==> #[trigger] replies[k]==Some(false)
}
spec fn observed_scan(replies:Seq<Option<bool>>,out:Result<Option<usize>,usize>)->bool {
    match out {
        Ok(Some(i))=>stops(replies,i,Some(true)),
        Err(i)=>stops(replies,i,None),
        Ok(None)=>forall|k:int|0<=k<replies.len() ==> #[trigger] replies[k]==Some(false),
    }
}
}

macro_rules! ordered_scan {
    (fn newest_slot<T,F:FnMut(&T)->bool>($s:ident:&[Option<T>],$h:ident:usize,$n:ident:usize,
        mut $f:ident:F)->Option<usize> {
        let mut $i:ident=$len:ident;
        let $split:ident=$edge:expr;
        while $upper:ident>$limit:ident {
            $u:ident-=1;
            if $first:ident($wrapped:expr) {return Some($high:expr);}
        }
        while $k:ident>0 {
            $v:ident-=1;
            if $second:ident($front:expr) {return Some($low:expr);}
        }
        None
    }) => {
        verus! {
        fn ordered_scan<T,F:Fn(usize,&T)->Option<bool>>(
            $s:&[Option<T>],$h:usize,$n:usize,$f:F,
            Ghost(q):Ghost<Seq<T>>,Ghost(replies):Ghost<Seq<Option<bool>>>,
        )->(out:Result<Option<usize>,usize>)
            requires represents($s@,$h,$n,q),replies.len()==q.len(),
                forall|j:usize,x:&T| #[trigger] $f.requires((j,x)),
                forall|j:usize,x:&T,y:Option<bool>| j<q.len() && *x==q[q.len()-1-j] &&
                    #[trigger] $f.ensures((j,x),y) ==> y==replies[j as int],
            ensures observed_scan(replies,out),
        {
            let mut $i=$len;
            let $split=$edge;
            while $upper>$limit
                invariant $i<=$n,$split==$s.len()-$h,represents($s@,$h,$n,q),replies.len()==q.len(),
                    forall|j:usize,x:&T| #[trigger] $f.requires((j,x)),
                    forall|j:usize,x:&T,y:Option<bool>| j<q.len() && *x==q[q.len()-1-j] &&
                        #[trigger] $f.ensures((j,x),y) ==> y==replies[j as int],
                    forall|j:int|0<=j<q.len()-$i ==> #[trigger] replies[j]==Some(false),
                decreases $i,
            {
                assert($s@[pos($h as int,$i-1,$s.len() as int)]==Some(q[$i-1]));
                $u-=1;
                let argument=$wrapped;
                assert(*argument==q[$i as int]);
                let ordinal=$n-1-$i;
                let response=$first(ordinal,argument);
                assert(response==replies[ordinal as int]);
                match response {
                    Some(true)=>return Ok(Some($high)),
                    None=>return Err($i),
                    Some(false)=>{},
                }
            }
            while $k>0
                invariant $i<=$n,$i<=$split,$split==$s.len()-$h,represents($s@,$h,$n,q),replies.len()==q.len(),
                    forall|j:usize,x:&T| #[trigger] $f.requires((j,x)),
                    forall|j:usize,x:&T,y:Option<bool>| j<q.len() && *x==q[q.len()-1-j] &&
                        #[trigger] $f.ensures((j,x),y) ==> y==replies[j as int],
                    forall|j:int|0<=j<q.len()-$i ==> #[trigger] replies[j]==Some(false),
                decreases $i,
            {
                assert($s@[pos($h as int,$i-1,$s.len() as int)]==Some(q[$i-1]));
                $v-=1;
                let argument=$front;
                assert(*argument==q[$i as int]);
                let ordinal=$n-1-$i;
                let response=$second(ordinal,argument);
                assert(response==replies[ordinal as int]);
                match response {
                    Some(true)=>return Ok(Some($low)),
                    None=>return Err($i),
                    Some(false)=>{},
                }
            }
            Ok(None)
        }
        }
    };
}
steal_steps!(ordered_scan);

verus! {
fn observed_steal<T,F:Fn(usize,&T)->Option<bool>>(
    slots:&mut [Option<T>],head:&mut usize,len:&mut usize,eligible:F,
    Ghost(q):Ghost<Seq<T>>,Ghost(replies):Ghost<Seq<Option<bool>>>,
)->(out:Result<Option<T>,usize>)
    requires represents(old(slots)@,*old(head),*old(len),q),replies.len()==q.len(),
        forall|j:usize,x:&T| #[trigger] eligible.requires((j,x)),
        forall|j:usize,x:&T,y:Option<bool>| j<q.len() && *x==q[q.len()-1-j] &&
            #[trigger] eligible.ensures((j,x),y) ==> y==replies[j as int],
    ensures final(slots).len()==old(slots).len(),
        match out {
            Ok(Some(v))=>*final(len)+1==*old(len) &&
                exists|i:usize| #[trigger] stops(replies,i,Some(true)) && v==q[i as int]
                    && represents(final(slots)@,*final(head),*final(len),q.remove(i as int)),
            _=>final(slots)@==old(slots)@ && *final(head)==*old(head) && *final(len)==*old(len)
                && match out {
                    Err(i)=>stops(replies,i,None),
                    _=>observed_scan(replies,Ok(None)),
                },
        },
{
    let selected=match ordered_scan(slots,*head,*len,eligible,Ghost(q),Ghost(replies)) {
        Err(i)=>return Err(i),
        Ok(None)=>return Ok(None),
        Ok(Some(i))=>i,
    };
    assert(stops(replies,selected,Some(true)));
    let result=if selected==0 {
        let value=dequeue(slots,head,len,Ghost(q));
        proof {q.remove_ensures(0);assert(q.skip(1) =~= q.remove(0));}
        value
    } else if selected<*len/2 {
        erase_prefix(slots,head,len,selected,Ghost(q))
    } else {
        erase_slot(slots,*head,len,selected,Ghost(q))
    };
    assert(result==Some(q[selected as int]));
    Ok(result)
}
}
