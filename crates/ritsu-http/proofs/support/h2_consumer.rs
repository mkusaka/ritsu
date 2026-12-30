use super::{frame, h2, ledger, request_pages::*, settlement, streams::{self, Action}, Streams};
use std::collections::VecDeque;
use vstd::prelude::*;

verus! {
// The codec and table roots use different SETTINGS adapters. DATA needs
// only the four fields of the concrete codec result, including wire length.
fn receive_data<'a>(s: &mut Streams, f: frame::Frame<'a>) -> (out: Result<Action<'a>, streams::Error>)
    requires streams::valid(*old(s)), f.payload is Data,
    ensures streams::valid(*final(s)),
        out.is_ok() ==> streams::available(*final(s)) + f.len == streams::available(*old(s)),
        match out {
        Ok(Action::Data(k,bytes,end)) => streams::key_id(k) == f.stream
            && super::observed(f.payload) == super::Event::Data(bytes@) && end == (f.flags & 1 != 0),
        _ => true,
    },
{
    let frame::Payload::Data(body) = f.payload else { unreachable!() };
    let event = h2::frame::Frame { stream: f.stream, flags: f.flags, len: f.len,
        payload: h2::frame::Payload::Data(body) };
    proof { streams::data_input(event); }
    let r = s.receive(event,false);
    proof { streams::data_event(*old(s),*s,event,r); }
    match r { Ok((a,_)) => Ok(a), Err(e) => Err(e) }
}

// Per-key induction at the lock boundary. A failed publication closes the
// history, including any prefix already copied into a partially filled page.
enum Step<T> {
    Copy,
    Install(T, Vec<u8>),
    Read,
    Chunk,
    Discard,
}

spec fn live<T>(q: Seq<(Vec<u8>, T)>, at: usize, through: u32, accepted: Seq<u8>, seen: Seq<u8>) -> bool {
    &&& positioned(q,at as int)
    &&& forall|i:int| 0 <= i < q.len() ==> q[i].0.len() <= PAGE
    &&& accepted == seen + unread(q,at as int)
    &&& through == seen.len()
    &&& accepted.len() <= u32::MAX
}

proof fn initial<T>()
    ensures live::<T>(Seq::empty(),0,0,Seq::empty(),Seq::empty()),
{}

// `out` is the actual caller buffer or the charged page and its drain cut.
// No assumption about the number or ordering of copied and owned reads.
fn cut<T>(pages: &mut VecDeque<(Vec<u8>, T)>, offset: &mut usize, through: &mut u32,
    eof: bool, buf: &mut Vec<u8>, n: usize, dst: &mut [u8], step: Step<T>,
    reserve: impl Fn() -> Option<T>, Ghost(accepted): Ghost<Seq<u8>>, Ghost(seen): Ghost<Seq<u8>>)
    -> (out: (bool, Option<(Vec<u8>, usize)>))
    requires live(old(pages)@,*old(offset),*old(through),accepted,seen),
        n <= old(buf).len(), n <= PAGE, accepted.len() + n <= u32::MAX,
        step is Install ==> n > 0,
        !(step is Install || step is Copy) ==> n == 0,
        reserve.requires(()),
    ensures ({
        let all = accepted + old(buf)@.take(n as int);
        let sent = if out.1.is_some() { out.1.unwrap().0@.skip(out.1.unwrap().1 as int) }
            else { final(dst)@.take(*final(through) - *old(through)) };
        if out.0 {
            live(final(pages)@,*final(offset),*final(through),all,seen + sent)
        } else {
            final(pages)@.len() == 0 && *final(through) == seen.len()
                && all == seen + (unread(old(pages)@,*old(offset) as int) + old(buf)@.take(n as int))
        }
    }),
{
    let ghost q = pages@;
    let ghost at = *offset as int;
    let ghost incoming = buf@.take(n as int);
    proof {
        assert(accepted + incoming =~= seen + (unread(q,at) + incoming));
    }
    match step {
        Step::Copy => {
            let ok = push(pages,*offset,&buf[..n],reserve).is_ok();
            proof {
                assert(buf@.subrange(0,n as int) =~= incoming);
                assert(ok ==> live(pages@,*offset,*through,accepted+incoming,seen));
            }
            (ok,None)
        },
        Step::Install(charge, replacement) => {
            ledger::install(pages,buf,replacement,n,charge);
            proof {
                assert(pages@ =~= q.push(pages@.last()));
                append(q,at,pages@.last());
                assert forall|i:int| 0 <= i < pages@.len() implies pages@[i].0.len() <= PAGE by {
                    if i < q.len() { assert(pages@[i] == q[i]); }
                }
                assert(live(pages@,*offset,*through,accepted+incoming,seen));
            }
            (true,None)
        },
        Step::Read => {
            read(pages,offset,through,eof,dst);
            proof {
                let sent = dst@.take(*through - *old(through));
                assert(accepted =~= (seen + sent) + unread(pages@,*offset as int));
                assert forall|i:int| 0 <= i < pages@.len() implies pages@[i].0.len() <= PAGE by {
                    if pages@ != q { assert(pages@[i] == q[i+1]); }
                }
                assert(live(pages@,*offset,*through,accepted,seen+sent));
            }
            (true,None)
        },
        Step::Chunk => {
            if let Some((page,charge,start,_)) = ledger::take(pages,offset,through,eof) {
                let pair = settlement::release_page((page,charge,start));
                proof {
                    advance(q,at,q[0].0.len()-at);
                    assert(accepted =~= (seen + pair.0@.skip(pair.1 as int)) + unread(pages@,0));
                    assert forall|i:int| 0 <= i < pages@.len() implies pages@[i].0.len() <= PAGE by {
                        assert(pages@[i] == q[i+1]);
                    }
                    assert(live(pages@,*offset,*through,accepted,seen+pair.0@.skip(pair.1 as int)));
                }
                (true,Some(pair))
            } else { (true,None) }
        },
        Step::Discard => {
            discard(pages,eof);
            (false,None)
        },
    }
}
}
