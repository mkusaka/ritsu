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

// At every boundary the word history stores the address of the typed
// cell. Only that cell's optional linear receipt authorizes recovery.
verus! {
tracked struct Mirror<T> {
    tracked ptr:vstd::cell::pcell::PointsTo<*mut T>,
    tracked word:AtomicPointsTo<usize>,
    tracked receipt:Option<RawBox<T>>,
    ghost base:nat,
    ghost last:nat,
}

spec fn represents<T>(p:*mut T,b:&Option<RawBox<T>>)->bool {
    match *b {
        None=>p==core::ptr::null_mut::<T>(),
        Some(raw)=>allocated(p,&raw),
    }
}

spec fn aligned_address<T>(slot:&PCell<*mut T>,address:&PAtomicWeakUsize,s:&Mirror<T>)->bool {
    &&& s.ptr.id()==slot.id() && s.word.loc()==address.loc()
    &&& represents(*s.ptr.value(),&s.receipt)
    &&& frontier(s.word,s.base,s.last,(*s.ptr.value()).addr())
}

fn empty_address<T>(caller:Tracked<ViewSeen>)
    ->(out:(PCell<*mut T>,PAtomicWeakUsize,Tracked<Mirror<T>>,Tracked<ViewSeen>))
    ensures aligned_address(&out.0,&out.1,&out.2@),out.2@.receipt.is_none(),
        out.3@@.contains(caller@@),out.2@.last==out.2@.base,
{
    let (cell,Tracked(ptr))=PCell::new(core::ptr::null_mut::<T>());
    let (word,Tracked(points),view,Ghost(base))=PAtomicWeakUsize::new_incl(0,caller);
    let tracked state=Mirror{ptr,word:points,receipt:None,base,last:base};
    (cell,word,Tracked(state),view)
}

fn move_address<T>(slot:&PCell<*mut T>,address:&PAtomicWeakUsize,next:*mut T,
    Tracked(incoming):Tracked<Option<RawBox<T>>>,Tracked(s):Tracked<&mut Mirror<T>>,
    Tracked(view):Tracked<&mut ViewSeen>)
    ->(out:(*mut T,Tracked<Option<RawBox<T>>>,Ghost<Rmw<usize>>))
    requires aligned_address(slot,address,old(s)),represents(next,&incoming),
        incoming.is_none() || old(s).receipt.is_none(),
    ensures aligned_address(slot,address,final(s)),
        final(s).base==old(s).base,final(s).last==old(s).last+1,
        final(s).receipt==incoming,*final(s).ptr.value()==next,
        out.0==*old(s).ptr.value(),out.1@==old(s).receipt,represents(out.0,&out.1@),
        valid(out.2@),out.2@.order==exchange(),out.2@.op.load_timestamp==old(s).last,
        out.2@.previous==out.0.addr(),out.2@.next==next.addr(),
        out.2@.before==old(s).word,out.2@.after==final(s).word,
        out.2@.start==old(view)@,out.2@.end==final(view)@,
{
    let (prior,Ghost(event))=exchange_address(address,next.addr(),
        Tracked(&mut s.word),Tracked(&mut *view));
    proof {extend(event,s.base,s.last,(*s.ptr.value()).addr());}
    let grant=Tracked(&mut s.ptr);
    let previous=if next.addr()==0 {
        assert(incoming.is_none());
        box_swap!(take slot,T,weak grant)
    } else {
        assert(old(s).receipt.is_none());
        let (p,vacant)=box_install!(box_swap!(put slot,next,weak grant));
        assert(vacant);
        p
    };
    assert(previous.addr()==prior);
    let tracked mut returned=incoming;
    proof {
        vstd::modes::tracked_swap(&mut returned,&mut s.receipt);
        s.last=s.last+1;
    }
    assert(s.receipt==incoming);
    (previous,Tracked(returned),Ghost(event))
}
}

// The first receipt is deliberately kept until after its cell has
// been reused. Address equality, possible for ZSTs, is irrelevant.
verus! {
#[verifier::spinoff_prover]
fn recycle_address<T>(a:T,b:T,sender:Tracked<ViewSeen>,Tracked(worker):Tracked<ViewSeen>)
    ->(out:(T,T,Tracked<ViewSeen>))
    ensures out.0==a,out.1==b,out.2@@.contains(sender@@),
{
    let (slot,address,Tracked(mut state),Tracked(mut writer))=empty_address::<T>(sender);
    let tracked mut reader=worker;
    let empty=core::ptr::null_mut::<T>();
    let (p,Tracked(first))=pack(a);
    let (_,_,Ghost(put))=move_address(&slot,&address,p,Tracked(Some(first)),
        Tracked(&mut state),Tracked(&mut writer));
    let (old,Tracked(earlier),Ghost(take))=move_address(&slot,&address,empty,Tracked(None),
        Tracked(&mut state),Tracked(&mut reader));
    assert(earlier==Some(first) && old==p);

    let (q,Tracked(second))=pack(b);
    let (_,_,Ghost(refill))=move_address(&slot,&address,q,Tracked(Some(second)),
        Tracked(&mut state),Tracked(&mut writer));
    let previous:Tracked<RawBox<T>>=Tracked(earlier.tracked_unwrap());
    let left=box_extract!(old,consume(old,previous)).unwrap();
    assert(state.receipt==Some(second));
    let (new_ptr,Tracked(later),Ghost(drain))=move_address(&slot,&address,empty,Tracked(None),
        Tracked(&mut state),Tracked(&mut reader));
    assert(later==Some(second) && new_ptr==q && state.receipt.is_none());
    proof {
        parameters();
        reveal(linked);
        let cuts=seq![put,take,refill,drain];
        assert forall|i:int| 0<=i<=3 implies valid(#[trigger] cuts[i]) by {
            if i==0 {} else if i==1 {} else if i==2 {} else {assert(i==3);}
        }
        assert forall|i:int| 0<=i<3 implies adjacent(#[trigger] cuts[i],cuts[i+1]) by {
            if i==0 {} else if i==1 {} else {assert(i==2);}
        }
        visible(cuts,0,3);
        ThreadView::contains_trans(reader@,put.start,sender@@);
    }
    let current:Tracked<RawBox<T>>=Tracked(later.tracked_unwrap());
    let right=box_extract!(new_ptr,consume(new_ptr,current)).unwrap();
    (left,right,Tracked(reader))
}
}

