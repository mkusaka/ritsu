#![feature(proc_macro_hygiene)]
include!("support/owned_cursor.rs");
include!("../src/position_steps.rs");

macro_rules! position_check {
    (fn attach<F,B,E>($d:ident:Result<F,E>,$b:ident:B)->Result<(F,B),(E,B)> $body:block
     pub(crate) fn release_descriptor<F,B>($f:ident:F,$l:ident:B)->B {
        drop($close:ident);
        $ret:ident
    }) => {
        verus! {
            fn attach<F,B,E>($d:Result<F,E>,$b:B)->(out:Result<(F,B),(E,B)>)
                ensures out==match $d {Ok(f)=>Ok((f,$b)),Err(e)=>Err((e,$b))},
            $body
            pub(crate) fn release_descriptor<T>($f:PPtr<T>,$l:PPtr<T>,Tracked(right):Tracked<PointsTo<T>>)
                ->(out:(T,PPtr<T>))
                requires right.pptr()==$f, right.is_init(),
                ensures out==(right.value(),$l),
            {
                let value=$close.into_inner(Tracked(right));
                (value,$ret)
            }
        }
    };
}
position_steps!(position_check);

verus! {
// A positioned request never consumes the serial permit. Model two
// concurrent requests across close, two accepted and dispatched in either order.
// The independent duplicate rights come from the OS clone boundary.
fn across_close<T>(cursor:T,permit:T,first:T,second:T,a:T,b:T,reverse:bool)
    ->(out:(T,T,T,T,T,T))
    ensures out==(cursor,permit,first,second,a,b),
{
    let (handle,Tracked(h))=PPtr::new(cursor);
    let (serial,Tracked(s))=PPtr::new(permit);
    let (d1,Tracked(f1))=PPtr::new(first);
    let (d2,Tracked(f2))=PPtr::new(second);
    let (loan1,Tracked(r1))=PPtr::new(a);
    let (loan2,Tracked(r2))=PPtr::new(b);
    let x=attach(Ok::<_,()>(d1),loan1).ok().unwrap();
    let y=attach(Ok::<_,()>(d2),loan2).ok().unwrap();
    let (fd,credit,(x,y))=release_cursor(handle,serial,(x,y),Tracked(h),Tracked(s));
    let (u,v)=if reverse {
        let v=release_descriptor(y.0,y.1,Tracked(f2));
        let u=release_descriptor(x.0,x.1,Tracked(f1));
        (u,v)
    } else {
        let u=release_descriptor(x.0,x.1,Tracked(f1));
        let v=release_descriptor(y.0,y.1,Tracked(f2));
        (u,v)
    };
    (fd,credit,u.0,v.0,u.1.into_inner(Tracked(r1)),v.1.into_inner(Tracked(r2)))
}
}
