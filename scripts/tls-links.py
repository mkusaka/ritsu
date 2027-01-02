#!/usr/bin/env python3
"""Project local TLS adapter decisions; foreign I/O observations are inputs."""
import argparse
import os
from pathlib import Path
import re
import subprocess
import tempfile

from rust_source import Source, blank, close
from wrong_rules import REFUSED, ROOT

TLS = ROOT / "crates/ritsu-tls"


def replace(text, old, new):
    if text.count(old) != 1:
        raise ValueError(f"review projection of {old!r}")
    return text.replace(old, new)


def body(path, signature, *, before=None):
    path = ROOT / path if path.startswith("crates/") else TLS / "src" / path
    text = path.read_text()
    matches = [(begin, end) for _, start, begin, end, _ in Source(path).functions
               if (before is None or start < text.index(before)) and " ".join(text[start:begin].split()) == signature]
    if len(matches) != 1:
        raise ValueError(f"expected one body for {path.name}: {signature}")
    a, b = matches[0]
    return text[a:b]


def group(text, head):
    at = text.index(head) + len(head) - 1
    if text.count(head) != 1 or text[at] != "{":
        raise ValueError(f"review branch {head!r}")
    return text[at:close(blank(text), at)]


def bound(text, expected):
    """Pin one source-order/identity cut and reject a substitution of its last use."""
    def normalize(source):
        return re.sub(r"\s+(?=\.)", "", " ".join(blank(source).split()))

    actual = normalize(text)
    expected = normalize(expected)
    if actual.count(expected) != 1:
        raise ValueError(f"review adapter cut: {expected}")


def glue(text, cut, wrong, label):
    bound(text, cut)
    try:
        bound(replace(text, wrong[0], wrong[1]), cut)
    except ValueError as e:
        if "review adapter cut:" in str(e):
            print(f"Rejected source cut: {label}", flush=True)
            return
        raise
    raise SystemExit(f"not refused: {label}")


def verify(name, parts, controls):
    text = (TLS / "proofs/support" / f"link_{name}.rs").read_text()
    for key, part in parts.items():
        text = replace(text, "/* " + key + " */", part)
    with tempfile.TemporaryDirectory(dir=ROOT / ".tools") as tmp:
        tmp = Path(tmp)
        (tmp / "crates").symlink_to(ROOT / "crates", target_is_directory=True)
        proof = tmp / f"link_{name}.rs"
        proof.write_text(text)
        verus = os.getenv("VERUS", ".tools/verus-x86-linux/verus")
        subprocess.run([verus, proof], check=True)
        for label, before, after in controls:
            proof.write_text(replace(text, before, after))
            result = subprocess.run([verus, proof], text=True, stdout=subprocess.PIPE,
                                    stderr=subprocess.STDOUT)
            if result.returncode != 1 or "verification results::" not in result.stdout or not any(
                    diagnostic in result.stdout for diagnostic in REFUSED):
                raise SystemExit(f"not refused: {label}\n{result.stdout}")
            print(f"Rejected: {label}", flush=True)


