// An exclusive call moves the endpoint membership right into the
// suspended operation. A retry returns either the same live call
// or the right to reuse the endpoint. Forgotten calls are excluded.
include!("endpoint_groups.rs");

verus! {
struct UniqueCall<P,const SEND:bool> {
    state:Suspended<P,SEND>,
    token:Tracked<Token<P>>,
    member:Tracked<Member>,
}
impl<P,const SEND:bool> UniqueCall<P,SEND> {
    spec fn owns(&self,r:&Registry<P>,side:&Side<SEND,true>)->bool {
        &&& side.valid()
        &&& side.rights@.members.id()==self.member@.id()
        &&& bound_token(r,&self.token@,&self.state)
        &&& r.live@.dom()==set![self.token@.key()]
    }
}

enum ExclusiveTurn<P,const SEND:bool> {
    Pending(UniqueCall<P,SEND>),
    Released(Tracked<Member>),
}
impl<P,const SEND:bool> ExclusiveTurn<P,SEND> {
    spec fn valid(&self,r:&Registry<P>,side:&Side<SEND,true>,previous:&UniqueCall<P,SEND>)->bool {
        match self {
            ExclusiveTurn::Pending(call)=>call.owns(r,side) && call.member==previous.member
                && call.token@.key()==previous.token@.key(),
            ExclusiveTurn::Released(m)=>r.live@.is_empty() && *m==previous.member,
        }
    }
}

impl<T,W> Pair<T,W> {
    fn exclusive_send(&mut self,side:&Side<true,true>,member:Tracked<Member>,value:T)
        ->(out:UniqueCall<PPtr<T>,true>)
        requires old(self).valid(),side.valid(),side.rights@.destructor.id()==old(self).groups@.id(),
            member@.id()==side.rights@.members.id(),old(self).session@.writes.live@.is_empty(),
        ensures final(self).valid(),final(self).groups==old(self).groups,
            out.owns(&final(self).session@.writes,side),out.member==member,
    {
        let (state,token)=self.offer(side,Tracked(member.borrow()),value);
        UniqueCall{state,token,member}
    }

    fn exclusive_recv(&mut self,side:&Side<false,true>,member:Tracked<Member>)
        ->(out:UniqueCall<(),false>)
        requires old(self).valid(),side.valid(),side.rights@.destructor.id()==old(self).groups@.id(),
            member@.id()==side.rights@.members.id(),old(self).session@.reads.live@.is_empty(),
        ensures final(self).valid(),final(self).groups==old(self).groups,
            out.owns(&final(self).session@.reads,side),out.member==member,
    {
        let (state,token)=self.receive(side,Tracked(member.borrow()));
        UniqueCall{state,token,member}
    }

    // None means Drop, Some is a real poll. A selected retry still
    // occupies the exclusive borrow even after its ticket is detached.
    fn sender_turn(&mut self,side:&Side<true,true>,call:UniqueCall<PPtr<T>,true>,action:Option<W>,waited:bool)
        ->(out:(ExclusiveTurn<PPtr<T>,true>,Option<Result<(),T>>,Option<W>,Option<(u128,W)>,Option<(u128,W)>))
        requires old(self).valid(),call.owns(&old(self).session@.writes,side),
            side.rights@.destructor.id()==old(self).groups@.id(),
            action.is_some() && !waited ==> call.state.role.ticket.is_none()
                && (old(self).channel.closed || old(self).channel.fifo@.len()<old(self).channel.limit),
            action.is_some() ==> may_poll(old(self).channel.writers@,call.state.role.ticket,
                old(self).channel.wn,old(self).channel.closed,old(self).channel.fifo@.len(),
                old(self).channel.limit,true),
        ensures final(self).valid(),final(self).groups==old(self).groups,
            final(self).session@.reads==old(self).session@.reads,
            out.0.valid(&final(self).session@.writes,side,&call),
            (out.0 is Pending)==out.1.is_none(),
            action.is_none() ==> final(self).session@.rights.fifo==old(self).session@.rights.fifo,
            action.is_none() ==> out.1==Some(Err::<(),T>(
                old(self).session@.rights.private[call.token@.key()].value())),
    {
        proof {side.rights.borrow().destructor.agree(self.groups.borrow());}
        let UniqueCall{mut state,token,member}=call;
        match action {
            Some(w)=>{
                let (result,Tracked(next),old_wake,reader,writer)=write_poll(&mut self.channel,
                    Tracked(self.session.borrow_mut()),&mut state,token,w,waited);
                let turn=if result.is_some() {
                    assert(self.session@.writes.live@.dom() =~= Set::empty());
                    ExclusiveTurn::Released(member)
                } else {
                    ExclusiveTurn::Pending(UniqueCall{state,token:Tracked(next.tracked_unwrap()),member})
                };
                (turn,result,old_wake,reader,writer)
            },
            None=>{
                let (value,old_wake,writer)=withdraw_writer(&mut self.channel,
                    Tracked(self.session.borrow_mut()),state,token);
                assert(self.session@.writes.live@.dom() =~= Set::empty());
                (ExclusiveTurn::Released(member),Some(Err(value)),old_wake,None,writer)
            },
        }
    }

    fn receiver_turn(&mut self,side:&Side<false,true>,call:UniqueCall<(),false>,action:Option<W>)
        ->(out:(ExclusiveTurn<(),false>,Option<Option<T>>,Option<W>,Option<(u128,W)>,Option<(u128,W)>))
        requires old(self).valid(),call.owns(&old(self).session@.reads,side),
            side.rights@.destructor.id()==old(self).groups@.id(),
            action.is_some() ==> may_poll(old(self).channel.readers@,call.state.role.ticket,
                old(self).channel.rn,old(self).channel.closed,old(self).channel.fifo@.len(),
                old(self).channel.limit,false),
        ensures final(self).valid(),final(self).groups==old(self).groups,
            final(self).session@.writes==old(self).session@.writes,
            out.0.valid(&final(self).session@.reads,side,&call),
            (out.0 is Pending)==out.1.is_none(),
            action.is_none() ==> out.1==Some(None::<T>)
                && final(self).session@.rights.fifo==old(self).session@.rights.fifo,
    {
        proof {side.rights.borrow().destructor.agree(self.groups.borrow());}
        let UniqueCall{mut state,token,member}=call;
        match action {
            Some(w)=>{
                let (result,Tracked(next),old_wake,writer)=read_poll(&mut self.channel,
                    Tracked(self.session.borrow_mut()),&mut state,token,w);
                let turn=if result.is_some() {
                    assert(self.session@.reads.live@.dom() =~= Set::empty());
                    ExclusiveTurn::Released(member)
                } else {
                    ExclusiveTurn::Pending(UniqueCall{state,token:Tracked(next.tracked_unwrap()),member})
                };
                (turn,result,old_wake,None,writer)
            },
            None=>{
                let (old_wake,reader)=withdraw_reader(&mut self.channel,
                    Tracked(self.session.borrow_mut()),state,token);
                assert(self.session@.reads.live@.dom() =~= Set::empty());
                (ExclusiveTurn::Released(member),Some(None),old_wake,reader,None)
            },
        }
    }
}
}

