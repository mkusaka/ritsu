#!/usr/bin/env python3
"""Check the WebSocket session decisions of production; foreign effects are models.

The proofs of the frame queue, the chunk, shutdown, the waits and the decoder
take their inputs from the session. This puts the session's own bodies over
those modules, and pins what a template cannot hold.
"""
import runpy

from wrong_rules import REFUSED, ROOT

links = runpy.run_path(str(ROOT / "scripts/http-links.py"))
body, cut, flat, group, replace, verify = (links[k] for k in ("body", "cut", "flat", "group", "replace", "verify"))
WS = ROOT / "crates/ritsu-ws"


def session(signature, *changes, path="session.rs", after=""):
    text = body(f"crates/ritsu-ws/src/{path}", signature, after)
    for change in changes:
        text = replace(text, *change)
    return text


# The derived equality of Role has no contract; a pattern states the same test.
CLIENT = ("self.role == Role::Client", "matches!(self.role, Role::Client)")


def outbound():
    keys = "|k: ErrorKind| -> (e: IoError) ensures e == k { k }"
    step = session("fn step<W: AsyncWrite>(rest: &[u8], writer: &mut W) -> io::Result<Sent>")
    step = group(step, "match rest {")
    step = replace(step, '[] => unconstrained(writer.flush()).await.map(|()| Sent::Flushed),',
                   '[] => writer.flush(),')
    step = replace(step, 'rest => unconstrained(writer.write(rest)).await.map(Sent::Bytes),',
                   'rest => writer.write(rest),')
    commit = session("fn step(&mut self) -> impl Future<Output = Result<(), Error>> + Send + '_", path="connection.rs")
    commit = group(commit, "move |chunk, result| {")
    parts = {
        "POLL_IO": step,
        "COMMIT": commit,
        "STOPPED": session("fn stopped(&self) -> bool", after="pub(crate) struct Outbound"),
        "HAS_ROOM": session("fn has_room(&self) -> Result<bool, Error>",
                            ('return Err(io::Error::other("WebSocket message count exhausted").into());',
                             "return Err(Error::Closed);")),
        "QUEUE": session("fn queue(&mut self, payload: Payload<'_>) -> Result<(), Error>",
                         ("self.queue_checked(payload)", "self.queue_checked(payload, Ghost(chunk))")),
        "QUEUE_CHECKED": session("fn queue_checked(&mut self, payload: Payload<'_>) -> Result<(), Error>",
                                 CLIENT),
        "LOAD_OWED": session("fn load_owed(&mut self, chunk: &mut Chunk, start: u64) -> Result<bool, Error>"),
        "LOAD": session("fn load(&mut self, chunk: &mut Chunk) -> Result<bool, Error>",
                        ("self.halt(Stop::Io(error.kind())); return Err(error.into());",
                         "self.halt(Stop::Io(INVALID_DATA)); return Err(error);"),
                        ("bytes.capacity() > self.write_buffer.saturating_mul(2)", "large(&bytes, self.write_buffer)"),
                        CLIENT),
        "SENT": session("fn sent( &mut self, chunk: &mut Chunk, result: Option<io::Result<Sent>>, ) -> Result<(), Error>",
                        ("self.halt(Stop::Io(error.kind())); return Err(error.into());",
                         "self.halt(Stop::Io(error)); return Err(Error::Io(error));"),
                        ("Stop::Io(io::ErrorKind::WriteZero)", "Stop::Io(WRITE_ZERO)"),
                        ("Stop::Io(io::ErrorKind::InvalidData)", "Stop::Io(INVALID_DATA)")),
        "HALT": session("fn halt(&mut self, stop: Stop)", after="pub(crate) struct Outbound"),
        "END": session("fn end(&mut self, outcome: Outcome)", ("time::now()", "clock()"),
                       after="pub(crate) struct Outbound"),
        "ARM": session("fn arm_close(&mut self)", ("time::now", "clock")),
        "START_CLOSE": session("fn start_close(&mut self, frame: Option<CloseFrame>)",
                               after="pub(crate) struct Outbound"),
        "APPLY": session("fn apply_control(&mut self, event: Event)"),
        "FIRST_FLUSH": session("fn first_flush(&mut self, chunk: &mut Chunk, done: bool) -> bool"),
        "STEP": session("fn step(&mut self, out: &mut Outbound) -> Step", ("self.keepalive.received", "self.received", 2),
                        ("time::now()", "clock()"),
                        ("self.decoder.gathered()", "allocated(self.decoder.gathered())", 2),
                        ("Payload::from(message).as_bytes().len()", "message_len(message)"),
                        ("out.apply_control(event)", "out.apply_control(event, Ghost(chunk))"),
                        ("&mut bytes[..end]", "prefix(bytes, end)")),
        "CHECKPOINT": session("fn checkpoint(&mut self)",
                              ("ritsu::coop::yield_now().await", "task.yield_now()"),
                              ("ritsu::coop::checkpoint().await", "task.checkpoint()")),
        "YIELD": replace(flat(group(body("crates/ritsu/src/coop.rs", "fn yield_now()"), "poll_fn(|cx| {")),
                         '#[cfg(feature = "diagnostics")] '
                         "crate::diagnostics::count_poll_event(&crate::diagnostics::EXPLICIT_YIELDS); "
                         "cx.waker().wake_by_ref();", "cx.wake();").replace("std::mem::take(&mut first)", "take(first)"),
        "RECEIVED": session("fn received(&mut self, result: io::Result<usize>, timed: bool)",
                            ("self.keepalive.received = time::now()", "self.received = clock()"),
                            ("Outcome::Io(io::ErrorKind::InvalidData)", "Outcome::Io(INVALID_DATA)"),
                            ("Outcome::Io(error.kind())", "Outcome::Io(error)")),
    }
    verify("outbound", parts, [
        ("flush instead of resuming the exact suffix", "rest => writer.write(rest),", "_ => writer.flush(),"),
        ("replay a previously written prefix", "rest => writer.write(rest),", "_ => writer.write(&self.bytes),"),
        ("drop a completed write before committing its count", "out.sent(chunk, result)", "Ok(())"),
        ("accept a message past a close", "self.has_room()?; self.queue_checked", "self.queue_checked"),
        ("reserve no masking key for a client", "outgoing::needed(bytes.len(), self.fragment_size)", "0"),
        ("draw masking keys on a server", "if matches!(self.role, Role::Client) { self.keys .reserve(",
         "if true { self.keys .reserve("),
        ("report a pending flush as delivered", "chunk.first_flush( done,", "chunk.first_flush( true,"),
        ("ask for chunks without end", "self.flushes.wrapping_sub(start) >= 2", "false"),
        ("leave a polled flush uncounted", "if done { self.flushes = self.flushes.wrapping_add(1); }", ""),
        ("leave a timed flush uncounted",
         "self.flushes = self.flushes.wrapping_add(1); return Ok(());", "return Ok(());"),
        ("flush for as long as something is queued", "if !out.load_owed(chunk, start)? {",
         "if !out.load(chunk)? {"),
        ("pump without recording what the stream took", "out.sent(chunk, taken)?;", ""),
        ("start the time of a message anew with each fragment", "} else if self.begun.is_none() {", "} else {"),
        ("pump while the receiver queues answers", "out.sent(chunk, taken)?;",
         "out.sent(chunk, taken)?; out.apply_control(heard(), Ghost(*chunk));"),
        ("offer two turns of input at once", "bytes.len().min(*start + TURN)", "bytes.len().min(*start + 2 * TURN)"),
        ("charge no headers to the turn", "self.work += given.saturating_sub(payload + (end - *start));", ""),
        ("keep the turn after its bound", "if self.work >= TURN {", "if false {"),
        ("yield without starting a new turn", "self.work = 0;", ""),
        ("start a new turn without yielding", "task.yield_now()", "()"),
        ("skip the budget before a step", "task.checkpoint()", "()"),
        ("yield without waking the task", "cx.wake();", ""),
        ("yield on every poll", "take(first)", "*first"),
        ("stay in the open phase after a decode error", "out.frames.reject(&mut out.shutdown, error)", "false"),
        ("count a message that was not queued",
         "self.frames .append(&mut self.keys.0, bytes, self.fragment_size, opcode);", ""),
        ("load over an unsent suffix", "outgoing::Next::Resume => return Ok(true),", "outgoing::Next::Resume => {}"),
        ("reserve keys for the pongs alone", "self.frames.pongs.len() + 2", "self.frames.pongs.len() + 1"),
        ("report undelivered messages as delivered", "self.delivered == self.accepted", "true"),
        ("forget the length that is in flight", "self.in_flight = self .frames", "let _n = self .frames"),
        ("keep the bytes that the stream took in flight", "self.in_flight -= count.min(self.in_flight);", ""),
        ("keep writing after a failed write", "self.halt(stop); self.usable()", "self.usable()"),
        ("keep frames after a stop", "self.frames.discard_frames();", ""),
        ("start a close without its limit", "if self.frames.start(frame, self.stopped()) { self.arm_close(); }",
         "if self.frames.start(frame, self.stopped()) { }"),
        ("answer a close without its limit", "if started { self.arm_close(); }", ""),
        ("restart the message limit inside a message", "if self.decoder.is_idle() {", "if true {"),
        ("accept a count that was not appended", "count != self.input.bytes.len()", "false"),
    ], crate=WS, refused=(*REFUSED, "decreases not satisfied"))


