// The loan names a borrow, not a queue key: forgetting can strand a
// private input even when a new borrow recovers the same registration.
use vstd::resource::map::{GhostMapAuth,GhostPointsTo};
verus! {
struct Borrowed<P,const SEND:bool> {
    pending:Suspended<P,SEND>,
    loan:Tracked<GhostPointsTo<nat,P>>,
}

impl<P,const SEND:bool> Borrowed<P,SEND> {
    spec fn live(self,a:&GhostMapAuth<nat,P>,owners:Owners)->bool {
        &&& self.loan@.id()==a.id()
        &&& self.pending.payload==Some(self.loan@.value())
        &&& assigned(owners,self.loan@.key(),self.pending.role.ticket)
    }
}

proof fn distinct_borrows<P>(tracked x:&mut GhostPointsTo<nat,P>,tracked y:&GhostPointsTo<nat,P>)
    requires old(x).id()==y.id(),
    ensures old(x).key()!=y.key(),final(x)@==old(x)@,final(x).id()==old(x).id(),
{
    x.disjoint(y);
}

fn lend<P,const SEND:bool>(s:Suspended<P,SEND>,Tracked(a):Tracked<&mut GhostMapAuth<nat,P>>,Ghost(f):Ghost<nat>)
    ->(h:Borrowed<P,SEND>)
    requires s.payload.is_some(),s.role.ticket.is_none(),!old(a)@.contains_key(f),
    ensures h.pending==s,h.loan@.key()==f,h.loan@.id()==final(a).id(),
        h.loan@.value()==s.payload.unwrap(),final(a).id()==old(a).id(),
        final(a)@==old(a)@.insert(f,s.payload.unwrap()),
{
    let tracked loan=a.insert(f,s.payload.unwrap());
    Borrowed{pending:s,loan:Tracked(loan)}
}

fn reborrow<T,W,P,const SEND:bool>(c:&mut Channel<T,W>,h:&mut Borrowed<P,SEND>,
    Tracked(a):Tracked<&GhostMapAuth<nat,P>>)
    requires old(c).inv(),old(h).live(a,old(c).owners(SEND)),
        SEND ==> old(c).log@.private.contains_key(old(h).loan@.key()),
    ensures final(c).inv(),final(h).live(a,final(c).owners(SEND)),final(h).loan==old(h).loan,
        final(c).log@.private==old(c).log@.private,
        final(c).writers@==old(c).writers@,final(c).wd@==old(c).wd@,final(c).wn==old(c).wn,
        final(c).fifo@==old(c).fifo@,final(c).log@.accepted==old(c).log@.accepted,
        ({
            let t=final(h).pending.role.ticket;
            let q=old(c).waiting(SEND);
            if old(h).pending.role.ticket.is_some() || q.is_empty() {t==old(h).pending.role.ticket}
            else {
                &&& t.is_some() && q.contains_key(t.unwrap())
                &&& forall|j:u128| #[trigger] q.contains_key(j) ==> t.unwrap()<=j
                &&& !assigned(final(c).owners(SEND),old(c).owners(SEND)[t.unwrap()],t)
            }
        }),
{
    c.recover_exclusive(&mut h.pending.role,Ghost(h.loan@.key()));
}

// Only Pending returns a handle. Cancellation returns the input to the
// retirement path, not to the public caller of Drop.
fn writer_cut<T,W>(c:&mut Channel<T,W>,h:Borrowed<T,true>,wake:Option<W>,waited:bool,
    Tracked(a):Tracked<&mut GhostMapAuth<nat,T>>)
    ->(out:Result<Result<(),T>,Borrowed<T,true>>)
    requires old(c).inv(),old(a)@==old(c).log@.private,h.live(old(a),old(c).log@.wl),
        wake.is_some() ==> old(c).can_poll(true,h.pending.role.ticket),
        wake.is_some() && !waited ==> h.pending.role.ticket.is_none() && old(c).ready(true,None),
    ensures final(c).inv(),final(a).id()==old(a).id(),final(a)@==final(c).log@.private,
        match out {
            Err(next)=>wake.is_some() && next.loan==h.loan && next.live(final(a),final(c).log@.wl)
                && next.pending.role.ticket.is_some() && final(a)@==old(a)@,
            Ok(r)=>final(a)@==old(a)@.remove(h.loan@.key()) && assigned(final(c).log@.wl,h.loan@.key(),None)
                && match r {
                    Err(v)=>v==h.loan@.value() && (wake.is_none() || old(c).closed),
                    Ok(())=>wake.is_some() && final(c).log@.accepted==old(c).log@.accepted.push(h.loan@.value()),
                },
        },
{
    let Borrowed{mut pending,loan:Tracked(loan)}=h;
    proof {loan.agree(a);}
    let result=if let Some(w)=wake {
        match c.send_turn(&mut pending,w,waited,Ghost(loan.key())).0 {
            None=>return Err(Borrowed{pending,loan:Tracked(loan)}),
            Some(r)=>r,
        }
    } else {Err(c.cancel_offer(pending,Ghost(loan.key())).0)};
    proof {a.delete_points_to(loan);}
    Ok(result)
}

fn reader_cut<T,W>(c:&mut Channel<T,W>,h:Borrowed<(),false>,wake:Option<W>,
    Tracked(a):Tracked<&mut GhostMapAuth<nat,()>>)
    ->(out:Result<Option<T>,Borrowed<(),false>>)
    requires old(c).inv(),h.live(old(a),old(c).log@.rl),
        wake.is_some() ==> old(c).can_poll(false,h.pending.role.ticket),
    ensures final(c).inv(),final(a).id()==old(a).id(),
        match out {
            Err(next)=>wake.is_some() && next.loan==h.loan && next.live(final(a),final(c).log@.rl)
                && next.pending.role.ticket.is_some() && final(a)@==old(a)@,
            Ok(v)=>final(a)@==old(a)@.remove(h.loan@.key()) && assigned(final(c).log@.rl,h.loan@.key(),None)
                && (wake.is_none() ==> v.is_none() && final(c).fifo@==old(c).fifo@),
        },
{
    let Borrowed{mut pending,loan:Tracked(loan)}=h;
    proof {loan.agree(a);}
    let result=if let Some(w)=wake {
        match c.receive_turn(&mut pending,w,Ghost(loan.key())).0 {
            None=>{
                assert(assigned(c.log@.rl,loan.key(),pending.role.ticket));
                assert(pending.payload==Some(loan.value()));
                assert(pending.role.ticket.is_some());
                return Err(Borrowed{pending,loan:Tracked(loan)});
            },
            Some(v)=>v,
        }
    } else {
        c.cancel_receive(pending,Ghost(loan.key()));
        None
    };
    proof {a.delete_points_to(loan);}
    Ok(result)
}
}
