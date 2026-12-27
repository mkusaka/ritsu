"""Check that channel reservation and restore sites still match fair_channel.rs."""
import runpy
from pathlib import Path

helpers = runpy.run_path(str(Path(__file__).with_name("future-cuts.py")))
compact, body, source = helpers["compact"], helpers["body"], helpers["source"]


def exact(text, signature, expected):
    if body(text, signature) != compact(expected):
        raise ValueError(f"review reservation projection at {signature}")


def check(fair, primitives, channel, rendezvous, proof):
    queue = body(fair, "impl FairQueue")
    outside = body(queue, "fn unreserved(").replace("self.overdue.len()", "reserved")
    inside = body(queue, "fn admits(").replace("self.overdue.range(..ticket).count()", "older")
    exact(proof, "fn unreserved(", outside)
    exact(proof, "fn admits(", inside)
    exact(queue, "fn poll(", """
        let mut turn=Turn{granted:false,retired:None,forward:None,};
        let Some(id)=*ticket else{
            let ready=closed||self.unreserved(available)>0;
            (turn.granted,turn.retired)=self.waiting.poll_retry(ticket,waker,ready);
            return turn;
        };
        if self.waiting.contains(id){
            (_,turn.retired)=self.waiting.poll_retry(ticket,waker,false);
        }else if closed||self.admits(id,available){
            self.overdue.remove(&id);
            (turn.granted,turn.retired)=self.waiting.poll_retry(ticket,waker,true);
        }else{
            self.overdue.insert(id);
            self.waiting.restore(id,waker);
            if available>0&&self.waiting.first()<Some(id){
                turn.forward=self.select();
            }
        }
        turn
    """)
    exact(queue, "fn select(", "self.waiting.select().map(|(_,waker)|waker)")
    exact(queue, "fn abandon(", """
        if let Some(id)=ticket{self.overdue.remove(id);}
        self.waiting.abandon(ticket)
    """)
    exact(primitives, "fn first(", "first(&self.pending)")
    exact(primitives, "fn restore(", """
        let replaced=self.pending.insert(ticket,waker);
        assert!(replaced.is_none(),"ticket was still waiting");
    """)
    exact(primitives, "fn select(&mut self)->Option<(Ticket,W)>", """
        if self.is_empty(){return None;}
        extract(&mut self.pending)
    """)
    exact(channel, "fn ready_first(", """
        let available=state.available(SEND,self.shared.limit);
        state.closed||Self::queue(state).unreserved(available)>0
    """)
    for text, operation in [
        (channel, "Self::queue(&mut state).poll(&mut self.pending.role.ticket,wake,available,closed)"),
        (channel, ".writers.unreserved(state.available(true,shared.limit))"),
        (channel, "state.readers.unreserved(state.queue.len())==0"),
        (channel, "enroll(sleepers,readers.unreserved(queue.len()),*closed)"),
        (rendezvous, "readers.poll(&mut request.ticket,wake,offers.len(),*closed)"),
        (rendezvous, "state.readers.unreserved(state.offers.len())==0"),
    ]:
        if text.count(compact(operation)) != 1:
            raise ValueError(f"review reservation site: {operation}")


if __name__ == "__main__":
    inputs = [source("crates/ritsu/" + path) for path in (
        "src/channel/fair.rs", "src/primitives.rs", "src/channel.rs",
        "src/channel/rendezvous.rs", "proofs/fair_channel.rs",
    )]
    check(*inputs)
    changes = [
        (0, "self.overdue.len()", "0"),
        (0, "range(..ticket)", "range(..=ticket)"),
        (0, "self.overdue.insert(id);", ""),
        (0, "self.waiting.restore(id,waker)", "self.waiting.restore(id+1,waker)"),
        (0, "turn.forward=self.select();", ""),
        (0, "self.overdue.remove(id);", ""),
        (1, "self.pending.insert(ticket,waker)", "self.pending.insert(self.next,waker)"),
        (2, "readers.unreserved(queue.len())", "queue.len()"),
        (3, "state.readers.unreserved(state.offers.len())", "state.offers.len()"),
        (4, "available>older", "available>=older"),
    ]
    for index, old, new in changes:
        changed = inputs.copy()
        changed[index] = changed[index].replace(old, new)
        try:
            check(*changed)
        except ValueError:
            continue
        raise ValueError(f"accepted reservation mutation: {old}")
    print(f"Channel reservation cuts matched, {len(changes)} mutations rejected")
