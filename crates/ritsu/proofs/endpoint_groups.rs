// The final strong decrement and group destructor can be separated by
// arbitrary mutex cuts. Each side owns one affine right to its destructor.
include!("fifo_handles.rs");
#[path = "../src/channel/group_drop.rs"]
mod group_drop;
use group_drop::{final_endpoint, policy, CloseKind};
use vstd::atomic::{PAtomicUsize,PermissionUsize};


verus! {
type Member=GhostPointsTo<nat,()>;
type Last=GhostPointsTo<bool,()>;

struct Pair<T,W> {
    channel:Channel<PPtr<T>,W>,
    session:Tracked<Session<T>>,
    groups:Tracked<GhostMapAuth<bool,()>>,
}
tracked struct Credits {
    tracked members:GhostMapAuth<nat,()>,
    tracked count:PermissionUsize,
    tracked destructor:Last,
    ghost next:nat,
}
struct Side<const SEND:bool,const SINGLE:bool> {
    counter:PAtomicUsize,
    rights:Tracked<Credits>,
}

impl<const SEND:bool,const SINGLE:bool> Side<SEND,SINGLE> {
    spec fn valid(self)->bool {
        &&& self.rights@.count.id()==self.counter.id()
        &&& self.rights@.count.value()==self.rights@.members@.dom().len()
        &&& self.rights@.count.value()>0
        &&& SINGLE ==> self.rights@.count.value()==1
        &&& self.rights@.destructor.key()==SEND
        &&& forall|k:nat| #[trigger] self.rights@.members@.contains_key(k) ==> k<self.rights@.next
    }
    fn first(Tracked(drop_right):Tracked<Last>)->(out:(Self,Tracked<Member>))
        requires drop_right.key()==SEND,
        ensures out.0.valid(),out.0.rights@.destructor==drop_right,
            out.0.rights@.members.id()==out.1@.id(),out.0.rights@.count.value()==1,
    {
        let (counter,Tracked(count))=PAtomicUsize::new(1);
        let tracked (mut members,_)=GhostMapAuth::<nat,()>::new(Map::empty());
        let tracked first=members.insert(0nat,());
        assert(members@.dom() =~= set![0nat]);
        let tracked rights=Credits{members,count,destructor:drop_right,next:1};
        (Self{counter,rights:Tracked(rights)},Tracked(first))
    }

    fn duplicate(&mut self,Tracked(h):Tracked<&Member>)->(out:Tracked<Member>)
        requires old(self).valid(),!SINGLE,h.id()==old(self).rights@.members.id(),
            old(self).rights@.count.value()<usize::MAX,
        ensures final(self).valid(),final(self).counter.id()==old(self).counter.id(),final(self).rights@.destructor==old(self).rights@.destructor,
            final(self).rights@.members.id()==h.id(),out@.id()==h.id(),out@.key()!=h.key(),
            final(self).rights@.count.value()==old(self).rights@.count.value()+1,
    {
        let tracked rights=self.rights.borrow_mut();
        proof {h.agree(&rights.members);}
        let _=self.counter.fetch_add(Tracked(&mut rights.count),1);
        let ghost key=rights.next;
        assert(!rights.members@.contains_key(key));
        let tracked member=rights.members.insert(key,());
        proof {
            rights.next=key+1;
            assert(rights.members@.dom() =~= old(self).rights@.members@.dom().insert(key));
            assert forall|k:nat| #[trigger] rights.members@.contains_key(k) implies k<rights.next by {
                if k!=key {assert(old(self).rights@.members@.contains_key(k));}
            }
        }
        Tracked(member)
    }

    // The side stays live on a non-final decrement. A final decrement
    // transfers the single destructor token without locking the queue.
    fn release(self,Tracked(h):Tracked<Member>)->(out:Result<Tracked<Last>,Self>)
        requires self.valid(),self.rights@.members.id()==h.id(),
        ensures out.is_ok()==(self.rights@.count.value()==1),
            match out {
                Ok(token)=>token@==self.rights@.destructor,
                Err(rest)=>rest.valid() && rest.counter.id()==self.counter.id()
                    && rest.rights@.members.id()==h.id()
                    && rest.rights@.destructor==self.rights@.destructor
                    && rest.rights@.count.value()+1==self.rights@.count.value(),
            },
    {
        let Self{counter,rights:Tracked(mut r)}=self;
        let ghost key=h.key();
        let ghost before=r.members@.dom();
        proof {
            h.agree(&r.members);
            r.members.delete_points_to(h);
            assert(r.members@.dom() =~= before.remove(key));
            assert forall|i:nat| #[trigger] r.members@.contains_key(i) implies i<r.next by {
                assert(before.contains(i));
            }
        }
        let old_count=counter.fetch_sub(Tracked(&mut r.count),1);
        if old_count==1 {
            assert(r.members@.is_empty());
            Ok(Tracked(r.destructor))
        } else {
            Err(Self{counter,rights:Tracked(r)})
        }
    }
}