// Project each native cell to its pointer and weak address word.
// Only the selected ticket may spend its local permission.
verus! {
type AddressCell<T>=(PCell<*mut T>,PAtomicWeakUsize);
type States<T>=Map<u8,Mirror<T>>;

spec fn paired<T>(cells:Seq<AddressCell<T>>,states:States<T>,k:u8)->bool {
    states.dom().contains(k) && aligned_address(&cells[k as int].0,&cells[k as int].1,&states[k])
}

spec fn coherent<T>(cells:Seq<AddressCell<T>>,states:States<T>)->bool {
    cells.len()==7 && forall|k:u8| k<7 ==> #[trigger] paired(cells,states,k)
}

#[verifier::spinoff_prover]
fn move_at<T>(cells:&Vec<AddressCell<T>>,id:u8,next:*mut T,
    Tracked(incoming):Tracked<Option<RawBox<T>>>,Tracked(states):Tracked<&mut States<T>>,
    Tracked(view):Tracked<&mut ViewSeen>)
    ->(out:(*mut T,Tracked<Option<RawBox<T>>>,Ghost<Rmw<usize>>))
    requires coherent(cells@,*old(states)),id<7,represents(next,&incoming),
        incoming.is_none() || old(states)[id].receipt.is_none(),
    ensures coherent(cells@,*final(states)),
        *final(states)==old(states).insert(id,final(states)[id]),
        final(states)[id].receipt==incoming,final(states)[id].last==old(states)[id].last+1,
        out.0==*old(states)[id].ptr.value(),out.1@==old(states)[id].receipt,represents(out.0,&out.1@),
        valid(out.2@),out.2@.order==exchange(),out.2@.op.load_timestamp==old(states)[id].last,
        out.2@.previous==out.0.addr(),out.2@.next==next.addr(),
        out.2@.before==old(states)[id].word,out.2@.after==final(states)[id].word,
        out.2@.start==old(view)@,out.2@.end==final(view)@,
{
    assert(paired(cells@,*states,id));
    let tracked mut state=states.tracked_remove(id);
    let cell=&cells[id as usize];
    let result=move_address(&cell.0,&cell.1,next,Tracked(incoming),Tracked(&mut state),Tracked(&mut *view));
    proof {
        states.tracked_insert(id,state);
        assert(*states =~= old(states).insert(id,states[id]));
        assert forall|k:u8| k<7 implies #[trigger] paired(cells@,*states,k) by {
            if k!=id {assert(paired(cells@,*old(states),k));}
        }
    }
    result
}
}

verus! {
spec fn empty_prefix<T>(cells:Seq<AddressCell<T>>,states:States<T>)->bool {
    forall|k:u8| k<cells.len() ==> #[trigger] paired(cells,states,k)
        && states[k].receipt.is_none() && states[k].last==states[k].base
}

proof fn grow_prefix<T>(cells:Seq<AddressCell<T>>,states:States<T>,id:u8,c:AddressCell<T>,s:Mirror<T>)
    requires empty_prefix(cells,states),cells.len()==id,
        aligned_address(&c.0,&c.1,&s),s.receipt.is_none(),s.last==s.base,
    ensures empty_prefix(cells.push(c),states.insert(id,s)),
{
    assert forall|k:u8| k<cells.push(c).len() implies
        #[trigger] paired(cells.push(c),states.insert(id,s),k)
        && states.insert(id,s)[k].receipt.is_none()
        && states.insert(id,s)[k].last==states.insert(id,s)[k].base by {
        if k!=id {assert(paired(cells,states,k));}
    }
}

fn create_cells<T>(sender:Tracked<ViewSeen>)
    ->(out:(Vec<AddressCell<T>>,Tracked<States<T>>,Tracked<ViewSeen>))
    ensures coherent(out.0@,out.1@),empty_prefix(out.0@,out.1@),out.2@@.contains(sender@@),
{
    let mut view=sender;
    let mut cells=Vec::<AddressCell<T>>::new();
    let tracked mut states=Map::<u8,Mirror<T>>::tracked_empty();
    while cells.len()<7
        invariant cells.len()<=7,empty_prefix(cells@,states),
            if cells.len()==0 {view@@==sender@@} else {view@@.contains(sender@@)},
        decreases 7-cells.len(),
    {
        let ghost prior=states;
        let ghost prefix=cells@;
        let id=cells.len() as u8;
        let (slot,word,Tracked(state),next)=empty_address::<T>(view);
        let pair=(slot,word);
        cells.push(pair);
        proof {
            grow_prefix(prefix,prior,id,pair,state);
            states.tracked_insert(id,state);
            assert(states==prior.insert(id,state));
            if id>0 {ThreadView::contains_trans(next@@,view@@,sender@@);}
        }
        view=next;
    }
    assert forall|k:u8| k<7 implies #[trigger] paired(cells@,states,k) by {}
    (cells,Tracked(states),view)
}
}

