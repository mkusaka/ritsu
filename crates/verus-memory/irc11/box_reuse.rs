// Consumers can delay reconstruction past arbitrarily many subsequent
// exchanges. Pointer equality alone never identifies the receipt.
include!("box_raw.rs");
verus! {
proof fn distance<T>(c:Seq<Rmw<*mut T>>,i:int,j:int)
    requires chain(c,i,j),
    ensures c[j].op.load_timestamp==c[i].op.load_timestamp+(j-i),
    decreases j-i,
{
    reveal(linked);
    if i<j {distance(c,i,j-1);}
}

proof fn distinct(a:nat,b:nat,x:nat,y:nat)
    requires a<b,x==a+1,y==b+1,
    ensures x!=b+1,y!=a+1,
{}

spec fn receipt<T>(c:Seq<Rmw<*mut T>>,i:int,b:&Published<T>,p:*mut T)->bool {
    &&& 0<=i && i+1<c.len()
    &&& occupied(b) && b.put==c[i]
    &&& c[i+1].order==exchange() && c[i+1].next==ptr_null_mut::<T>()
    &&& p==c[i+1].previous
}

fn delayed<T>(first:*mut T,second:*mut T,Tracked(a):Tracked<Published<T>>,Tracked(b):Tracked<Published<T>>,
    Ghost(c):Ghost<Seq<Rmw<*mut T>>>,Ghost(i):Ghost<int>,Ghost(j):Ghost<int>)->(out:(T,T))
    requires i+1<j,chain(c,i,j+1),receipt(c,i,&a,first),receipt(c,j,&b,second),
    ensures out.0==a.payload.body.value(),out.1==b.payload.body.value(),
        first.addr()==second.addr() ==> size_of::<T>()==0,
        !adjacent(a.put,c[j+1]),!adjacent(b.put,c[i+1]),
        c[i+1].end.contains(a.initialized),c[j+1].end.contains(b.initialized),
{
    let tracked mut earlier=a;
    proof {
        reveal(linked);
        distance(c,i,j);
        link(c[i],c[i+1]);
        link(c[j],c[j+1]);
        distinct(a.put.op.load_timestamp,b.put.op.load_timestamp,
            c[i+1].op.load_timestamp,c[j+1].op.load_timestamp);
        assert(!adjacent(a.put,c[j+1]));
        assert(!adjacent(b.put,c[i+1]));
        if size_of::<T>()>0 {
            earlier.payload.body.is_disjoint(&b.payload.body);
            assert(first.addr()!=second.addr());
        }
    }
    let later=claim(second,Tracked(b),Ghost(c[j+1]));
    let original=claim(first,Tracked(earlier),Ghost(c[i+1]));
    (original,later)
}
}