type Batch<W>=Option<(BTreeMap<u128,W>,BTreeMap<u128,W>)>;

impl<T,W> Pair<T,W> {
    spec fn valid(self)->bool {
        &&& coupled(&self.channel,&self.session@)
        &&& !self.groups@@.contains_key(true) ==> self.channel.closed
        &&& !self.groups@@.contains_key(false) ==> self.channel.closed && self.session@.rights.fifo.len()==0
    }
    fn make<const TX_ONE:bool,const RX_ONE:bool>(limit:usize)
        ->(out:(Self,(Side<true,TX_ONE>,Tracked<Member>),(Side<false,RX_ONE>,Tracked<Member>)))
        requires limit>0,TX_ONE ==> RX_ONE,
        ensures out.0.valid(),out.1.0.valid(),out.2.0.valid(),
            out.0.session@.reads.live@.is_empty(),out.0.session@.writes.live@.is_empty(),
            out.0.channel.readers@.is_empty(),out.0.channel.writers@.is_empty(),
            out.1.0.rights@.members.id()==out.1.1@.id(),
            out.2.0.rights@.members.id()==out.2.1@.id(),
            out.1.0.rights@.destructor.id()==out.0.groups@.id(),
            out.2.0.rights@.destructor.id()==out.0.groups@.id(),
            out.0.groups@@.dom()==set![true,false],
    {
        let (channel,session)=launch(limit);
        let tracked (mut groups,_)=GhostMapAuth::<bool,()>::new(Map::empty());
        let tracked tx=groups.insert(true,());
        let tracked rx=groups.insert(false,());
        let writers=Side::first(Tracked(tx));
        let readers=Side::first(Tracked(rx));
        assert(groups@.dom() =~= set![true,false]);
        (Self{channel,session,groups:Tracked(groups)},writers,readers)
    }

    fn close(&mut self,kind:CloseKind)->(out:(Batch<W>,Option<Vec<T>>,bool))
        requires old(self).valid(),
        ensures detached_maps(old(self).channel.readers@,old(self).channel.writers@,out.0),
            final(self).valid(),final(self).channel.closed,
            final(self).groups@==old(self).groups@,
            final(self).session@.reads==old(self).session@.reads,
            final(self).session@.writes==old(self).session@.writes,
            final(self).session@.rights.private==old(self).session@.rights.private,
            out.2==(kind!=CloseKind::Explicit),
            if kind==CloseKind::ConsumersGone {
                final(self).session@.rights.fifo.len()==0 && out.1.is_some()
                    && out.1.unwrap()@==view_values(old(self).session@.rights.fifo)
            } else {
                final(self).session@.rights.fifo==old(self).session@.rights.fifo && out.1.is_none()
            },
    {
        let (discard,guarded)=policy(kind);
        let (batch,values)=close_session(&mut self.channel,Tracked(self.session.borrow_mut()),discard);
        (batch,values,guarded)
    }

    fn finish<const SEND:bool>(&mut self,Tracked(h):Tracked<Last>)->(out:(Batch<W>,Option<Vec<T>>))
        requires old(self).valid(),old(self).groups@.id()==h.id(),h.key()==SEND,
        ensures detached_maps(old(self).channel.readers@,old(self).channel.writers@,out.0),
            final(self).valid(),final(self).channel.closed,
            final(self).groups@.id()==h.id(),old(self).groups@@.contains_key(SEND),
            final(self).groups@@==old(self).groups@@.remove(SEND),
            final(self).session@.reads==old(self).session@.reads,
            final(self).session@.writes==old(self).session@.writes,
            if SEND {
                final(self).session@.rights.fifo==old(self).session@.rights.fifo && out.1.is_none()
            } else {
                final(self).session@.rights.fifo.len()==0 && out.1.is_some()
                    && out.1.unwrap()@==view_values(old(self).session@.rights.fifo)
            },
    {
        let (batch,values,guarded)=self.close(final_endpoint(SEND));
        assert(guarded);
        proof {
            h.agree(self.groups.borrow());
            self.groups.borrow_mut().delete_points_to(h);
        }
        (batch,values)
    }

    // A borrowed member of a single-sided wrapper must not overlap
    // another live call on the same direction.
    fn offer<const SINGLE:bool>(&mut self,side:&Side<true,SINGLE>,Tracked(member):Tracked<&Member>,value:T)
        ->(out:(Suspended<PPtr<T>,true>,Tracked<Token<PPtr<T>>>))
        requires old(self).valid(),side.valid(),side.rights@.destructor.id()==old(self).groups@.id(),
            member.id()==side.rights@.members.id(),SINGLE ==> old(self).session@.writes.live@.is_empty(),
        ensures final(self).valid(),final(self).groups@==old(self).groups@,
            bound_token(&final(self).session@.writes,&out.1@,&out.0),
            SINGLE ==> final(self).session@.writes.live@.dom()==set![out.1@.key()],
    {
        proof {
            member.agree(&side.rights.borrow().members);
            side.rights.borrow().destructor.agree(self.groups.borrow());
        }
        let result=begin_writer(&mut self.channel,Tracked(self.session.borrow_mut()),value);
        proof {
            if SINGLE {
                assert(self.session@.writes.live@.dom() =~= set![result.1@.key()]);
            }
        }
        result
    }

