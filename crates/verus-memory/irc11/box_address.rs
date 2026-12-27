// The weak verifier has no AtomicPtr. Execute the address component
// of each AcqRel swap and keep provenance in the exclusive PCell.
// No integer is converted back into a pointer.
include!("transport.rs");
include!("../proofs/support/history_dense.rs");
include!("../proofs/support/raw_box.rs");
include!("../src/box_extract.rs");
use vstd::cell::pcell::PCell;
use vstd::thread_view::{ViewSeen,ReleaseViewSeen};

macro_rules! address_order {
    ($swap:ident,$read:ident,$reserve:ident,$give:ident) => {
        verus! {const EXCHANGE:Ordering=Ordering::$swap;}
    };
}
box_orderings!(address_order);

verus! {
fn exchange_address(a:&PAtomicWeakUsize,next:usize,
    Tracked(pt):Tracked<&mut AtomicPointsTo<usize>>,Tracked(view):Tracked<&mut ViewSeen>)
    ->(out:(usize,Ghost<Rmw<usize>>))
    requires a.loc()==old(pt).loc(),
    ensures a.loc()==final(pt).loc(),valid(out.1@),out.1@.order==exchange(),
        out.1@.before==*old(pt),out.1@.after==*final(pt),
        out.1@.previous==out.0,out.1@.next==next,
        out.1@.start==old(view)@,out.1@.end==final(view)@,
{
    let ghost before=*pt;
    let ghost start=view@;
    let tracked rel=ReleaseViewSeen::new();
    let (previous,Tracked(acq),Ghost(op))=a.swap(next,EXCHANGE,
        Tracked(&mut *view),Tracked(rel),Tracked(&mut *pt));
    let ghost c=Rmw{before,after:*pt,start,end:view@,previous,next,
        release:rel@,acquire:acq@,op,order:EXCHANGE};
    (previous,Ghost(c))
}

fn transfer_address<T>(value:T,sender:Tracked<ViewSeen>,Tracked(worker):Tracked<ViewSeen>)
    ->(out:(T,Tracked<ViewSeen>,Tracked<ViewSeen>))
    ensures out.0==value,out.1@@.contains(sender@@),out.2@@.contains(out.1@@),
{
    let (raw,owned)=pack(value);
    let (cell,Tracked(mut permission))=PCell::new(core::ptr::null_mut::<T>());
    let (address,Tracked(mut points),Tracked(mut writer),Ghost(base))=
        PAtomicWeakUsize::new_incl(0,sender);
    let (old_word,Ghost(put))=exchange_address(&address,raw.addr(),
        Tracked(&mut points),Tracked(&mut writer));
    proof {extend(put,base,base,0usize);}
    let grant=Tracked(&mut permission);
    let (previous,vacant)=box_install!(box_swap!(put cell,raw,weak grant));
    assert(vacant && previous.addr()==old_word);
    assert(put.next==raw.addr());
    assert(put.next==(*permission.value()).addr());

    let tracked mut reader=worker;
    let (observed,Ghost(take))=exchange_address(&address,0,
        Tracked(&mut points),Tracked(&mut reader));
    proof {
        extend(take,base,base+1,raw.addr());
        parameters();
        reveal(linked);
        visible(seq![put,take],0,1);
        ThreadView::contains_trans(reader@,put.start,sender@@);
    }
    let actual=box_swap!(take cell,T,weak verus_exec_expr!(Tracked(&mut permission)));
    assert(actual==raw && actual.addr()==observed);
    assert(take.next==(*permission.value()).addr());
    // A later empty take acquires the first removal. It cannot touch
    // the old allocation even while the first receipt remains live.
    let (again,Ghost(duplicate))=exchange_address(&address,0,
        Tracked(&mut points),Tracked(&mut writer));
    proof {
        extend(duplicate,base,base+2,0usize);
        parameters();
        link(take,duplicate);
        ThreadView::contains_strict_contains(duplicate.op.store_message_view,duplicate.op.load_message_view);
        ThreadView::contains_trans(duplicate.op.store_message_view,take.op.store_message_view,take.end);
        ThreadView::contains_trans(writer@,duplicate.op.store_message_view,take.end);
    }
    let empty=box_swap!(take cell,T,weak verus_exec_expr!(Tracked(&mut permission)));
    assert(empty.addr()==again && again==0);
    assert(duplicate.next==(*permission.value()).addr());
    let repeated=box_extract!(empty,verus_exec_expr!({assert(false);empty}));
    assert(repeated.is_none());
    let result=box_extract!(actual,consume(actual,owned)).unwrap();
    (result,Tracked(reader),Tracked(writer))
}
}
