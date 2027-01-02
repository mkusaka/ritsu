//! scripts/http-links.py puts the driver's DATA delivery and its accounting of
//! written pages here. A mailbox is a model of what proofs/support/link_h2_mail.rs
//! shows of the real one: the bytes it holds and the bytes returned to it.
#![allow(unused_imports, unused_mut, unused_variables, unused_assignments, dead_code)]
#![feature(proc_macro_hygiene)]
use vstd::prelude::*;
fn main() {}

verus! {
const PAGE: usize = 16384;
#[derive(Clone, Copy, PartialEq, Eq)]
struct Key { id: u32, generation: u64 }
struct Budget;
struct Command { n: usize }
struct Trailers;
struct State { data: Ghost<Seq<u8>>, returned: Ghost<int>, trailers: Option<Trailers>, eof: bool }
impl State {
    #[verifier::external_body]
    fn needs_page(&self) -> bool { unimplemented!() }
    // A page moves out of the wire buffer. A refused store leaves nothing.
    #[verifier::external_body]
    fn install(&mut self, budget: &Budget, buf: &mut Vec<u8>, len: usize, end: bool) -> (r: Result<(), ()>)
        requires len <= old(buf)@.len(),
        ensures final(self).returned == old(self).returned,
            final(self).data@ == if r is Ok { old(self).data@ + old(buf)@.take(len as int) } else { Seq::empty() },
    { unimplemented!() }
    #[verifier::external_body]
    fn push(&mut self, budget: &Budget, data: &[u8], end: bool) -> (r: Result<(), ()>)
        ensures final(self).returned == old(self).returned,
            final(self).data@ == if r is Ok { old(self).data@ + data@ } else { Seq::empty() },
    { unimplemented!() }
    #[verifier::external_body]
    fn written(&mut self, len: usize, terminal: bool) -> (r: (Option<Command>, bool))
        ensures final(self).returned@ == old(self).returned@ + len, final(self).data == old(self).data,
    { unimplemented!() }
}
struct Notify;
impl Notify { fn notify_one(&self) {} }
struct Mail { state: State, changed: Notify, revisit: Ghost<nat> }
impl Mail {
    #[verifier::external_body]
    fn revisit(&mut self, _g: Ghost<()>)
        ensures final(self).revisit@ == old(self).revisit@ + 1, final(self).state == old(self).state,
    { unimplemented!() }
}
struct Row { key: Key, mail: Mail, draining: bool, check_grant: bool, notify_input: bool, receipt: Option<u64>, command: Option<Command>, child: Option<u64> }
impl Row {
    #[verifier::external_body]
    fn load(&mut self, streams: &mut Streams, next: (Option<Command>, bool)) -> (r: Result<(), ()>)
        ensures final(self).key == old(self).key, final(self).mail == old(self).mail,
    { unimplemented!() }
}
enum Action { Reset(u32, u32), Other }
struct Streams { grants: Ghost<Seq<bool>> }
struct Codec;
mod credit {
    use super::*;
    // credit::grant with no key sends what the connection owes; force sends
    // all of it. proofs/h2_output.rs proves it.
    #[verifier::external_body]
    pub(super) fn grant(c: &mut Codec, selected: &mut u64, streams: &mut Streams, key: Option<Key>, force: bool) -> (sent: bool)
        requires key is None,
        ensures final(streams).grants@ == old(streams).grants@.push(force),
    { unimplemented!() }
}
fn take(flag: &mut bool) -> (r: bool)
    ensures r == *old(flag), !*final(flag),
{
    let r = *flag;
    *flag = false;
    r
}
impl Streams {
    #[verifier::external_body]
    fn receive_stalled(&self, key: Key) -> bool { unimplemented!() }
    #[verifier::external_body]
    fn grant_due(&self, key: Option<Key>) -> bool { unimplemented!() }
    #[verifier::external_body]
    fn discard_data(&mut self, key: Key) -> (r: Result<Action, ()>)
        ensures r is Ok && r->Ok_0 is Reset ==> r->Ok_0->Reset_0 == key.id,
    { unimplemented!() }
}

spec fn distinct(live: Seq<Row>) -> bool {
    forall|i: int, j: int| 0 <= i < j < live.len() ==> live[i].key.id != live[j].key.id
}
mod routes {
    use super::*;
    // routes::keyed and routes::written are proved in proofs/h2_output.rs.
    #[verifier::external_body]
    pub(super) fn keyed(live: &Vec<Row>, key: Key) -> (r: Option<usize>)
        requires distinct(live@),
        ensures r is Some ==> r->0 < live@.len() && live@[r->0 as int].key == key,
            forall|j: int| 0 <= j < live@.len() && #[trigger] live@[j].key == key ==> r == Some(j as usize),
    { unimplemented!() }
    // routes::joined is proved in proofs/h2_output.rs.
    #[verifier::external_body]
    pub(super) fn joined(row: &mut Row)
        ensures final(row).child is None, final(row).key == old(row).key, final(row).mail == old(row).mail,
            final(row).draining == old(row).draining, final(row).check_grant == old(row).check_grant,
            final(row).receipt == old(row).receipt, final(row).command == old(row).command,
    { unimplemented!() }
    #[verifier::external_body]
    pub(super) fn written(live: &mut Vec<Row>, id: u32, cmd: Option<Command>) -> (r: Option<usize>)
        requires distinct(old(live)@),
        ensures final(live)@.len() == old(live)@.len(),
            forall|j: int| #![trigger final(live)@[j]] #![trigger old(live)@[j]] 0 <= j < old(live)@.len() ==> final(live)@[j].key == old(live)@[j].key
                && final(live)@[j].mail == old(live)@[j].mail
                && final(live)@[j].receipt == old(live)@[j].receipt
                && (old(live)@[j].key.id != id ==> final(live)@[j] == old(live)@[j])
                && (old(live)@[j].key.id == id ==> r == Some(j as usize)),
            r is Some ==> r->0 < old(live)@.len() && old(live)@[r->0 as int].key.id == id,
    { unimplemented!() }
}

struct Ready;
impl Ready { fn set(&mut self, i: usize, present: bool) {} }
struct Wire { buf: Vec<u8>, codec: Codec, selected: u64 }
struct Driver {
    live: Vec<Row>, streams: Streams, wire: Wire, budget: Budget, return_credit: bool,
    resets: Ghost<Seq<u32>>,
}
impl Driver {
    #[verifier::external_body]
    fn reset(&mut self, id: u32, e: u32)
        ensures final(self).resets@ == old(self).resets@.push(id), final(self).live == old(self).live,
            final(self).return_credit == old(self).return_credit, final(self).wire == old(self).wire,
    { unimplemented!() }

    // Only the row of the frame's stream receives its bytes. A frame that the
    // wire collected across reads may move with its buffer; no other may.
    fn deliver(&mut self, key: Key, data: Option<(&[u8], bool)>, trailers: Option<Trailers>, direct: bool,
        padded: bool, notify: &mut bool) -> (r: Result<(), ()>)
        requires distinct(old(self).live@),
            exists|j: int| 0 <= j < old(self).live@.len() && old(self).live@[j].key == key,
            direct && data is Some ==> (data->0).0@.len() <= old(self).wire.buf@.len()
                && (data->0).0@ == old(self).wire.buf@.take((data->0).0@.len() as int),
        ensures final(self).live@.len() == old(self).live@.len(),
            forall|j: int| 0 <= j < old(self).live@.len() && old(self).live@[j].key != key
                ==> #[trigger] final(self).live@[j] == old(self).live@[j],
            forall|j: int| 0 <= j < old(self).live@.len()
                ==> #[trigger] final(self).live@[j].key == old(self).live@[j].key,
            r is Ok ==> exists|i: int| {
                &&& 0 <= i < old(self).live@.len() && #[trigger] old(self).live@[i].key == key
                &&& forall|j: int| 0 <= j < old(self).live@.len() && j != i
                    ==> #[trigger] final(self).live@[j] == old(self).live@[j]
                &&& data is None ==> final(self).live@[i].notify_input && *final(notify)
                &&& data is Some ==> {
                    let held = final(self).live@[i].mail.state.data@;
                    ||| held == old(self).live@[i].mail.state.data@ + (data->0).0@
                        && final(self).return_credit == old(self).return_credit
                        && final(self).live@[i].notify_input && *final(notify)
                    ||| held == Seq::<u8>::empty() && final(self).return_credit
                        && (final(self).resets@ == old(self).resets@ || final(self).resets@ == old(self).resets@.push(key.id))
                }
            },
    {
        /* DELIVER */
        Ok(())
    }

    // The connection's credit is handed on once, and is not lost before that.
    fn hand_over(&mut self, output_or_low_room: bool) -> (r: Result<bool, ()>)
        ensures !final(self).return_credit,
            final(self).streams.grants@ == if old(self).return_credit || output_or_low_room {
                old(self).streams.grants@.push(old(self).return_credit)
            } else {
                old(self).streams.grants@
            },
            final(self).live == old(self).live,
    {
        /* HAND_OVER */
        Ok(false)
    }

    // A joined task releases the seat of its own row, and of no other.
    fn joined(&mut self, key: Key)
        requires distinct(old(self).live@),
        ensures final(self).live@.len() == old(self).live@.len(),
            forall|j: int| 0 <= j < old(self).live@.len() && old(self).live@[j].key != key
                ==> #[trigger] final(self).live@[j] == old(self).live@[j],
            forall|j: int| 0 <= j < old(self).live@.len() && #[trigger] old(self).live@[j].key == key ==> {
                &&& final(self).live@[j].child is None && final(self).live@[j].key == key
                &&& final(self).live@[j].mail.state == old(self).live@[j].mail.state
                &&& final(self).live@[j].mail.revisit@ == old(self).live@[j].mail.revisit@ + 1
            },
    {
        /* JOINED */
    }

    spec fn owed(w: Option<(u32, usize, Option<Command>)>, id: u32) -> int {
        match w { Some(x) if x.0 == id && x.2 is None => x.1 as int, _ => 0 }
    }

    // One written command: its row gets the bytes back only when it is whole.
    fn one(&mut self, id: u32, len: usize, resume: Option<Command>, ready: &mut Ready) -> (r: Result<(), ()>)
        requires distinct(old(self).live@),
        ensures final(self).live@.len() == old(self).live@.len(), distinct(final(self).live@),
            forall|j: int| 0 <= j < old(self).live@.len() ==> #[trigger] final(self).live@[j].key == old(self).live@[j].key,
            r is Ok ==> forall|j: int| 0 <= j < old(self).live@.len()
                ==> #[trigger] final(self).live@[j].mail.state.returned@ == old(self).live@[j].mail.state.returned@
                    + Self::owed(Some((id, len, resume)), old(self).live@[j].key.id),
    {
        let ghost resumed = resume is Some;
        /* ONE */
        Ok(())
    }

    // Two commands of one stream return their bytes in one step, and no bytes
    // move between streams.
    fn written(&mut self, mut first: Option<(u32, usize, Option<Command>)>,
        mut second: Option<(u32, usize, Option<Command>)>, ready: &mut Ready) -> (r: Result<(), ()>)
        requires distinct(old(self).live@),
            first is Some ==> (first->0).1 <= 32768, second is Some ==> (second->0).1 <= 32768,
        ensures r is Ok ==> forall|j: int| 0 <= j < old(self).live@.len()
            ==> #[trigger] final(self).live@[j].mail.state.returned@ == old(self).live@[j].mail.state.returned@
                + Self::owed(first, old(self).live@[j].key.id) + Self::owed(second, old(self).live@[j].key.id),
    {
        let ghost before = (first, second);
        /* MERGE */
        let ghost merged = (first, second);
        assert forall|id: u32| #[trigger] Self::owed(merged.0, id) + Self::owed(merged.1, id)
            == Self::owed(before.0, id) + Self::owed(before.1, id) by {}
        if let Some((id, len, resume)) = first {
            self.one(id, len, resume, ready)?;
        }
        let ghost middle = self.live@;
        assert forall|j: int| #![trigger middle[j]] 0 <= j < old(self).live@.len() implies
            middle[j].key == old(self).live@[j].key && middle[j].mail.state.returned@
            == old(self).live@[j].mail.state.returned@ + Self::owed(merged.0, old(self).live@[j].key.id) by {}
        if let Some((id, len, resume)) = second {
            self.one(id, len, resume, ready)?;
        }
        assert forall|j: int| 0 <= j < old(self).live@.len() implies
            #[trigger] self.live@[j].mail.state.returned@ == old(self).live@[j].mail.state.returned@
            + Self::owed(before.0, old(self).live@[j].key.id) + Self::owed(before.1, old(self).live@[j].key.id) by {
            assert(middle[j].key == old(self).live@[j].key);
        }
        Ok(())
    }
}
}
