// Inventory is the state covered by the pool mutex. A charged permit
// stays with the actual vector while the owner clears the bytes outside
// that mutex, until the caller recycles it and transfers the grant.
include!("../../ritsu/proofs/shared/buffer_storage.rs");

verus! {
struct Inventory<W> {
    pool:Pool<(),PPtr<W>>,
    observers:Tracked<WakeRights<W>>,
    entries:Vec<Vec<u8>>,
    size:usize,
}
struct Loan {
    bytes:Vec<u8>,
    permit:Permit<()>,
}

spec fn clean(bytes:Vec<u8>,size:usize)->bool {
    size<=bytes.len() && forall|j:int|0<=j<bytes.len() ==> #[trigger] bytes[j]==0
}
spec fn clear_inventory(entries:Seq<Vec<u8>>,size:usize)->bool {
    forall|i:int|0<=i<entries.len() ==> #[trigger] clean(entries[i],size)
}
spec fn same_inventory<W>(a:&Inventory<W>,b:&Inventory<W>)->bool {
    same_pool(&a.pool,&b.pool) && a.size==b.size
}

impl<W> Inventory<W> {
    spec fn valid(&self)->bool {
        &&& self.pool.inv() && witnesses(self.pool.queue@,self.observers@)
        &&& self.entries@.len()+self.pool.held@@.dom().len()==self.pool.cap
        &&& clear_inventory(self.entries@,self.size)
    }
    spec fn owns(&self,loan:&Loan)->bool {
        self.pool.owns(&loan.permit) && self.size<=loan.bytes.len()
    }

    fn new(entries:Vec<Vec<u8>>,size:usize)->(out:Self)
        requires entries.len()>0,clear_inventory(entries@,size),
        ensures out.valid(),out.entries==entries,out.size==size,out.pool.free==entries.len(),
            out.observers@.is_empty(),out.pool.held@@.is_empty(),out.pool.live@@.is_empty(),
    {
        let pool=Pool::<(),PPtr<W>>::new(entries.len());
        assert(pool.queue@.dom() =~= Set::<u128>::empty());
        Self{pool,observers:Tracked(Map::tracked_empty()),entries,size}
    }

    fn checkout(&mut self,permit:Permit<()>)->(out:Loan)
        requires old(self).pool.inv(),witnesses(old(self).pool.queue@,old(self).observers@),
            old(self).pool.owns(&permit),clear_inventory(old(self).entries@,old(self).size),
            old(self).entries@.len()+old(self).pool.held@@.dom().len()==old(self).pool.cap+1,
        ensures final(self).valid(),final(self).pool==old(self).pool,final(self).size==old(self).size,
            final(self).observers==old(self).observers,final(self).owns(&out),clean(out.bytes,old(self).size),
            final(self).entries@==old(self).entries@.drop_last(),out.bytes==old(self).entries@.last(),
    {
        proof {
            vstd::set_lib::lemma_len_subset(self.pool.queue@.dom(),self.pool.live@@.dom());
            assert(self.entries@.len()>0);
            assert(clean(self.entries@.last(),self.size));
        }
        let bytes=storage::take(&mut self.entries);
        assert forall|i:int|0<=i<self.entries@.len() implies #[trigger] clean(self.entries@[i],self.size)
            by {assert(clean(old(self).entries@[i],self.size));}
        Loan{bytes,permit}
    }

    fn immediate(&mut self)->(out:Option<Loan>)
        requires old(self).valid(),
        ensures final(self).valid(),same_inventory(old(self),final(self)),
            final(self).pool.live==old(self).pool.live,
            final(self).observers==old(self).observers,out.is_some()==(old(self).pool.free>0),
            if let Some(l)=out {
                final(self).pool.held@@.dom().len()==old(self).pool.held@@.dom().len()+1
                    && final(self).owns(&l) && clean(l.bytes,old(self).size)
                    && final(self).entries@==old(self).entries@.drop_last()
            } else {final(self).entries==old(self).entries},
    {
        let mut source=Some(());
        match self.pool.fast(&mut source) {
            Some(p)=>Some(self.checkout(p)),
            None=>None,
        }
    }

    fn poll(&mut self,id:&mut Option<u128>,Tracked(h):Tracked<Option<Waiting<()>>>,wake:W)
        ->(out:(Option<Loan>,Tracked<Option<Waiting<()>>>,Option<W>))
        requires old(self).valid(),pending_handle(&old(self).pool.live@,h,*old(id),()),
            old(id).is_some() || old(self).pool.free>0 || old(self).pool.next<u128::MAX,
        ensures final(self).valid(),same_inventory(old(self),final(self)),
            pending_handle(&final(self).pool.live@,out.1@,*final(id),()),
            if let Some(l)=out.0 {
                &&& final(self).owns(&l) && clean(l.bytes,old(self).size)
                &&& final(self).entries@==old(self).entries@.drop_last()
                &&& final(id).is_none() && out.2==Some(wake)
            } else {
                let k=final(id).unwrap();
                &&& final(self).entries==old(self).entries && final(id).is_some()
                &&& final(self).observers@.contains_key(k) && final(self).observers@[k].value()==wake
                &&& out.2==value_of(right_at(old(self).observers@,k))
            },
    {
        let mut source=Some(());
        let (grant,handle,retired)=poll_permit(&mut self.pool,Tracked(self.observers.borrow_mut()),
            &mut source,id,Tracked(h),wake);
        if let Some(d)=grant {
            let permit=self.pool.expose(d);
            (Some(self.checkout(permit)),handle,retired)
        } else {(None,handle,retired)}
    }
}
}

