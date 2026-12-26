include!("wheel.rs");
include!("../src/wheel_links.rs");

verus! {
type Patches<K> = (Option<(K, Option<K>)>, Option<(K, Option<K>)>);
spec fn get<K>(s:Seq<K>,i:int)->Option<K> {
    if 0<=i<s.len() {Some(s[i])} else {None}
}
spec fn write<K>(key:Option<K>,to:Option<K>)->Option<(K,Option<K>)> {
    match key {Some(k)=>Some((k,to)),None=>None}
}
spec fn patch<K>(key:K,prev:Option<K>,op:Option<(K,Option<K>)>)->Option<K> {
    match op {Some((k,value)) if k==key =>value,_=>prev}
}
}
macro_rules! check_links {
    (fn append<K:Copy>($a:ident:&mut Option<K>,$b:ident:&mut Option<K>,$k:ident:K)
          ->Option<(K,Option<K>)> $x:block
     fn detach<K:Copy>($c:ident:&mut Option<K>,$d:ident:&mut Option<K>,$l:ident:Option<K>,$r:ident:Option<K>)
          ->Patches<K> $y:block) => {
        verus! {
            fn append<K:Copy>($a:&mut Option<K>,$b:&mut Option<K>,$k:K)
                ->(out:Option<(K,Option<K>)>)
                ensures out==write(*old($b),Some($k)), *final($b)==Some($k),
                    *final($a)==(if old($b).is_none(){Some($k)}else{*old($a)}),
            $x
            fn detach<K:Copy>($c:&mut Option<K>,$d:&mut Option<K>,$l:Option<K>,$r:Option<K>)
                ->(out:Patches<K>)
                ensures out==(write($l,$r),write($r,$l)),
                    *final($c)==(if $l.is_none(){$r}else{*old($c)}),
                    *final($d)==(if $r.is_none(){$l}else{*old($d)}),
            $y
        }
    };
}
wheel_links!(check_links);

verus! {
fn register<K:Copy>(head:&mut Option<K>,tail:&mut Option<K>,key:K,Ghost(s):Ghost<Seq<K>>)
    requires s.no_duplicates(),!s.contains(key),
        *old(head)==get(s,0),*old(tail)==get(s,s.len()-1),
{
    let op=append(head,tail,key);
    let ghost next=s.push(key);
    assert(next.no_duplicates());
    assert(*head==get(next,0) && *tail==get(next,next.len()-1));
    assert(head.is_some());
    assert(get(next,next.len()-2)==*old(tail));
    assert(get(next,next.len() as int).is_none());
    assert forall|i:int|0<=i<s.len() implies
        get(next,i-1)==get(s,i-1) &&
        get(next,i+1)==patch(s[i],get(s,i+1),op) by {
        if i+1<s.len() {assert(s[i]!=s[s.len()-1]);}
    }
}

fn cancel<K:Copy>(head:&mut Option<K>,tail:&mut Option<K>,prev:Option<K>,next:Option<K>,
    Ghost(s):Ghost<Seq<K>>,Ghost(i):Ghost<int>)
    requires s.no_duplicates(),0<=i<s.len(),
        *old(head)==get(s,0),*old(tail)==get(s,s.len()-1),
        prev==get(s,i-1),next==get(s,i+1),
{
    let (l,r)=detach(head,tail,prev,next);
    let ghost rest=s.remove(i);
    assert(rest.no_duplicates());
    assert(!rest.contains(s[i]));
    assert(*head==get(rest,0) && *tail==get(rest,rest.len()-1));
    assert(head.is_none()==(s.len()==1));
    assert forall|j:int|0<=j<rest.len() implies ({
        let k=if j<i {j} else {j+1};
        &&& #[trigger] rest[j]==s[k]
        &&& get(rest,j-1)==patch(s[k],get(s,k-1),r)
        &&& get(rest,j+1)==patch(s[k],get(s,k+1),l)
    }) by {
        let k=if j<i {j} else {j+1};
        if i>0 && k!=i-1 {assert(s[k]!=s[i-1]);}
        if i+1<s.len() && k!=i+1 {assert(s[k]!=s[i+1]);}
    }
}
}