def read():
    poll = "stream/poll.rs"
    src_take = body(poll, "fn take(&mut self, dst: &mut [u8]) -> Option<io::Result<usize>>")
    glue(src_take, "{ self.0.shared.session.lock().unwrap().take(dst) }",
         (".take(dst)", ".take(&mut [])"), "take a different destination")
    defer = body(poll, "fn deferred(&mut self) -> Option<io::Error>")
    glue(defer, "{ self.0.deferred.take() }", ("self.0.deferred.take()", "None"), "lose the saved input error")
    step = body(poll, "fn process(&mut self) -> Poll<io::Result<()>>")
    glue(step, "{ let (read, state, cx) = self; let TlsReadHalf { receiver, shared, .. } = &mut **read; "
         "ready!(shared.poll_input(cx, |cx| receiver.poll_fill(state, cx)))?; read.feed(); Poll::Ready(Ok(())) }",
         ("read.feed();", ""), "return Ready without feeding this poll's input")
    feed = body("stream.rs", "fn feed(&mut self) -> usize")
    glue(feed, "let (count, failed) = { let mut session = shared.session.lock().unwrap(); "
         "session.feed(meter, receiver.input()) }; receiver.consume(count); "
         "send_slot::report(&mut Gate::new(&shared.sender), failed); count",
         ("receiver.consume(count);", "receiver.consume(0);"), "report feeding without consuming the prefix")
    read_poll = body(poll, "fn poll_read( &mut self, state: &mut PollState, cx: &mut Context<'_>, dst: &mut [u8], ) -> Poll<io::Result<usize>>", before="impl<S: Transport> PollRead for TlsStream<S>")
    glue(read_poll, "{ let (result, deferred) = steps::read(&mut (&mut *self, state, cx), dst); "
         "if let Some(error) = deferred { self.deferred = Some(error); } result }",
         ("self.deferred = Some(error);", "drop(error);"), "discard a deferred read error after progress")
    window = "crates/ritsu-tls/src/wire.rs"
    glue(body(window, "fn read(&mut self, bytes: &mut [u8]) -> Poll<io::Result<usize>>"),
         "{ poll_read_some(self.0, self.1, self.2, bytes) }",
         ("self.2, bytes", "self.2, &mut []"), "poll a different receive window")
    wire = (TLS / "src/wire.rs").read_text()
    bound(wire, "self.window.fill_window(read_some(&mut self.io, &mut self.input))")
    bound(wire, "self.window.poll_fill(&mut (&mut self.io, state, cx), &mut self.input)")
    bound(wire, "{ self.window.input(&self.input) }")
    bound(wire, "self.window.consume(count);")
    text = (TLS / "src/stream.rs").read_text()
    bound(text, "let mut fill = pin!(receiver.fill()); poll_fn(|cx| shared.poll_input(cx, |cx| fill.as_mut().poll(cx))).await?; } Ok(self.feed())")
    bound(text, "if let Some(result) = take(&mut self.shared.session.lock().unwrap()) { return result; } "
          "if let Some(error) = self.deferred.take() { return Err(error); } self.process().await?;")
    take = body("stream.rs", "fn take(&mut self, dst: &mut [u8]) -> Option<io::Result<usize>>")
    take = replace(take, "e.kind() == io::ErrorKind::WouldBlock", "matches!(e.kind(), io::ErrorKind::WouldBlock)")
    packet = body("stream.rs", "fn process(&mut self) -> Option<rustls::Error>")
    packet = replace(replace(packet, "self.0.process_new_packets()", "conn.process_new_packets()"), "self.1 =", "*held =")
    ingest = body("stream.rs", "fn ingest(&mut self, mut bytes: &[u8]) -> Result<usize, rustls::Error>")
    glue(ingest, "self.0.read_tls(&mut bytes).map_err(|_| oversized())",
         ("&mut bytes", "&mut &[][..]"), "ingest a different ciphertext slice")
    verify("read", {"TAKE": take, "PACKET": packet}, [
        ("turn a non-WouldBlock error into absent plaintext", "matches!(e.kind(), io::ErrorKind::WouldBlock)", "true"),
        ("turn authenticated EOF into absent plaintext", "result => Some(result)", "Ok(0) => None, result => Some(result)"),
        ("suppress the current session's processing error", "Err(error) => return Some(error)", "Err(_) => return None"),
        ("count plaintext from an earlier poll", "*held = state.plaintext_bytes_to_read()", "*held = *held"),
    ])