verus! {
proof fn pair_visible(a:Rmw<usize>,b:Rmw<usize>)
    requires valid(a),valid(b),a.order==exchange(),b.order==exchange(),adjacent(a,b),
    ensures b.end.contains(a.start),
{
    parameters();
    reveal(linked);
    visible(seq![a,b],0,1);
}

#[verifier::spinoff_prover]
fn reverse_claims<T>(i:u8,j:u8,a:T,b:T,initial:Tracked<ViewSeen>,
    Tracked(sx):Tracked<ViewSeen>,Tracked(sy):Tracked<ViewSeen>,
    Tracked(rx):Tracked<ViewSeen>,Tracked(ry):Tracked<ViewSeen>)
    ->(out:(T,T,Tracked<ViewSeen>,Tracked<ViewSeen>))
    requires i<7,j<7,i!=j,
    ensures out.0==b,out.1==a,out.2@@.contains(sy@),out.3@@.contains(sx@),
{
    let (cells,Tracked(mut states),_)=create_cells::<T>(initial);
    let tracked mut left=sx;
    let tracked mut right=sy;
    let tracked mut first=ry;
    let tracked mut last=rx;
    assert(paired(cells@,states,i));
    assert(paired(cells@,states,j));
    assert(states[i].receipt.is_none() && states[j].receipt.is_none());
    let (p,Tracked(x))=pack(a);
    let (_,_,Ghost(px))=move_at(&cells,i,p,Tracked(Some(x)),Tracked(&mut states),Tracked(&mut left));
    assert(states[j].receipt.is_none());
    let (q,Tracked(y))=pack(b);
    let (_,_,Ghost(py))=move_at(&cells,j,q,Tracked(Some(y)),Tracked(&mut states),Tracked(&mut right));
    assert(states[i].receipt==Some(x) && states[i].word==px.after);
    let empty=core::ptr::null_mut::<T>();
    let (v,Tracked(r),Ghost(ty))=move_at(&cells,j,empty,Tracked(None),Tracked(&mut states),Tracked(&mut first));
    assert(states[i].receipt.is_some());
    assert(r==Some(y) && v==q);
    proof {pair_visible(py,ty);}
    let box_y:Tracked<RawBox<T>>=Tracked(r.tracked_unwrap());
    let out_y=box_extract!(v,consume(v,box_y)).unwrap();

    assert(states[i].receipt==Some(x) && states[i].word==px.after);
    let (u,Tracked(s),Ghost(tx))=move_at(&cells,i,empty,Tracked(None),Tracked(&mut states),Tracked(&mut last));
    assert(s==Some(x) && u==p);
    proof {pair_visible(px,tx);}
    let box_x:Tracked<RawBox<T>>=Tracked(s.tracked_unwrap());
    let out_x=box_extract!(u,consume(u,box_x)).unwrap();
    assert(states[i].receipt.is_none() && states[j].receipt.is_none());
    (out_y,out_x,Tracked(first),Tracked(last))
}
}

include!("../proofs/support/box_mask.rs");
include!("../proofs/support/mask_atomic.rs");
include!("../src/transport_close.rs");

verus! {
#[verifier::spinoff_prover]
fn retire_at<T>(cells:&Vec<AddressCell<T>>,id:u8,
    Tracked(states):Tracked<&mut States<T>>,Tracked(view):Tracked<&mut ViewSeen>,
    mask:&PAtomicWeakU8,Tracked(bits):Tracked<&mut AtomicPointsTo<u8>>,
    Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(before):Ghost<u8>)
    ->(out:(*mut T,Tracked<RawBox<T>>,Ghost<Rmw<usize>>))
    requires coherent(cells@,*old(states)),id<7,old(states)[id].receipt.is_some(),
        mask.loc()==old(bits).loc(),frontier(*old(bits),base,last,before),
        before&(1u8<<id)==0,
    ensures coherent(cells@,*final(states)),final(states)[id].receipt.is_none(),
        final(states)[id].last==old(states)[id].last+1,
        *final(states)==old(states).insert(id,final(states)[id]),
        out.0==*old(states)[id].ptr.value(),Some(out.1@)==old(states)[id].receipt,allocated(out.0,&out.1@),
        valid(out.2@),out.2@.order==exchange(),out.2@.op.load_timestamp==old(states)[id].last,
        out.2@.before==old(states)[id].word,out.2@.after==final(states)[id].word,
        out.2@.start==old(view)@,final(view)@.contains(out.2@.end),
        mask.loc()==final(bits).loc(),frontier(*final(bits),base,last+1,before|(1u8<<id)),
        final(bits).hist().get(last+1).unwrap().1.contains(out.2@.end),
{
    release_transport!(verus_exec_expr!({
        let empty=core::ptr::null_mut::<T>();
        let (p,Tracked(raw),cut)=move_at(cells,id,empty,Tracked(None),
            Tracked(&mut *states),Tracked(&mut *view));
        let receipt:Tracked<RawBox<T>>=Tracked(raw.tracked_unwrap());
        assert(allocated(p,&receipt@));
        (p,receipt,cut)
    }),verus_exec_expr!({
        assert(states[id].receipt.is_none());
        let bit=released(id);
        let (_,Ghost(give))=set_bits(mask,bit,Tracked(&mut *bits),
            Tracked(&mut *view),Ghost(base),Ghost(last),Ghost(before));
        proof {
            let mid=give.op.intermediate_thread_view;
            ThreadView::contains_strict_contains(give.end,mid);
            ThreadView::contains_trans(give.end,mid,give.start);
            assert(give.op.store_message_view.contains(give.end));
            ThreadView::contains_trans(give.op.store_message_view,give.end,give.start);
            assert(bits.hist().get(last+1)==Some((give.next,give.op.store_message_view)));
        }
    }))
}
}

