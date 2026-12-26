// A projection of successful lane updates, independent of actor identity.
// The oldest policy may skip only pinned predecessors.
verus! {
pub enum Mutation {
    Keep,
    Append(u8),
    Remove(int,bool),
}
pub closed spec fn row_step(w:u64,v:u64,m:Mutation)->bool {
    let a=rows(w);
    let b=rows(v);
    match m {
        Mutation::Keep=>a==b,
        Mutation::Append(t)=>b==a.push(t) && b.len()<=7,
        Mutation::Remove(i,oldest)=>0<=i<a.len() && b==a.remove(i) &&
            (oldest ==> a[i]<128 && forall|j:int|0<=j<i ==> #[trigger] a[j]>=128),
    }
}

spec fn priority(m:Mutation)->bool {
    match m {
        Mutation::Remove(_,oldest)=>oldest || cfg!(count_newest_control),
        _=>false,
    }
}

spec fn took(w:u64,m:Mutation,id:u8)->bool {
    match m {Mutation::Remove(i,_)=>rows(w)[i]==id,_=>false}
}

proof fn survivor_step(w:u64,v:u64,m:Mutation,id:u8,n:int)->(k:int)
    requires row_step(w,v,m),id<7,0<=n<rows(w).len(),rows(w)[n]==id,!took(w,m,id),
    ensures 0<=k<rows(v).len(),rows(v)[k]==id,k<=n,priority(m) ==> k<n,
{
    match m {
        Mutation::Keep|Mutation::Append(_)=>n,
        Mutation::Remove(i,oldest)=>{
            rows(w).remove_ensures(i);
            if oldest && n<i {assert(rows(w)[n]>=128);}
            if i<n {n-1} else {n}
        }
    }
}
}