verus! {
// The single member is needed to begin another call or to release
// the endpoint. An outstanding call prevents both uses.
proof fn no_overlap<const SEND:bool>(tracked side:&Side<SEND,true>,
        tracked held:&mut Member,tracked other:&Member)
    requires side.valid(),old(held).id()==side.rights@.members.id(),
        other.id()==side.rights@.members.id(),
    ensures false,
{
    held.agree(&side.rights.borrow().members);
    other.agree(&side.rights.borrow().members);
    let first=held.key();
    let second=other.key();
    let keys=side.rights@.members@.dom();
    assert(keys.contains(first) && keys.contains(second));
    held.disjoint(other);
    assert(first!=second);
    assert(keys.remove(first).contains(second));
    assert(keys.remove(first).len()==0);
}
}

verus! {
// A reader and writer are both outstanding. The reader has already
// been selected and the buffer has at least one committed payload.
// Closing the producer after withdrawal must preserve this suffix.
// The sole receiver cancels the selected retry and starts a fresh one
// to drain the first payload, then retires all remaining values.
fn withdraw_and_drain<T,W>(pair:&mut Pair<T,W>,tx:Side<true,true>,rx:Side<false,true>,
    send:UniqueCall<PPtr<T>,true>,recv:UniqueCall<(),false>,wake:W)
    ->(out:(T,T,Vec<T>))
    requires old(pair).valid(),send.owns(&old(pair).session@.writes,&tx),
        recv.owns(&old(pair).session@.reads,&rx),
        tx.rights@.destructor.id()==old(pair).groups@.id(),
        rx.rights@.destructor.id()==old(pair).groups@.id(),
        old(pair).session@.rights.fifo.len()>0,
        recv.state.role.ticket.is_some(),
        !queued(old(pair).channel.readers@,recv.state.role.ticket),
    ensures final(pair).valid(),final(pair).channel.closed,
        !final(pair).groups@@.contains_key(true),!final(pair).groups@@.contains_key(false),
        final(pair).session@.rights.fifo.len()==0,final(pair).session@.rights.private.is_empty(),
        final(pair).session@.reads.live@.is_empty(),final(pair).session@.writes.live@.is_empty(),
        out.0==old(pair).session@.rights.private[send.token@.key()].value(),
        out.1==old(pair).session@.rights.fifo[0].value(),
        out.2@==view_values(old(pair).session@.rights.fifo.drop_first()),
{
    let (turn,returned,_,_,_)=pair.sender_turn(&tx,send,None,false);
    let member=match turn {ExclusiveTurn::Released(m)=>m,_=>{assert(false);unreached()}};
    let last=tx.release(member).ok().unwrap();
    let _=pair.finish::<true>(last);
    let (turn,_,_,_,_)=pair.receiver_turn(&rx,recv,None);
    let member=match turn {ExclusiveTurn::Released(m)=>m,_=>{assert(false);unreached()}};
    let (mut state,token)=begin_reader(&pair.channel,Tracked(pair.session.borrow_mut()));
    let (result,_,_,_)=read_poll(&mut pair.channel,Tracked(pair.session.borrow_mut()),
        &mut state,token,wake);
    let first=result.unwrap().unwrap();
    assert(pair.session@.reads.live@.dom() =~= Set::empty());
    assert(pair.valid());
    let last=rx.release(member).ok().unwrap();
    let (_,remaining)=pair.finish::<false>(last);
    proof {settled(&pair.channel,&pair.session@);}
    (returned.unwrap().unwrap_err(),first,remaining.unwrap())
}
}