verus! {
fn reserve_address(mask:&PAtomicWeakU8,current:u8,Tracked(bits):Tracked<&mut AtomicPointsTo<u8>>,
    Tracked(view):Tracked<&mut ViewSeen>,Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(actual):Ghost<u8>)
    ->(out:Result<Option<(u8,u8)>,u8>)
    requires mask.loc()==old(bits).loc(),frontier(*old(bits),base,last,actual),
    ensures mask.loc()==final(bits).loc(),
        match out {
            Ok(Some((id,left)))=>actual==current && id<7 && 0<current<128 && (id,left)==choose_slot(current)
                && left&(1u8<<id)==0 && left|(1u8<<id)==current
                && frontier(*final(bits),base,last+1,left)
                && final(view)@.contains(old(bits).hist().get(last).unwrap().1)
                && final(view)@.contains(old(view)@),
            Ok(None)=>(current==0 || current>=128) && *final(bits)==*old(bits),
            Err(seen)=>seen!=current && *final(bits)==*old(bits),
        },
{
    let Some((id,left))=reserve_mask(current) else {return Ok(None);};
    proof {selection(current);}
    let tracked rel=ReleaseViewSeen::new();
    let (cas,Tracked(acq),Ghost(op))=queue_atomic!(reserve mask,current,left,
        verus_exec_expr!(Tracked(&mut *view)),verus_exec_expr!(Tracked(rel)),verus_exec_expr!(Tracked(&mut *bits)));
    if let Err(seen)=cas {return Err(seen);}
    let ghost win=Rmw{before:*old(bits),after:*bits,start:old(view)@,end:view@,
        previous:current,next:left,release:rel@,acquire:acq@,op,order:RESERVE};
    proof {
        extend(win,base,last,actual);
        ThreadView::contains_strict_contains(win.end,win.op.intermediate_thread_view);
        ThreadView::contains_trans(win.end,win.op.intermediate_thread_view,win.start);
        assert(old(bits).hist().get(last)==Some((current,op.load_message_view)));
        ThreadView::contains_strict_contains(op.store_message_view,op.load_message_view);
        assert(view@.contains(op.store_message_view));
        ThreadView::contains_trans(view@,op.store_message_view,op.load_message_view);
    }
    Ok(Some((id,left)))
}
}

include!("../src/packed_steps.rs");
include!("../src/commit.rs");
include!("../proofs/support/fifo_atomic.rs");
include!("../src/ticket_steps.rs");
macro_rules! sealed_steps {
    ($push:item $pop:item fn seal(mut $b:ident:[u8;8])->[u8;8] $body:block) => {
        verus! {
            fn seal_bytes(mut $b:[u8;8])->(out:[u8;8])
                requires $b[7]<16,
                ensures $b[7]<8 ==> out@==$b@.update(7,($b[7]+8) as u8),
                    $b[7]>=8 ==> out==$b,
            $body
        }
    };
    (fn push_word($w:ident:u64,$id:ident:u8,$local:ident:bool)->(u64,bool) $body:block $($rest:tt)*) => {
        verus! {
            fn push_word($w:u64,$id:u8,$local:bool)->(out:(u64,bool))
                requires $w>>56>=8,
                ensures out==($w,false),
            $body
        }
    };
}
packed_steps!(sealed_steps);
ticket_steps!(sealed_steps);

verus! {
spec fn closed_suffix(p:AtomicPointsTo<u64>,seal:nat,last:nat)->bool {
    forall|t:nat| #![trigger p.hist().get(t)] seal<=t<=last ==> p.hist().get(t).unwrap().0>>56>=8
}

proof fn initial_suffix(p:AtomicPointsTo<u64>,head:nat)
    requires frontier(p,head,head,8u64<<56),
    ensures closed_suffix(p,head,head),
{
    assert((8u64<<56)>>56==8u64) by(bit_vector);
    assert forall|t:nat| #![trigger p.hist().get(t)] head<=t<=head implies p.hist().get(t).unwrap().0>>56>=8 by {
        assert(t==head);
    }
}

