#!/usr/bin/env python3
"""Check the WebSocket session decisions of production; foreign effects are models.

The proofs of the frame queue, the chunk, shutdown, the waits and the decoder
take their inputs from the session. This puts the session's own bodies over
those modules, and pins what a template cannot hold.
"""
import runpy

from wrong_rules import ROOT

links = runpy.run_path(str(ROOT / "scripts/http-links.py"))
body, cut, flat, group, replace, verify = (links[k] for k in ("body", "cut", "flat", "group", "replace", "verify"))
WS = ROOT / "crates/ritsu-ws"


def session(signature, *changes, path="session.rs", after=""):
    text = body(f"crates/ritsu-ws/src/{path}", signature, after)
    for old, new in changes:
        text = replace(text, old, new)
    return text


def outbound():
    keys = "|k: ErrorKind| -> (e: IoError) ensures e == k { k }"
    parts = {
        "STOPPED": session("fn stopped(&self) -> bool", after="pub(crate) struct Outbound"),
        "HAS_ROOM": session("fn has_room(&self) -> Result<bool, Error>",
                            ('return Err(io::Error::other("WebSocket message count exhausted").into());',
                             "return Err(Error::Closed);")),
        "RESERVE": session("fn reserve_keys(&mut self, count: usize) -> io::Result<()>"),
        "QUEUE": session("fn queue(&mut self, payload: Payload<'_>) -> Result<(), Error>"),
        "LOAD": session("fn load(&mut self, chunk: &mut Chunk) -> Result<bool, Error>",
                        ("self.halt(Stop::Io(error.kind())); return Err(error.into());",
                         "self.halt(Stop::Io(INVALID_DATA)); return Err(error);"),
                        ("bytes.capacity() > self.write_buffer.saturating_mul(2)", "large(&bytes, self.write_buffer)")),
        "SENT": session("fn sent( &mut self, chunk: &mut Chunk, result: Option<io::Result<Sent>>, ) -> Result<(), Error>",
                        ("self.halt(Stop::Io(error.kind())); return Err(error.into());",
                         "self.halt(Stop::Io(error)); return Err(Error::Io(error));"),
                        ("Stop::Io(io::ErrorKind::WriteZero)", "Stop::Io(WRITE_ZERO)"),
                        ("Stop::Io(io::ErrorKind::InvalidData)", "Stop::Io(INVALID_DATA)")),
        "HALT": session("fn halt(&mut self, stop: Stop)", after="pub(crate) struct Outbound"),
        "END": session("fn end(&mut self, outcome: Outcome)", ("Instant::now()", "clock()"),
                       after="pub(crate) struct Outbound"),
        "ARM": session("fn arm_close(&mut self)", ("Instant::now", "clock")),
        "START_CLOSE": session("fn start_close(&mut self, frame: Option<CloseFrame>)",
                               after="pub(crate) struct Outbound"),
        "APPLY": session("fn apply(&mut self, event: Event) -> Option<Message>"),
        "STEP": session("fn step(&mut self, out: &mut Outbound) -> Step", ("Duration::ZERO", "0"),
                        ("match event.and_then(|event| out.apply(event)) {",
                         "match (match event { Some(event) => out.apply(event, Ghost(chunk)), None => None }) {")),
        "RECEIVED": session("fn received(&mut self, result: io::Result<usize>)",
                            ("self.keepalive.received = Instant::now()", "self.received = clock()"),
                            ("Outcome::Io(io::ErrorKind::InvalidData)", "Outcome::Io(INVALID_DATA)"),
                            ("Outcome::Io(error.kind())", "Outcome::Io(error)")),
    }
    verify("outbound", parts, [
        ("accept a message past a close", "self.has_room()?; let bytes", "let bytes"),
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
    ], crate=WS)


def pins():
    def source(path):
        return flat((WS / "src" / path).read_text())

    session_rs, connection_rs, split_rs = source("session.rs"), source("connection.rs"), source("split.rs")
    for text, expected, wrong, label in [
        # Cancellation: every completion is recorded before the next suspension.
        (connection_rs, "let result = self.chunk.send(&mut self.stream, limit).await; "
         "self.out.sent(&mut self.chunk, result)", ("self.out.sent(", "ritsu::coop::checkpoint().await; self.out.sent("),
         "the undivided socket records a completion before it can suspend"),
        (split_rs, "let result = port.chunk.send(&mut port.writer, limit).await; "
         "self.with(|out| out.sent(&mut port.chunk, result))?;",
         ("self.with(", "ritsu::coop::checkpoint().await; self.with("),
         "the split socket records a completion before it can suspend"),
        (session_rs, "let result = match self.remaining() { [] => unconstrained(writer.flush()).await.map(|()| "
         "Sent::Flushed), rest => unconstrained(writer.write(rest)).await.map(Sent::Bytes), };",
         ("writer.write(rest)", "writer.write(&self.bytes)"),
         "a write offers the unsent suffix and a flush is reported only when none is left"),
        (session_rs, "self.bytes.clear(); self.start = 0; append_some(reader, &mut self.bytes, self.limit).await",
         ("self.bytes.clear();", "self.bytes.truncate(1);"), "a dropped read leaves no consumed offset behind"),
        (session_rs, "*self.0 = waits::charge(*self.0, self.1.elapsed());", ("*self.0,", "Duration::ZERO,"),
         "a dropped wait is charged to the message"),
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