def meter():
    checkpoint = body("stream/poll.rs", "fn checkpoint_and_push(&mut self) -> bool")
    glue(checkpoint, "if self.0.meter.rest() { self.2.waker().wake_by_ref(); return false; }",
         ("self.2.waker().wake_by_ref();", ""), "drop the self-wake when a record turn ends")
    stream = (TLS / "src/stream.rs").read_text()
    bound(stream, "if self.meter.rest() { ritsu::coop::yield_now().await; } ritsu::coop::checkpoint().await;")
    path = "stream/meter.rs"
    text = (TLS / "src" / path).read_text()
    parts = {name: text.split(f"const {name}: usize = ")[1].split(";", 1)[0]
             for name in ("TURN", "ALLOWED", "RECORD", "EARN")}
    for name, signature in (
        ("DATA", "fn data(&mut self, count: usize)"),
        ("QUIET", "fn quiet(&mut self, size: usize) -> bool"),
        ("TIRED", "fn is_tired(&self) -> bool"),
        ("REST", "fn rest(&mut self) -> bool"),
    ):
        parts[name] = body(path, signature)
    bound(text, "struct Meter { header: [u8; 5], seen: usize, left: usize, size: usize, work: usize, spent: usize, }")
    bound(body(path, "fn body(header: &[u8; 5]) -> usize"), "{ usize::from(u16::from_be_bytes([header[3], header[4]])) }")
    advance = body(path, "fn advance(&mut self, mut input: &[u8]) -> Option<usize>")
    bound(advance, "self.left = body(&self.header); self.size = self.header.len() + self.left; } "
          "self.left -= input.len(); if self.left > 0 { return None; } self.seen = 0;")
    parts["COMPLETE"] = advance[advance.index("self.seen = 0;"):].rpartition("}")[0]
    feed = body("stream.rs", "fn feed(&mut self, meter: &mut meter::Meter, input: &[u8]) -> (usize, bool)")
    bound(feed, "let mut conn = Reading(&mut self.conn, held); let (count, failed) = "
          "session_steps::feed(&mut conn, &mut self.failure, record); let gained = conn.1 - held; "
          "held = conn.1; used += count; if failed { return (used, true); }")
    glue(feed, "if let Some(size) = meter.advance(&record[..count]) { if gained > 0 {",
         ("meter.advance(&record[..count])", "meter.advance(record)"), "charge bytes outside the consumed record prefix")
    bound(feed, "if used == input.len() || meter.is_tired() || (held > 0 && used.max(held) >= BATCH) { return (used, false); }")
    charged = group(feed, "if let Some(size) = meter.advance(&record[..count]) {")
    fail = "self.failure = Some(rustls::Error::General(\"too little data\".into()));\n                    return (used, true);"
    parts["CHARGE"] = replace(charged, fail, "return false;")
    verify("meter", parts, [
        ("do not end turns after completed records", "self.work += RECORD;", "self.work += 0;"),
        ("do not give allowance back for data", "self.spent.saturating_sub(count)", "self.spent"),
        ("approve a debit beyond the quiet allowance", "self.spent <= EARN * ALLOWED", "true"),
        ("charge a data-bearing record as quiet", "if gained > 0 {", "if false {"),
    ])


def send():
    transfer = "crates/ritsu/src/io/transfer.rs"
    write = body(transfer, "fn write_all<W: AsyncWrite + ?Sized>(&mut self, sink: &mut W) -> io::Result<()>")
    suffix = "&self.bytes[self.position..]"
    glue(write, "while self.position < self.bytes.len() { crate::coop::checkpoint().await; "
         f"match sink.write({suffix}).await {{ Err(e) if e.kind() == io::ErrorKind::Interrupted => continue, "
         "result => self.record(self.bytes.len(), result?, io::ErrorKind::WriteZero)?, } } Ok(())",
         (suffix, "&self.bytes[..]"), "retry an already reported ciphertext prefix")
    commit = body(transfer, "fn record(&mut self, len: usize, count: usize, zero: io::ErrorKind) -> io::Result<()>")
    commit = replace(replace(commit, "Err(zero.into())", "Err(zero)"),
                     "Err(io::ErrorKind::InvalidData.into())", "Err(io::ErrorKind::InvalidData)")
    stream = "stream.rs"
    bound(body(stream, "fn poll_idle(&mut self) -> bool"), "{ self.sender.poll_idle(self.cx, self.side).is_ready() }")
    bound(body(stream, "fn failed(&self) -> bool"), "{ self.sender.failed() }")
    bound(body(stream, "fn start(&mut self)"), "{ self.sender.start(Task::Records); }")
    collect = body(stream, "fn collect(&mut self, guard: Option<Self::Guard>) -> bool")
    selection = "let mut session = guard.unwrap_or_else(|| self.shared.session.lock().unwrap());"
    glue(collect, selection + " output::drain(&mut session.conn, &mut self.sender.buffer); drop(session); "
         "if self.sender.is_closed() { self.sender.buffer.clear(); } !self.sender.buffer.is_empty()",
         ("&mut self.sender.buffer", "&mut Vec::new()"), "drain records to a different batch")
    select = selection.split(" = ")[1].removesuffix(";")
    # Desugar Option's lazy choice; the adapter Guard stands for the held session, not a copied lock.
    guard = replace(select, "guard.unwrap_or_else(|| self.shared.session.lock().unwrap())",
                    "match admission { Some(g) => g, None => fallback }")
    glue(body(stream, "fn accept(&mut self, parts: &[io::IoSlice<'_>]) -> (io::Result<usize>, Self::Guard)"),
         "let mut session = self.shared.session.lock().unwrap(); (session.conn.writer().write_vectored(parts), session)",
         ("write_vectored(parts)", "write_vectored(&[])"), "accept a different write prefix")
    queue = body(stream, "fn append(&mut self, buffer: &mut Vec<u8>)")
    glue(queue, "{ let _ = self.write_tls(buffer); }", ("write_tls(buffer)", "write_tls(&mut Vec::new())"),
         "send queued records into unrelated storage")
    bound(body(stream, "fn wants_write(&self) -> bool"), "{ rustls::CommonState::wants_write(self) }")
    wire = "wire.rs"
    glue(body(wire, "fn start(&mut self, task: Task)"),
         "let buffer = std::mem::take(&mut self.buffer); self.slot = Slot::Busy(Box::pin(unconstrained(perform(io, buffer, task))));",
         ("perform(io, buffer, task)", "perform(io, Vec::new(), task)"), "start a send with a replacement batch")
    glue(body(wire, "fn perform<W: AsyncWrite>(mut io: W, buffer: Vec<u8>, task: Task) -> Done<W, io::Error>"),
         "Task::Records => Transfer::new(&buffer[..]).write_all(&mut io).await,",
         ("&buffer[..]", "&buffer[..0]"), "transfer only part of the batch")
    text = (TLS / "src/stream.rs").read_text()
    glue(text, "let flight = steps::flight(shared, |shared| { let session = shared.session.lock().unwrap(); "
         "let handshaking = session.conn.is_handshaking(); let server = matches!(session.conn, Connection::Server(_)); "
         "let version = session.conn.protocol_version(); let tickets = server && version == Some(ProtocolVersion::TLSv1_3); "
         "(handshaking, tickets, session.failure.is_some()) });", ("version == Some(ProtocolVersion::TLSv1_3)", "true"),
         "select the ticket path for a different version")
    glue(text, "let sent = next.shared().flush().await; next.shared().failure()?; match steps::resume(next, sent) {",
         ("next.shared().failure()?;", ""), "publish a flight without the post-flush fault check")
    verify("send", {"SUFFIX": suffix, "COMMIT": commit, "GUARD": guard}, [
        ("start a retry at the beginning of the batch", suffix, "self.bytes"),
        ("leave the cursor unchanged after success", "commit_count(&mut self.position, len, count)", "true"),
        ("replace the admission guard at collection", guard, "fallback"),
    ])