fn sealed_decision(a:&PAtomicWeakU64,id:u8,local:bool,Tracked(p):Tracked<&mut AtomicPointsTo<u64>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(head):Ghost<nat>,Ghost(seal):Ghost<nat>,
    Ghost(last):Ghost<nat>,Ghost(actual):Ghost<u64>)
    ->(accepted:bool)
    requires a.loc()==old(p).loc(),frontier(*old(p),head,last,actual),
        head<=seal<=last,closed_suffix(*old(p),seal,last),
        seal==head || (old(p).get_timestamp(old(vs)@).is_some()
            && old(p).get_timestamp(old(vs)@).unwrap()>=seal),
    ensures !accepted,*final(p)==*old(p),final(vs)@.contains(old(vs)@),
{
    let (word,_,Ghost(ld))=queue_atomic!(observe a,
        verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(&*p)));
    proof {
        assert(p.hist().contains_timestamp(ld.timestamp));
        assert(p.hist().get(ld.timestamp)==Some((word,ld.message_view)));
        assert(head<=ld.timestamp<=last);
        if seal!=head {
            assert(old(p).get_timestamp(old(vs)@).unwrap()<=ld.timestamp);
        }
        assert(seal<=ld.timestamp);
        assert(word>>56>=8u64);
    }
    let (next,accepted)=push_word(word,id,local);
    let answer:Result<bool,u64>=index_attempt!(word,next,accepted,verus_exec_expr!(
        attempt(a,word,next,Tracked(&mut *p),Tracked(&mut *vs),Ghost(head),Ghost(last),Ghost(actual))));
    answer.unwrap()
}

#[verifier::spinoff_prover]
fn rejected_publish<T>(value:T,current:u8,local:bool,sender:Tracked<ViewSeen>)
    ->(out:Result<Result<(),T>,(T,u8)>)
    ensures match out {
        Ok(rejected)=>rejected==Err(value),
        Err((retry,seen))=>retry==value && seen!=current,
    },
{
    let (cells,Tracked(mut states),writer)=create_cells::<T>(sender);
    let (fifo,Tracked(mut point),after,Ghost(head))=PAtomicWeakU64::new_incl(8u64<<56,writer);
    proof {initial_suffix(point,head);}
    let (mask,Tracked(mut bits),Tracked(mut view),Ghost(base))=
        PAtomicWeakU8::new_incl(current,after);
    let attempt=reserve_address(&mask,current,Tracked(&mut bits),Tracked(&mut view),Ghost(base),Ghost(base),Ghost(current));
    let ticket=match attempt {
        Err(seen)=>return Err((value,seen)),
        Ok(choice)=>choice,
    };
    let answer:Result<(),T>=push_transport!(value,ticket,choice,
        verus_exec_expr!({
            let id=choice.0;
            assert(paired(cells@,states,id));
            assert(states[id].receipt.is_none());
            let (p,Tracked(receipt))=pack(value);
            let (prior,Tracked(previous),_)=move_at(&cells,id,p,Tracked(Some(receipt)),
                Tracked(&mut states),Tracked(&mut view));
            assert(previous.is_none() && prior.addr()==0);
        }),
        verus_exec_expr!(sealed_decision(&fifo,choice.0,local,Tracked(&mut point),Tracked(&mut view),Ghost(head),Ghost(head),Ghost(head),Ghost(8u64<<56))),(),
        verus_exec_expr!({
            let (id,left)=choice;
            let (p,raw,_)=retire_at(&cells,id,Tracked(&mut states),Tracked(&mut view),
                &mask,Tracked(&mut bits),Ghost(base),Ghost(base+1),Ghost(left));
            assert(frontier(bits,base,base+2,current));
            box_extract!(p,consume(p,raw)).unwrap()
        }),
    );
    assert(answer==Err(value));
    assert(frontier(bits,base,base,current) || frontier(bits,base,base+2,current));
    Ok(answer)
}
}

verus! {
#[verifier::spinoff_prover]
fn replace_after_return<T>(cells:&Vec<AddressCell<T>>,id:u8,value:T,
    Tracked(states):Tracked<&mut States<T>>,Tracked(owner):Tracked<&mut ViewSeen>,
    Tracked(peer):Tracked<&mut ViewSeen>,mask:&PAtomicWeakU8,
    Tracked(bits):Tracked<&mut AtomicPointsTo<u8>>,current:u8,
    Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>)
    ->(out:(T,Option<T>))
    requires coherent(cells@,*old(states)),id<7,old(states)[id].receipt.is_some(),
        mask.loc()==old(bits).loc(),0<current<128,choose_slot(current).0==id,
        frontier(*old(bits),base,last,choose_slot(current).1),
    ensures coherent(cells@,*final(states)),mask.loc()==final(bits).loc(),
        *final(states)==old(states).insert(id,final(states)[id]),
        out.0==old(states)[id].receipt.unwrap().body.value(),
        match out.1 {
            Some(retry)=>retry==value && final(states)[id].receipt.is_none()
                && frontier(*final(bits),base,last+1,current),
            None=>final(peer)@.contains(old(owner)@) && final(states)[id].receipt.is_some()
                && final(states)[id].receipt.unwrap().body.value()==value
                && frontier(*final(bits),base,last+2,choose_slot(current).1),
        },
{
    proof {selection(current);}
    let (p,receipt,Ghost(take))=retire_at(cells,id,Tracked(&mut *states),Tracked(&mut *owner),
        mask,Tracked(&mut *bits),Ghost(base),Ghost(last),Ghost(choose_slot(current).1));
    assert(frontier(*bits,base,last+1,current));
    let ghost published=bits.hist().get(last+1).unwrap().1;
    let attempt=reserve_address(mask,current,Tracked(&mut *bits),Tracked(&mut *peer),
        Ghost(base),Ghost(last+1),Ghost(current));
    let retry=if let Ok(Some((index,_)))=attempt {
        assert(index==id);
        proof {ThreadView::contains_trans(peer@,published,take.end);}
        assert(peer@.contains(take.end));
        let (q,Tracked(fresh))=pack(value);
        let (empty,Tracked(absent),Ghost(put))=move_at(cells,index,q,Tracked(Some(fresh)),
            Tracked(&mut *states),Tracked(&mut *peer));
        assert(absent.is_none() && empty.addr()==0);
        proof {
            pair_visible(take,put);
            ThreadView::contains_strict_contains(take.end,take.op.intermediate_thread_view);
            ThreadView::contains_trans(take.end,take.op.intermediate_thread_view,take.start);
            ThreadView::contains_strict_contains(put.end,put.op.intermediate_thread_view);
            ThreadView::contains_trans(put.end,put.op.intermediate_thread_view,put.start);
            ThreadView::contains_trans(put.end,put.start,take.end);
            ThreadView::contains_trans(put.end,take.end,take.start);
            assert(*states =~= old(states).insert(id,states[id]));
        }
        None
    } else {
        assert(attempt.is_err());
        Some(value)
    };
    let prior=box_extract!(p,consume(p,receipt)).unwrap();
    (prior,retry)
}
}