verus! {
fn scrub(loan:Loan)->(out:Loan)
    ensures out.permit==loan.permit,out.bytes.len()==loan.bytes.len(),clean(out.bytes,loan.bytes.len()),
{
    Loan{bytes:storage::wipe(loan.bytes),permit:loan.permit}
}

impl<W> Inventory<W> {
    fn give_back(&mut self,loan:Loan)->(out:Option<W>)
        requires old(self).valid(),old(self).owns(&loan),clean(loan.bytes,old(self).size),
        ensures final(self).valid(),same_inventory(old(self),final(self)),
            final(self).entries@==old(self).entries@.push(loan.bytes),
            final(self).pool.live==old(self).pool.live,
            final(self).pool.held@@.dom().len()+1==old(self).pool.held@@.dom().len(),
            final(self).pool.held@@==old(self).pool.held@@.remove(loan.permit.grant@.key()),
            dispatches(old(self).observers@,final(self).observers@,out),
    {
        proof {
            loan.permit.grant.borrow().agree(self.pool.held.borrow());
            assert(self.pool.held@@.dom().len()>0);
        }
        storage::store(&mut self.entries,loan.bytes);
        assert forall|i:int|0<=i<self.entries@.len() implies #[trigger] clean(self.entries@[i],self.size)
            by {
                if i<old(self).entries@.len() {assert(clean(old(self).entries@[i],self.size));}
                else {assert(self.entries@[i]==loan.bytes);}
            }
        let (_,wake)=return_registered(&mut self.pool,Tracked(self.observers.borrow_mut()),(),loan.permit.grant);
        wake
    }

    fn cancel(&mut self,id:u128,Tracked(h):Tracked<Waiting<()>>)->(out:(Option<W>,Option<W>))
        requires old(self).valid(),h.id()==old(self).pool.live@.id(),h.key()==id,
        ensures final(self).valid(),same_inventory(old(self),final(self)),
            final(self).entries==old(self).entries,final(self).pool.held==old(self).pool.held,
            final(self).pool.live@@==old(self).pool.live@@.remove(id),
            cancelled_observer(old(self).observers@,final(self).observers@,id,out.0,out.1),
    {
        let (_,unused,forward)=cancel_permit(&mut self.pool,Tracked(self.observers.borrow_mut()),(),id,Tracked(h));
        (unused,forward)
    }

    proof fn restored(&self)
        requires self.valid(),self.pool.live@@.is_empty(),self.pool.held@@.is_empty(),
        ensures self.pool.free==self.pool.cap,self.entries.len()==self.pool.cap,
            self.observers@.is_empty(),clear_inventory(self.entries@,self.size),
    {
        self.pool.restored();
    }
}
}

mod slices {
    include!("../../ritsu/proofs/alignment.rs");
}

verus! {
impl Loan {
    fn view(&self,size:usize)->(out:&[u8])
        requires size<=self.bytes.len(),
        ensures out.len()==size,out@==self.bytes@.subrange(self.bytes.len()-size,self.bytes.len() as int),
    {
        slices::exposed(self.bytes.as_slice(),size)
    }

    fn edit(&mut self,size:usize)->(out:&mut [u8])
        requires size<=old(self).bytes.len(),
        ensures final(self).permit==old(self).permit,out.len()==size,
            out@==old(self).bytes@.subrange(old(self).bytes.len()-size,old(self).bytes.len() as int),
            final(self).bytes@==old(self).bytes@.subrange(0,old(self).bytes.len()-size)+final(out)@,
    {
        slices::exposed_mut(self.bytes.as_mut_slice(),size)
    }

    fn write_byte(&mut self,size:usize,index:usize,value:u8)
        requires size<=old(self).bytes.len(),index<size,
        ensures final(self).permit==old(self).permit,
            final(self).bytes@==old(self).bytes@.update(old(self).bytes.len()-size+index,value),
    {
        let bytes=self.edit(size);
        bytes[index]=value;
        assert(self.bytes@ =~= old(self).bytes@.update(old(self).bytes.len()-size+index,value));
    }
}
}

verus! {
// The size is the public window, not the full initialized length.
// A fresh checkout after a write must expose zero at that offset.
fn reuse_window<W>(s:&mut Inventory<W>,index:usize,value:u8)->(out:u8)
    requires old(s).valid(),old(s).pool.free>0,index<old(s).size,
        old(s).pool.live@@.is_empty(),old(s).pool.held@@.is_empty(),
    ensures final(s).valid(),same_inventory(old(s),final(s)),out==0,
        final(s).pool.free==old(s).pool.cap,final(s).observers@.is_empty(),
{
    let mut first=s.immediate().unwrap();
    first.write_byte(s.size,index,value);
    let actual=first.view(s.size)[index];
    assert(actual==value);
    let notice=s.give_back(scrub(first));
    assert(notice.is_none());
    assert(s.pool.held@@.is_empty());
    proof {s.restored();}
    let next=s.immediate().unwrap();
    let observed=next.view(s.size)[index];
    let _=s.give_back(next);
    assert(s.pool.held@@.is_empty());
    proof {s.restored();}
    observed
}
}