def turn():
    stream = "stream.rs"
    gate = body(stream, "fn lock(&mut self) -> &mut SendSlot<W>")
    glue(gate, "{ self.guard = Some(self.mutex.lock().unwrap()); self.guard.as_deref_mut().unwrap() }",
         ("self.mutex.lock()", "self.other.lock()"), "borrow the sender from a different lock")
    bound(body(stream, "fn unlock(&mut self)"), "{ self.guard = None; }")
    bound(body(stream, "fn duplicate(&mut self, w: &Waker) -> Waker"), "{ w.clone() }")
    bound(body(stream, "fn retire(&mut self, w: Waker)"), "{ drop(w); }")
    bound(body(stream, "fn wake(&mut self, w: Waker)"), "{ w.wake(); }")
    bound(body(stream, "fn listeners(&self) -> Arc<Wakers>"), "{ self.wakers.clone() }")
    bound(body(stream, "fn idle(&self) -> bool"), "{ self.is_idle() }")
    bound(body(stream, "fn broadcast(&mut self, n: Arc<Wakers>)"), "{ n.wake_all(); }")
    sending = body(stream, "fn sending(&self, cx: &Context<'_>) -> Poll<Sending<'_, W>>")
    glue(sending, "match send_slot::acquire(&mut Gate::new(&self.sender), cx.waker()) { "
         "Some(sender) => Poll::Ready(Sending { slot: &self.sender, sender: Some(sender), }), None => Poll::Pending, }",
         ("slot: &self.sender", "slot: &self.other"), "return the sender into another lock")
    text = (TLS / "src/stream.rs").read_text()
    bound(text, "send_slot::release(&mut Gate::new(self.slot), &mut self.sender);")
    wakers = "stream/wakers.rs"
    glue(body(wakers, "fn finish(&self, side: Side)"),
         "{ let sides = fanout::detach(&mut self.sides.lock().unwrap()); fanout::deliver(sides, Some(side), &mut Callback); }",
         ("Some(side)", "None"), "wake the running half on completion")
    bound(body(wakers, "fn wake_all(&self)"),
          "{ let sides = fanout::detach(&mut self.sides.lock().unwrap()); fanout::deliver(sides, None, &mut Callback); }")
    bound(body(wakers, "fn send(&mut self, w: Waker)"), "{ w.wake(); }")
    bound(body(wakers, "fn wake_by_ref(wakers: &Arc<Self>)"),
          "{ wakers.woken.store(true, Ordering::Release); wakers.wake_all(); }")
    wire = "wire.rs"
    glue(body(wire, "fn progress(&mut self, context: &mut Context<'_>) -> Poll<Done<W, io::Error>>"),
         "{ self.as_mut().poll(context) }", ("self.as_mut()", "next.as_mut()"), "poll a different retained operation")
    idle = body(wire, "fn poll_idle(&mut self, cx: &mut Context<'_>, side: Side) -> Poll<()>")
    bound(idle, "self.wakers.register(side, cx.waker()); let waker = futures_task::waker_ref(&self.wakers); "
          "let poll = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { "
          "transfer_slot::advance(&mut self.slot, &mut Context::from_waker(&waker)) })); "
          "let (mut buffer, result) = match poll { Ok(result) => ready!(result),")
    finish = "buffer.clear();\n            self.buffer = buffer;\n            fault::record(&mut self.fault, result);\n            self.wakers.finish(side);"
    bound(idle, finish + " } Poll::Ready(())")
    finish = replace(finish, "self.wakers.finish(side)", "self.wakers.finish(&self.fault)")
    loan = "stream/loan.rs"
    poll = body(loan, "fn poll(&self, cx: &mut Context<'_>) -> Poll<S>")
    tail = "let (result, old, notify) =\n            turn::poll_turn(stream, next, waiting, holder, self.side, &mut waker);"
    destructure = "let Home { stream, next, waiting, holder, .. } = &mut *home;"
    bound(poll, "let mut home = self.home.lock().unwrap(); " + destructure + " " + tail
          + " drop(home); drop(old); wake(notify); result")
    text = (TLS / "src" / loan).read_text()
    glue(text, "let (prior, old, notify) = turn::return_loan(stream, &mut self.stream, next, waiting, holder, self.side); "
         "drop(home); drop(prior); drop(old); wake(notify);",
         ("drop(home);\n        drop(prior);", "drop(prior);\n        drop(home);"), "dispose of the previous stream inside the turn lock")
    bound(text, "let (old, notify) = turn::leave_turn(next, waiting, self.side); drop(home); drop(old); wake(notify);")
    bound(text, "let paused = turn::finish_read(reads, paused); drop(home); wake(paused);")
    bound(text, "turn::await_peer(waiting, holder, side, waker); drop(home); drop(old);")
    bound(text, "turn::await_read(home.reads, seen, &mut home.paused, waker); drop(home); drop(old);")
    text = (TLS / "src/transport.rs").read_text()
    bound(text, "const READ: usize = 0; const WRITE: usize = 1;")
    glue(text, "let half = |side| UnsplitHalf { home: home.clone(), side, vectored, }; (half(READ), half(WRITE))",
         ("half(WRITE)", "half(READ)"), "construct both halves on the read side")
    bound(text, "let (home, side) = (&*self.home, self.side);")
    bound(text, "let turn = Turn { home, side }; poll_fn(|cx| turn.poll(cx)).await")
    bound(text, "let mut loan = Loan { home, side, stream: Some(stream), };")
    bound(text, "if let Some(result) = race(attempt, interruption).await { drop(loan); if side == READ { read_done(home); } return result; }")
    glue(text, "let seen = home.lock().unwrap().reads; drop(loan); if side == WRITE { "
         "race(sleep(pause), next_read(home, seen)).await; pause = LONGEST_PAUSE.min(2 * pause); }",
         ("next_read(home, seen)", "next_read(home, 0)"), "resume a yielded write against the wrong read epoch")
    verify("turn", {"POLL": destructure + replace(tail, "self.side", "side"), "FINISH": finish}, [
        ("take the opposite half's turn", "waiting, holder, side, &mut waker", "waiting, holder, 1 - side, &mut waker"),
        ("report the send as successful before exposing the idle writer", "fault::record(&mut self.fault, result);",
         "fault::record(&mut self.fault, Ok(()));"),
        ("notify before installing the completed operation's failure", finish,
         "buffer.clear(); self.buffer = buffer; self.wakers.finish(&self.fault); fault::record(&mut self.fault, result);"),
    ])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    cuts = {"read": read, "send": send, "turn": turn, "meter": meter}
    parser.add_argument("cuts", type=lambda value: cuts[value], nargs="*")
    for cut in parser.parse_args().cuts or cuts.values():
        cut()