def pins():
    def source(path):
        return flat((WS / "src" / path).read_text())

    session_rs, connection_rs, split_rs = source("session.rs"), source("connection.rs"), source("split.rs")
    for text, expected, wrong, label in [
        # Cancellation: every completion is recorded before the next suspension.
        (connection_rs, "self.chunk .send(&mut self.stream, out.send_timeout, move |chunk, result| { "
         "out.sent(chunk, result) })",
         ("move |chunk, result| { out.sent(chunk, result) }", "|_, result| result"),
         "a step of the undivided socket records its completion inside the wait"),
        (session_rs, "Some(Self::step(rest, writer).await) }; finish(self, result)",
         ("finish(self, result)", "ritsu::coop::checkpoint().await; finish(self, result)"),
         "a send hands over its completion without another suspension"),
        (connection_rs, "let result = self .chunk .send(&mut self.stream, limit, |_, result| result) .await; "
         "self.out.sent(&mut self.chunk, result)?;",
         ("self.out.sent(", "ritsu::coop::checkpoint().await; self.out.sent("),
         "the undivided pump records a completion before it can suspend"),
        (split_rs, "let result = port .chunk .send(&mut port.writer, limit, |_, result| result) .await; "
         "self.with(|out| out.sent(&mut port.chunk, result))?;",
         ("self.with(", "ritsu::coop::checkpoint().await; self.with("),
         "the split socket records a completion before it can suspend"),
        # Both flush loops stop asking for chunks after two.
        (connection_rs, "let start = self.link.out.flushes; while self.link.load_owed(start)? {",
         ("load_owed(start)?", "load()?"), "the undivided flush is bounded"),
        (connection_rs, "if !self.link.load_owed(start)? {", ("load_owed(start)?", "load()?"),
         "the input turn of a flush is bounded"),
        (connection_rs, "while self.load()? { let limit = self.out.send_timeout;",
         ("self.load()?", "true"), "the undivided pump runs while there is something to load"),
        (connection_rs, "fn load_owed(&mut self, start: u64) -> Result<bool, Error> { "
         "self.out.load_owed(&mut self.chunk, start) }", ("load_owed(&mut self.chunk, start)", "load(&mut self.chunk)"),
         "the undivided flush asks the bounded load"),
        (split_rs, "while self.with(|out| out.load_owed(&mut port.chunk, start))? {",
         ("load_owed(&mut port.chunk, start)", "load(&mut port.chunk)"), "the split flush is bounded"),
        # The one poll of a flush: only over a written chunk, and its error is recorded.
        (connection_rs, "if !self.link.chunk.flush_pending() { let step = self.link.first_write().await;",
         ("!self.link.chunk.flush_pending()", "false"), "a fresh write keeps its operation through the wait"),
        (connection_rs, "if poll_fn(|cx| Poll::Ready(self.link.poll_flush(cx))).await? { "
         "if !self.link.out.pending() { break; } continue; }",
         ("!self.link.out.pending()", "true"), "a successful flush probe can end only with no queued frames"),
        (connection_rs, "|| { chunk.send(stream, out.send_timeout, |chunk, result| { out.sent(chunk, result) }) },",
         ("out.sent(chunk, result)", "Ok(())"), "the fresh write commits before retiring the timer"),
        (session_rs, "if let Poll::Ready(output) = future.as_mut().poll(cx) { return Poll::Ready(Some(output)); } "
         "if let Some(deadline) = deadline.take() { timer = deadline().map(Timer::at); }",
         ("future.as_mut().poll(cx)", "Poll::Pending"), "the same operation is polled before arming its timer"),
        (session_rs, "let rest = &self.bytes[self.sent..];",
         ("self.sent..", ".."), "a write captures only the uncommitted suffix"),
        (connection_rs, "self.out.sent(&mut self.chunk, Some(Err(error)))?; false } "
         "poll => matches!(poll, Poll::Ready(Ok(()))), }; Ok(self.out.first_flush(&mut self.chunk, done))",
         ("Poll::Ready(Ok(()))", "Poll::Ready(_)"), "only a successful flush is done"),
        (connection_rs, "if self.link.out.has_room()? { self.link.out.queue_checked(payload)?;",
         ("has_room()?", "is_closing()"), "a send appends only right after it found room"),
        # Every decode step comes after a checkpoint, and only in the open phase.
        (session_rs, "loop { inbound.checkpoint().await; if let Some(message) = inbound.take()",
         ("inbound.checkpoint().await; ", ""), "a receive passes a checkpoint on every round"),
        (session_rs, "self.checkpoint().await; match self.step(out) {",
         ("self.checkpoint().await;", "ritsu::coop::checkpoint().await;"), "a blocked send passes a checkpoint on every step"),
        (session_rs, "Phase::Open => { match link.with_out(|out| inbound.step(out)) {",
         ("Phase::Open =>", "Phase::Failed(_) =>"), "a receive decodes only in the open phase"),
        (session_rs, "while self.reads_ahead() && matches!(out.shutdown.phase(), Phase::Open) {",
         ("Phase::Open", "_"), "a blocked send decodes only in the open phase"),
        (flat((ROOT / "crates/ritsu/src/coop.rs").read_text()), "let mut first = true; poll_fn(|cx| {",
         ("true", "false"), "a yield starts unpolled"),
        (session_rs, "const TURN: usize = 16 * 1024;", ("16 * 1024", "usize::MAX"), "the bound of a turn"),
        (session_rs, "let result = match rest { [] => unconstrained(writer.flush()).await.map(|()| "
         "Sent::Flushed), rest => unconstrained(writer.write(rest)).await.map(Sent::Bytes), };",
         ("writer.write(rest)", "writer.write(&self.bytes)"),
         "a write offers the unsent suffix and a flush is reported only when none is left"),
        (session_rs, "self.bytes.clear(); self.start = 0; append_some(reader, &mut self.bytes, self.limit).await",
         ("self.bytes.clear();", "self.bytes.truncate(1);"), "a dropped read leaves no consumed offset behind"),
        (session_rs, "self.begun .map_or(Duration::ZERO, |at| now.saturating_duration_since(at))",
         ("now.saturating_duration_since(at)", "Duration::ZERO"), "the time of a message runs since it began"),
        (split_rs, "restore_port(&mut self.shared.lock().port, &mut self.port); port_steps::release(&mut self.shared);",
         ("port_steps::release(&mut self.shared);", "drop(());"), "a dropped lease returns the port before it wakes anybody"),
        (split_rs, "let released = self.released.listen(); if let Some(port) = take_port(&mut self.lock().port)",
         ("self.released.listen()", "ready()"), "a wait for the port listens before it looks"),
        (split_rs, "let changed = self.changed.listen(); let (end, stopped) = limits(&self.lock().out);",
         ("self.changed.listen()", "ready()"), "a flush listens before it reads the limits"),
        # Roles decide which frames must be masked; limits bound a message.
        (session_rs, "decoder: Decoder::new(role, config.limits),", ("config.limits", "Limits::default()"),
         "the decoder gets the role and the configured limits"),
        (session_rs, "frames: Frames::new(role),", ("new(role)", "new(Role::Server)"),
         "the encoder gets the role of the connection"),
        (connection_rs, "let out = Outbound::new(role, &config); let inbound = Inbound::new(role, &config, buffered);",
         ("Inbound::new(role,", "Inbound::new(Role::Server,"), "both directions get one role"),
        (connection_rs, "let socket = WebSocket::new(stream, Role::Server, config, rest)?;",
         ("Role::Server, config, rest", "Role::Client, config, Vec::new()"), "an accepted upgrade makes a server"),
        (connection_rs, "let socket = WebSocket::new(stream, Role::Client, config, rest)?;",
         ("Role::Client, config, rest", "Role::Server, config, Vec::new()"), "a sent upgrade makes a client"),
    ]:
        cut(text, expected, wrong, label)


if __name__ == "__main__":
    outbound()
    pins()