verus! {
#[verifier::spinoff_prover]
fn closing_reuse<T>(first:T,second:T,local:bool,seal_before_return:bool,initial:Tracked<ViewSeen>,
    Tracked(view):Tracked<ViewSeen>)->(out:(T,T))
    ensures out==(first,second),
{
    let tracked mut peer=view;
    let (cells,Tracked(mut states),writer)=create_cells::<T>(initial);
    let (fifo,Tracked(mut point),after,Ghost(head))=PAtomicWeakU64::new_incl(0u64,writer);
    let (mask,Tracked(mut bits),Tracked(mut owner),Ghost(base))=
        PAtomicWeakU8::new_incl(127u8,after);
    proof {
        assert((0u64|(8u64<<56))==(8u64<<56)) by(bit_vector);
        assert((0u64>>56)==0u64) by(bit_vector);
        assert forall|t:nat| #![trigger point.hist().get(t)] head<=t<=head implies
            point.hist().get(t).unwrap().0==0u64 by {assert(t==head);}
    }
    let Ok(true)=close_word(&fifo,Tracked(&mut point),Tracked(&mut owner),
        Ghost(head),Ghost(head),Ghost(0u64)) else {return (first,second);};
    let ghost stop=owner@;
    assert(((8u64<<56)>>56)==8u64) by(bit_vector);
    let repeated=close_word(&fifo,Tracked(&mut point),Tracked(&mut owner),
        Ghost(head),Ghost(head+1),Ghost(8u64<<56));
    assert(repeated==Ok(false));
    let ghost again=owner@;
    assert((127u8|128u8)==255u8) by(bit_vector);
    let attempt=reserve_address(&mask,127,Tracked(&mut bits),Tracked(&mut owner),Ghost(base),Ghost(base),Ghost(127u8));
    let Ok(Some((id,left)))=attempt else {
        seal_returned(&mask,Tracked(&mut bits),Tracked(&mut owner),Ghost(base),Ghost(base),Ghost(127u8));
        blocked_probe(&mask,Tracked(&mut bits),Tracked(&mut peer),Ghost(base),Ghost(base+1),Ghost(255u8));
        return (first,second);
    };
    assert(paired(cells@,states,id));
    assert(states[id].receipt.is_none());
    let (p,Tracked(raw))=pack(first);
    let (_,Tracked(empty),Ghost(install))=move_at(&cells,id,p,Tracked(Some(raw)),
        Tracked(&mut states),Tracked(&mut owner));
    assert(empty.is_none());
    proof {
        ThreadView::contains_strict_contains(install.end,install.op.intermediate_thread_view);
        ThreadView::contains_trans(install.end,install.op.intermediate_thread_view,install.start);
        ThreadView::contains_trans(install.start,again,stop);
        ThreadView::contains_trans(install.end,install.start,stop);
        point.get_timestamp_monotonic(owner@,stop);
        assert(point.get_timestamp(owner@).is_some());
        assert(point.get_timestamp(owner@).unwrap()>=head+1);
    }
    let ghost staged=owner@;
    let accepted=sealed_decision(&fifo,id,local,Tracked(&mut point),Tracked(&mut owner),
        Ghost(head),Ghost(head+1),Ghost(head+1),Ghost(8u64<<56));
    assert(!accepted);
    if seal_before_return {
        seal_returned(&mask,Tracked(&mut bits),Tracked(&mut owner),Ghost(base),Ghost(base+1),Ghost(left));
        blocked_probe(&mask,Tracked(&mut bits),Tracked(&mut peer),Ghost(base),Ghost(base+2),Ghost(left|128u8));
        proof {
            assert(((left|128u8)&(1u8<<id))==0u8 && ((left|128u8)|(1u8<<id))==255u8) by(bit_vector)
                requires id<7u8,left&(1u8<<id)==0u8,left|(1u8<<id)==127u8;
        }
        let (prior,ticket,_)=retire_at(&cells,id,Tracked(&mut states),Tracked(&mut owner),
            &mask,Tracked(&mut bits),Ghost(base),Ghost(base+2),Ghost(left|128u8));
        assert(frontier(bits,base,base+3,255));
        blocked_probe(&mask,Tracked(&mut bits),Tracked(&mut peer),Ghost(base),Ghost(base+3),Ghost(255u8));
        let recovered=box_extract!(prior,consume(prior,ticket)).unwrap();
        return (recovered,second);
    }
    let ghost rejected=owner@;
    let (old_value,unplaced)=replace_after_return(&cells,id,second,Tracked(&mut states),
        Tracked(&mut owner),Tracked(&mut peer),&mask,Tracked(&mut bits),127,Ghost(base),Ghost(base+1));
    if let Some(back)=unplaced {
        seal_returned(&mask,Tracked(&mut bits),Tracked(&mut owner),Ghost(base),Ghost(base+2),Ghost(127u8));
        blocked_probe(&mask,Tracked(&mut bits),Tracked(&mut peer),Ghost(base),Ghost(base+3),Ghost(255u8));
        return (old_value,back);
    }
    proof {
        ThreadView::contains_trans(peer@,rejected,staged);
        ThreadView::contains_trans(peer@,staged,stop);
        point.get_timestamp_monotonic(peer@,stop);
        assert(point.get_timestamp(peer@).is_some());
        assert(point.get_timestamp(peer@).unwrap()>=head+1);
    }
    let visible=sealed_decision(&fifo,id,!local,Tracked(&mut point),Tracked(&mut peer),
        Ghost(head),Ghost(head+1),Ghost(head+1),Ghost(8u64<<56));
    assert(!visible);
    let (q,receipt,_)=retire_at(&cells,id,Tracked(&mut states),Tracked(&mut peer),&mask,
        Tracked(&mut bits),Ghost(base),Ghost(base+3),Ghost(left));
    assert(frontier(bits,base,base+4,127));
    seal_returned(&mask,Tracked(&mut bits),Tracked(&mut owner),Ghost(base),Ghost(base+4),Ghost(127u8));
    blocked_probe(&mask,Tracked(&mut bits),Tracked(&mut peer),Ghost(base),Ghost(base+5),Ghost(255u8));
    let newer=box_extract!(q,consume(q,receipt)).unwrap();
    (old_value,newer)
}
}