    fn receive<const SINGLE:bool>(&mut self,side:&Side<false,SINGLE>,Tracked(member):Tracked<&Member>)
        ->(out:(Suspended<(),false>,Tracked<Token<()>>))
        requires old(self).valid(),side.valid(),side.rights@.destructor.id()==old(self).groups@.id(),
            member.id()==side.rights@.members.id(),SINGLE ==> old(self).session@.reads.live@.is_empty(),
        ensures final(self).valid(),final(self).groups@==old(self).groups@,
            bound_token(&final(self).session@.reads,&out.1@,&out.0),
            SINGLE ==> final(self).session@.reads.live@.dom()==set![out.1@.key()],
    {
        proof {
            member.agree(&side.rights.borrow().members);
            side.rights.borrow().destructor.agree(self.groups.borrow());
        }
        let result=begin_reader(&self.channel,Tracked(self.session.borrow_mut()));
        proof {
            if SINGLE {
                assert(self.session@.reads.live@.dom() =~= set![result.1@.key()]);
            }
        }
        result
    }
}

// An already admitted offer can arrive after the receiver's last strong
// decrement, before its destructor obtains the lock. The final consumer
// must retire this value along with the complete previously queued suffix.
fn late_commit<T,W,const SINGLE:bool>(pair:&mut Pair<T,W>,rx:Side<false,SINGLE>,
    Tracked(member):Tracked<Member>,state:&mut Suspended<PPtr<T>,true>,
    Tracked(ticket):Tracked<Token<PPtr<T>>>,wake:W)
    ->(out:(Batch<W>,Vec<T>))
    requires old(pair).valid(),rx.valid(),rx.rights@.count.value()==1,
        rx.rights@.members.id()==member.id(),rx.rights@.destructor.id()==old(pair).groups@.id(),
        bound_token(&old(pair).session@.writes,&ticket,old(state)),
        !old(pair).channel.closed,old(pair).channel.fifo@.len()<old(pair).channel.limit,
        old(state).role.ticket.is_none(),
    ensures final(pair).valid(),final(pair).channel.closed,
        !final(pair).groups@@.contains_key(false),
        final(pair).session@.rights.fifo.len()==0,
        out.1@==view_values(old(pair).session@.rights.fifo).push(
            old(pair).session@.rights.private[ticket.key()].value()),
{
    let Tracked(last)=rx.release(Tracked(member)).ok().unwrap();
    let (result,Tracked(active),_,_,_)=write_poll(&mut pair.channel,Tracked(pair.session.borrow_mut()),
        state,Tracked(ticket),wake,false);
    assert(result.is_some() && result.unwrap().is_ok() && active.is_none());
    assert(pair.valid());
    let (wakes,retired)=pair.finish::<false>(Tracked(last));
    let values=retired.unwrap();
    assert(values@ =~= view_values(old(pair).session@.rights.fifo).push(
        old(pair).session@.rights.private[ticket.key()].value()));
    (wakes,values)
}
}

verus! {
// Arbitrarily many clone/drop exchanges can precede the final close.
// Each step retires either member, at the caller's choice. The count
// goes from one to two and back. The destructor authority cannot escape.
fn exchange_members<const SEND:bool>(mut side:Side<SEND,false>,mut member:Tracked<Member>,
    drop_original:&[bool])->(out:(Side<SEND,false>,Tracked<Member>))
    requires side.valid(),side.rights@.count.value()==1,side.rights@.members.id()==member@.id(),
    ensures out.0.valid(),out.0.rights@.count.value()==1,
        out.0.counter.id()==side.counter.id(),out.0.rights@.destructor==side.rights@.destructor,
        out.0.rights@.members.id()==member@.id(),out.1@.id()==member@.id(),
{
    let ghost authority=side.rights@.destructor;
    let ghost counter=side.counter.id();
    let ghost membership=member@.id();
    let mut i=0usize;
    while i<drop_original.len()
        invariant i<=drop_original.len(),side.valid(),side.rights@.count.value()==1,
            side.counter.id()==counter,side.rights@.destructor==authority,
            side.rights@.members.id()==membership,member@.id()==membership,
        decreases drop_original.len()-i,
    {
        let copy=side.duplicate(Tracked(member.borrow()));
        assert(copy@.key()!=member@.key());
        let (retired,survivor)=if drop_original[i] {(member,copy)} else {(copy,member)};
        let released=side.release(retired);
        side=match released {Err(rest)=>rest,Ok(_)=>unreachable!()};
        member=survivor;
        i+=1;
    }
    (side,member)
}
}