verus! {
spec fn header_history(p:AtomicPointsTo<u64>,base:nat,last:nat,actual:u64)->bool {
    forall|t:nat| #![trigger p.hist().get(t)] base<=t<=last ==>
        p.hist().get(t).unwrap().0>>56<16 &&
        (p.hist().get(t).unwrap().0>>56>=8 ==> actual>>56>=8)
}

proof fn extend_headers(c:Rmw<u64>,base:nat,last:nat)
    requires valid(c),c.op.load_timestamp==last,c.order==commit(),
        header_history(c.before,base,last,c.previous),c.previous>>56<8,
        c.next==c.previous|(8u64<<56),frontier(c.after,base,last+1,c.next),
    ensures header_history(c.after,base,last+1,c.next),
{
    let w=c.previous;
    assert(8u64<=((w|(8u64<<56))>>56)<16u64) by(bit_vector)
        requires w>>56<8u64;
    assert(c.after.hist()==c.before.hist().insert(last+1,c.next,c.op.store_message_view));
    c.before.hist().insert_def(last+1,c.next,c.op.store_message_view);
    assert forall|t:nat| #![trigger c.after.hist().get(t)] base<=t<=last+1 implies
        c.after.hist().get(t).unwrap().0>>56<16 &&
        (c.after.hist().get(t).unwrap().0>>56>=8 ==> c.next>>56>=8) by {
        if t<=last {
            assert(c.before.hist().get(t)==c.after.hist().get(t));
        } else {assert(t==last+1);}
    }
}

#[verifier::spinoff_prover]
fn close_word(fifo:&PAtomicWeakU64,Tracked(point):Tracked<&mut AtomicPointsTo<u64>>,
    Tracked(view):Tracked<&mut ViewSeen>,Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,
    Ghost(actual):Ghost<u64>)->(out:Result<bool,u64>)
    requires fifo.loc()==old(point).loc(),frontier(*old(point),base,last,actual),
        header_history(*old(point),base,last,actual),
    ensures fifo.loc()==final(point).loc(),
        (actual>>56>=8 && old(point).get_timestamp(old(view)@).is_some() &&
            old(point).get_timestamp(old(view)@).unwrap()>=last) ==> out==Ok(false),
        match out {
            Err(_)=>*final(point)==*old(point),
            Ok(false)=>*final(point)==*old(point) && actual>>56>=8 && final(view)@.contains(old(view)@),
            Ok(true)=>actual>>56<8 && frontier(*final(point),base,last+1,actual|(8u64<<56))
                && header_history(*final(point),base,last+1,actual|(8u64<<56))
                && closed_suffix(*final(point),last+1,last+1)
                && final(point).get_timestamp(final(view)@).is_some()
                && final(point).get_timestamp(final(view)@).unwrap()>=last+1,
        },
{
    let (word,_,Ghost(ld))=queue_atomic!(observe fifo,
        verus_exec_expr!(Tracked(&mut *view)),verus_exec_expr!(Tracked(&*point)));
    assert(point.hist().contains_timestamp(ld.timestamp));
    assert(base<=ld.timestamp<=last);
    assert(point.hist().get(ld.timestamp)==Some((word,ld.message_view)));
    proof {
        if point.get_timestamp(old(view)@).is_some() && point.get_timestamp(old(view)@).unwrap()>=last {
            assert(ld.timestamp==last);
            assert(word==actual);
        }
    }
    let next=seal_packed(word);
    assert(((word|(8u64<<56))==word)==(word>>56>=8)) by(bit_vector)
        requires word>>56<16u64;
    index_attempt!(word,next,word>>56<8,verus_exec_expr!({
        let result=attempt(fifo,word,next,Tracked(&mut *point),Tracked(&mut *view),
            Ghost(base),Ghost(last),Ghost(actual));
        proof {
            if result.is_ok() {
                let c=result.unwrap()@;
                extend_headers(c,base,last);
                assert(((word|(8u64<<56))>>56)>=8u64) by(bit_vector);
                assert forall|t:nat| #![trigger point.hist().get(t)] last+1<=t<=last+1 implies
                    point.hist().get(t).unwrap().0>>56>=8 by {assert(t==last+1);}
                assert(c.after.get_timestamp(c.end).is_some());
                assert(c.after.get_timestamp(c.end).unwrap()>=last+1);
            }
        }
        result
    }))
}
}

verus! {
#[verifier::spinoff_prover]
fn seal_returned(mask:&PAtomicWeakU8,Tracked(bits):Tracked<&mut AtomicPointsTo<u8>>,
    Tracked(owner):Tracked<&mut ViewSeen>,Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(before):Ghost<u8>)
    requires mask.loc()==old(bits).loc(),frontier(*old(bits),base,last,before),
    ensures mask.loc()==final(bits).loc(),frontier(*final(bits),base,last+1,before|128u8),
        ((before|128u8)&127u8)==(before&127u8),(before|128u8)>=128,
{
    close_transport!(true,flag,verus_exec_expr!({
        let (_,Ghost(event))=set_bits(mask,flag,Tracked(&mut *bits),
            Tracked(&mut *owner),Ghost(base),Ghost(last),Ghost(before));
        assert(event.after.get_timestamp(event.end).is_some());
        assert(event.after.get_timestamp(event.end).unwrap()>=last+1);
    }));
    assert(((before|128u8)&127u8)==(before&127u8) && (before|128u8)>=128u8) by(bit_vector);
    let (observed,_,Ghost(read))=queue_atomic!(available mask,
        verus_exec_expr!(Tracked(&mut *owner)),verus_exec_expr!(Tracked(&*bits)));
    assert(bits.hist().contains_timestamp(read.timestamp));
    assert(bits.hist().get(read.timestamp)==Some((observed,read.message_view)));
    assert(read.timestamp==last+1);
    assert(observed==(before|128u8));
    let choice=reserve_mask(observed);
    assert(choice.is_none());
}
}

verus! {
#[verifier::spinoff_prover]
fn blocked_probe(other:&PAtomicWeakU8,Tracked(bits):Tracked<&mut AtomicPointsTo<u8>>,
    Tracked(peer):Tracked<&mut ViewSeen>,Ghost(base):Ghost<nat>,Ghost(last):Ghost<nat>,Ghost(sealed):Ghost<u8>)
    ->(granted:bool)
    requires other.loc()==old(bits).loc(),sealed>=128,frontier(*old(bits),base,last,sealed),
    ensures !granted,*final(bits)==*old(bits),
{
    let (seen,_,_)=queue_atomic!(available other,
        verus_exec_expr!(Tracked(&mut *peer)),verus_exec_expr!(Tracked(&*bits)));
    let answer=reserve_address(other,seen,Tracked(&mut *bits),Tracked(&mut *peer),
        Ghost(base),Ghost(last),Ghost(sealed));
    match answer {
        Ok(result)=>result.is_some(),
        Err(_)=>false,
    }
}
}

use vstd::bytes::*;
verus! {
#[verifier::spinoff_prover]
fn seal_packed(word:u64)->(out:u64)
    requires word>>56<16,
    ensures out==word|(8u64<<56),
{
    let v=u64_to_le_bytes(word);
    let b=[v[0],v[1],v[2],v[3],v[4],v[5],v[6],v[7]];
    proof {
        spec_u64_to_le_bytes_to_open(word);
        assert((word>>56)==(((word>>56)&255) as u8) as u64) by(bit_vector);
        assert(b[7]==word>>56);
    }
    let after=seal_bytes(b);
    proof {
        let target=word|(8u64<<56);
        spec_u64_to_le_bytes_to_open(target);
        assert((word>>0)==word) by(bit_vector);
        assert(((word|(8u64<<56))>>0)==word|(8u64<<56)) by(bit_vector);
        assert((((word|(8u64<<56))>>0)&255)==((word>>0)&255)) by(bit_vector);
        assert((((word|(8u64<<56))>>8)&255)==((word>>8)&255)) by(bit_vector);
        assert((((word|(8u64<<56))>>16)&255)==((word>>16)&255)) by(bit_vector);
        assert((((word|(8u64<<56))>>24)&255)==((word>>24)&255)) by(bit_vector);
        assert((((word|(8u64<<56))>>32)&255)==((word>>32)&255)) by(bit_vector);
        assert((((word|(8u64<<56))>>40)&255)==((word>>40)&255)) by(bit_vector);
        assert((((word|(8u64<<56))>>48)&255)==((word>>48)&255)) by(bit_vector);
        if word>>56<8 {
            assert((((word|(8u64<<56))>>56)&255)==(word>>56)+8) by(bit_vector)
                requires word>>56<8u64;
        } else {
            assert((word|(8u64<<56))==word) by(bit_vector)
                requires 8u64<=word>>56<16u64;
        }
        assert(after@ =~= spec_u64_to_le_bytes(target));
        lemma_auto_spec_u64_to_from_le_bytes();
    }
    u64_from_le_bytes(&after)
}
}
