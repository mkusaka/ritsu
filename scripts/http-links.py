#!/usr/bin/env python3
"""Check the HTTP/1 and HTTP/2 adapter decisions of production; foreign effects are models.

A proof template receives production text with its awaits removed. A source cut
pins what a template cannot hold, such as a map lookup under a lock.
"""
import os
from pathlib import Path
import re
import subprocess
import tempfile

from rust_source import Source, blank, close
from wrong_rules import REFUSED, ROOT, refuse

HTTP = ROOT / "crates/ritsu-http"


def flat(text):
    return " ".join(re.sub(r"//[^\n]*", "", text).split())


def replace(text, old, new, count=1):
    if text.count(old) != count:
        raise ValueError(f"review the projection of {old!r}")
    return text.replace(old, new)


def body(path, signature, after=""):
    """The inside of one function, without comments and line breaks."""
    path = ROOT / path if path.startswith("crates/") else HTTP / "src" / path
    text = path.read_text()
    first = text.index(after)
    matches = [(a, b) for _, start, a, b, _ in Source(path).functions
               if start >= first and flat(text[start:a]) == signature]
    if after:
        matches = matches[:1]
    if len(matches) != 1:
        raise ValueError(f"expected one body for {path.name}: {signature}")
    a, b = matches[0]
    return flat(text[a:b])[1:-1].strip()


def group(text, head):
    """The inside of the braces that `head` opens."""
    if text.count(head) != 1 or not head.endswith("{"):
        raise ValueError(f"review the boundary at {head!r}")
    start = text.index(head) + len(head) - 1
    return text[start + 1:close(blank(text), start) - 1].strip()


def cut(text, expected, wrong, label):
    """The source has this text once, and a wrong edit of it does not."""
    if text.count(expected) != 1:
        raise ValueError(f"review the source cut: {label}: {expected}")
    old, new = wrong
    if expected.count(old) != 1 or expected.replace(old, new) in text:
        raise ValueError(f"vacuous source cut: {label}")
    print(f"Pinned: {label}", flush=True)


def verify(name, parts, controls, crate=HTTP):
    layout = (crate / "proofs/support" / f"link_{name}.rs").read_text()
    for key, part in parts.items():
        layout = replace(layout, "/* " + key + " */", part)
    with tempfile.TemporaryDirectory(dir=ROOT / ".tools") as folder:
        folder = Path(folder)
        (folder / "crates").symlink_to(ROOT / "crates", target_is_directory=True)
        proof = folder / f"link_{name}.rs"
        verus = os.getenv("VERUS", ".tools/verus-x86-linux/verus")
        proof.write_text(layout)
        subprocess.run([verus, proof, "--triggers-mode", "silent"], check=True)
        for label, before, after in controls:
            proof.write_text(replace(layout, before, after))
            result = subprocess.run([verus, proof, "--triggers-mode", "silent"], text=True, stdout=subprocess.PIPE,
                                    stderr=subprocess.STDOUT)
            if result.returncode != 1 or "verification results::" not in result.stdout or not any(
                    message in result.stdout for message in REFUSED):
                raise SystemExit(f"not refused: {label}\n{result.stdout}")
            print(f"Rejected: {label}", flush=True)


def checkout():
    exchange = body("pool.rs", "fn exchange( &self, method: &Method, sent: &Sent, ticket: Ticket, "
                    "body: Body, ) -> Result<(ClientResponse<C::Stream>, Issued), Error>")
    loop = "while let Some(mut pooled) = pool.take(origin) {"
    reuse = group(exchange, loop)
    for old, new in [
        ("let connection = &mut pooled.connection;", ""),
        ("connection.check_idle().await", "pooled.check_idle()"),
        ("prepare(body.replay(), method.is_idempotent())", "prepare(body.replay(), idempotent)"),
        ("checked.attempt(method, url.target(), &headers, body)", "pooled.attempt(checked, origin, body)"),
        ("result.await", "result"),
        ("(answered(head, pooled, lease), issued)", "answered(url, head, pooled)"),
    ]:
        reuse = replace(reuse, old, new)
    opening = exchange[exchange.index("let stream = timeout("):]
    for old, new in [
        ('timeout(config.connect_timeout, connector.connect(origin)) .await .map_err(|_| Error::Timeout(Phase::Connect))??',
         "connector.connect(origin)?"),
        ("Pooled { connection: ClientConnection::new(stream, config.connection.clone()), opened, }", "stream"),
        ("pooled .connection .send(method, url.target(), &headers, body) .await?", "pooled.send(body)?"),
        ("(answered(head, pooled, lease), issued)", "answered(url, head, pooled)"),
    ]:
        opening = replace(opening, old, new)
    drop = body("pool.rs", "fn drop(&mut self)", after="impl<S: AsyncRead + AsyncWrite> Drop for ClientResponse<S>")
    for old, new in [
        ("idle_steps::take_reusable", "take_reusable"),
        ("|p| p.connection.is_reusable()", "|p: &Pooled| -> (r: bool) ensures r == p.clean@ { p.is_reusable() }"),
        ("pooled.connection.relax()", "pooled.relax()"),
        ("self.url.origin().clone()", "self.url.origin()"),
    ]:
        drop = replace(drop, old, new)

    acquire = body("pool_open.rs", "fn acquire(&self, origin: &Origin) -> Lease")
    cut(acquire, "Lease { _origin: slots.permits.acquire().await, slots, _total: self.slots.acquire().await, }",
        ("_origin: slots.permits.acquire().await", "_origin: self.slots.acquire().await"),
        "the second pending acquire holds one origin permit and no owned total permit")
    cut(exchange, "let opened = loop { if let Some(opened) = pool.open(origin, &lease.slots) { break opened; }",
        ("&lease.slots", "&other"), "no open charge is acquired without the lease")
    cut(exchange, "let mut pooled = Pooled { connection: ClientConnection::new(stream, config.connection.clone()), opened, };",
        ("opened,", "opened: other,"), "the connector's charge moves to its stream")
    pool_types = flat((HTTP / "src/pool.rs").read_text())
    cut(pool_types, "struct Pooled<S> { connection: ClientConnection<S>, opened: Opened, }",
        ("connection: ClientConnection<S>, opened: Opened,", "opened: Opened, connection: ClientConnection<S>,"),
        "a removed stream drops before its open charge")

    # One key feeds the lease, the queue, the place and the connector.
    for expected, wrong, label in [
        ("let origin = url.origin(); let mut headers", ("url.origin()", "sent.origin()"), "the key is the URL's"),
        ("pool.acquire(origin))", ("origin", "other"), "the lease is for the key"),
        ("pool.open(origin, &lease.slots)", ("origin", "other"), "the place is for the key"),
        ("connector.connect(origin))", ("origin", "other"), "the stream is opened for the key"),
        ("head, url: url.clone(), pooled: Some(pooled),", ("url.clone()", "next.clone()"),
         "the response keeps the URL of the key"),
    ]:
        cut(exchange, expected, wrong, label)
    take = body("pool.rs", "fn take(&self, origin: &Origin) -> Option<Pooled<S>>")
    cut(take, "self.update(|idle, _| idle_steps::checkout(idle.get_mut(origin)?)) .map(|idle| idle.pooled)",
        ("idle.get_mut(origin)?", "idle.values_mut().next()?"), "checkout reads the queue of the key")
    put = body("pool.rs", "fn put(&self, origin: Origin, pooled: Pooled<S>)")
    cut(put, "let queue = idle.entry(origin).or_default(); idle_steps::insert(",
        ("entry(origin)", "entry(Default::default())"), "a return goes to the queue of the key")
    update = body("pool.rs", "fn update<T>(&self, change: impl FnOnce(&mut IdleMap<S>, &mut Vec<Idle<S>>) -> T) -> T")
    cut(update, "let mut idle = self.idle.lock().unwrap(); let now = Instant::now(); "
        "for queue in idle.values_mut() { idle_steps::expire(",
        ("idle_steps::expire(", "drop(("), "expired entries leave under the lock of every change")
    pool = flat((HTTP / "src/pool.rs").read_text().split("#[cfg(test)]")[0])
    if pool.count("idle.entry(") != 1 or "idle.insert(" in pool:
        raise ValueError("review who inserts into the idle map")
    cut(pool, "let queue = idle.entry(origin).or_default();", ("entry(origin)", "entry(other)"),
        "only a return inserts a connection")
    key = flat((HTTP / "src/origin_steps.rs").read_text())
    cut(key, "#[derive(Debug, Clone, PartialEq, Eq, Hash)] #[cfg_attr(verus_only, verus_verify)] pub struct Origin { "
        "pub(super) scheme: Scheme, pub(super) host: String, pub(super) port: u16, }",
        ("PartialEq, Eq, Hash", "Default"), "a key is equal by scheme, host and port together")
    new = body("pool.rs", "fn new(connector: C, config: ClientConfig) -> Self")
    cut(new, "Self(Arc::new(Shared { connector, config, pool, }))",
        ("pool, }", "pool: other, }"), "a pool has one connector and so one TLS setting")

    pending = body("crates/ritsu-compat/src/compat.rs", "fn on_pending_look<T>(result: Poll<T>, look: impl FnOnce() -> Poll<T>) -> Poll<T>")
    for old, new in [("result.is_pending() && ritsu::coop::looks()", "matches!(result, Poll::Pending) && looks"),
                     ("look()", "look_at(stream)")]:
        pending = replace(pending, old, new)
    look_at = body("crates/ritsu-compat/src/tokio_io.rs",
                   "fn look_at(stream: &dyn Any, cx: &mut Context<'_>, dst: &mut ReadBuf<'_>) -> Poll<io::Result<()>>")
    arms = group(look_at, "return match recv(socket, dst.initialize_unfilled(), RecvFlags::DONTWAIT) {")
    for old, new in [
        ("Ok((count, _)) => { dst.advance(count); Poll::Ready(Ok(())) }", "Recv::Count(count) => Poll::Ready,"),
        ("Err(Errno::WOULDBLOCK)", "Recv::WouldBlock"),
        ("Err(Errno::INTR) => { cx.waker().wake_by_ref();", "Recv::Interrupted => { stream.wake();"),
        ("Err(error) => Poll::Ready(Err(error.into())),", "Recv::Failed => Poll::Ready,"),
    ]:
        arms = replace(arms, old, new)
    unknown = look_at[look_at.index("if !stream.is::<DuplexStream>() {"):]
    for old, new in [("!stream.is::<DuplexStream>()", "!stream.duplex"), ("cx.waker().wake_by_ref()", "stream.wake()")]:
        unknown = replace(unknown, old, new)
    read = body("crates/ritsu-compat/src/tokio_io.rs", "fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize>",
                after="ritsu::io::AsyncRead for FromTokio<T>")
    cut(read, "on_pending_look(result, || look_at(&self.0, cx, &mut dst))",
        ("look_at(&self.0,", "look_at(&self.1,"), "FromTokio looks at its stream")

    verify("checkout", {"REUSE": reuse, "OPEN": opening, "DROP": drop, "PENDING": pending,
                        "ARMS": arms, "UNKNOWN": unknown}, [
        ("take a stale Pending of FromTokio for silence",
         "if matches!(result, Poll::Pending) && looks { look_at(stream) } else { result }", "result"),
        ("trust a pending stream that FromTokio does not know", "stream.wake(); } Poll::Pending", "} Poll::Pending"),
        ("lend an unprobed connection", "if !checked.is_idle() { continue; }", ""),
        ("check out another origin", "pool.take(origin)", "pool.take(0)"),
        ("return a connection under another origin", "self.url.origin()", "0"),
        ("return an unfinished connection", "ensures r == p.clean@ { p.is_reusable() }", "{ true }"),
        ("open a connection for another origin", "connector.connect(origin)?", "connector.connect(0)?"),
    ])


def exchange():
    client = "client.rs"
    reusable = body(client, "fn is_reusable(&self) -> bool")
    for old, new in [("self.upload.is_complete()", "self.sent"), ("self.io.is_unflushed()", "self.unflushed"),
                     ("self.body.is_done()", "self.body.done"), ("self.io.buffered().is_empty(),", "self.empty,")]:
        reusable = replace(reusable, old, new)

    transact = body(client, "fn transact( &mut self, idle: Option<steps::Idle>, purpose: Purpose, method: &Method, "
                    "target: &str, headers: &Headers, body: Body, ) -> Result<ResponseHead, Failed>")
    begin = "self.phase = advance(self.phase, Event::Begin);"
    gate, rest = transact.split("if *method == Method::Connect", 1)
    middle, tail = rest.split(begin)
    # Nothing before the request begins changes the connection.
    if "self." in middle:
        raise ValueError("review what a refused request changes")
    for old, new in [("steps::ready", "ready"),
                     ('Error::InvalidState("the connection cannot be reused").into()', "Error")]:
        gate = replace(gate, old, new)
    failed = group(tail, "Err(error) => {")
    tail = replace(tail, "{ " + failed + " }", "return Err(error),")
    for old, new in [
        ("self.upload = Upload::new(out, body);", "self.start_upload();"),
        ("let mut received = false;", ""),
        ("self.next_head(purpose, &mut received).await", "self.next_head()"),
        ("response_framing(method, &head).map_err(Error::from)?", "self.framing(&head)?"),
        ("head.wants_keep_alive() && framing != Framing::UntilClose", "head.keep && !framing.until_close"),
        ("BodyDecoder::new(framing, self.config.limits)", "self.decoder()"),
    ]:
        tail = replace(tail, old, new)
    transact = f"{gate.strip()} {begin} {tail.strip()}"

    read = body(client, "fn read(&mut self, dst: &mut [u8]) -> Result<usize, Error>")
    read = replace(read, "self.read_body(dst).await", "self.read_body()")
    read_body = body(client, "fn read_body(&mut self, dst: &mut [u8]) -> Result<usize, Error>")
    message = read_body[read_body.index(".read_message("):read_body.index("if count == 0 {")]
    cut(message, "if eof && !this.body.end_input() { return Err(Error::UnexpectedEof); } "
        "this.io.take_body(&mut this.body, dst)", ("&mut this.body", "&mut scratch"),
        "the body refill decision advances the response's retained decoder")
    reader = body(client, "fn read_message<T>( &mut self, start: Option<Instant>, limit: Duration, timeout_phase: TimeoutPhase, "
                  "mut parse: impl FnMut(&mut Self, bool) -> Result<Option<T>, Error>, ) -> Result<T, Error>")
    cut(reader, "if let Some(value) = parse(self, false)? { return Ok(value); } "
        "if self.upload.ended().is_some() && !self.io.is_unflushed() { break; } match self.receive(true).await?",
        ("return Ok(value);", "drop(value);"), "a duplex wait follows only a request for more input")
    cut(reader, "if let Some(value) = parse(self, eof)? { return Ok(value); } if eof { return Err(Error::UnexpectedEof); }",
        ("if eof {", "if false {"), "a plain refill follows only an incomplete parse without EOF")
    take = body("transport.rs", "fn take_body( &mut self, body: &mut BodyDecoder, dst: &mut [u8], ) -> Result<Option<usize>, Error>")
    cut(take, "server_input::take(body, &self.input, &mut self.start, dst)", ("&mut self.start", "&mut 0"),
        "the body uses the proved decoder and the retained byte cursor")
    read_body = replace(read_body, "self " + message, "self.read_message()?; ")
    for old, new in [('Error::InvalidState("the response body is not complete")', "Error"),
                     ("self.upload.check_end().await?", "self.check_end()?")]:
        read_body = replace(read_body, old, new)
    finish = body(client, "fn finish_request(&mut self) -> Result<(), Error>")
    for old, new in [("!self.body.is_done()", "!self.body.done"), ("!self.io.buffered().is_empty()", "!self.empty"),
                     ('Error::InvalidState("the response has not been read")', "Error"),
                     ("self.send_rest().await", "self.send_rest()")]:
        finish = replace(finish, old, new)
    check = body(client, "fn check_idle(&mut self) -> Result<steps::Checked<&mut Self>, Error>")
    for old, new in [
        ("steps::Checked { connection: self, idle: None, }", "Checked { connection: (), idle: None }"),
        ("self.io.probe().await", "self.probe()"),
        ("steps::observe( self.phase, reusable, self.io.buffered().is_empty(), read, self, )",
         "observe(self.phase, reusable, self.empty, read, ())"),
        ("let connection = checked.connection; connection.phase = advance(connection.phase, Event::Fail);",
         "self.phase = advance(self.phase, Event::Fail);"),
        ('Error::InvalidState( "the idle connection ended or cannot be checked", )', "Error"),
    ]:
        check = replace(check, old, new)

    receive = body("duplex.rs", "fn receive<S: AsyncRead + AsyncWrite>( io: &mut Transport<S>, upload: &mut Upload, "
                   "reading: &mut bool, read: bool, write_timeout: Duration, ) -> Result<Option<usize>, Error>")
    blocked = receive[receive.index("if written.is_none() {") + len("if written.is_none() {"):].strip()
    first = blocked[:blocked.index("let left =")]
    last = group(blocked, "if left.is_zero() {")
    first = replace(first, "now(|| io.fill()).await", "io.fill_now()")
    for old, new in [("now(|| io.fill()).await", "io.fill_now()"),
                     ("timeout(left, push_through(io, data)).await.ok().flatten()", "io.push_last()"),
                     ('Error::Timeout(Phase::Write)', "Error")]:
        last = replace(last, old, new)

    head = body(client, "fn next_head( &mut self, purpose: Purpose, received: &mut bool, ) -> Result<ResponseHead, Error>")
    cut(head, "let (used, head) = parser.parse(this.io.buffered())?; this.io.consume(used);",
        ("consume(used)", "consume(this.io.buffered().len())"), "only the parsed head is consumed")
    if "this.body" in head or "this.lost" in head or "this.phase" in head:
        raise ValueError("review what an interim response changes")
    all_of = body(client, "fn read_to_end(&mut self, limit: usize) -> Result<Vec<u8>, Error>")
    cut(all_of, "self.lost |= !body.is_empty(); return Err(error);",
        ("self.lost |= !body.is_empty();", "self.lost = false;"), "a failed collection retires the rest of the body")
    cut(all_of, "self.lost |= !body.is_empty(); self.phase = advance(self.phase, Event::Fail); Err(Error::BodyTooLarge)",
        ("advance(self.phase, Event::Fail)", "self.phase"), "a collection over its limit closes")
    trailers = body(client, "fn trailers(&self) -> Option<&Headers>", after="async fn send_rest")
    cut(trailers, "self.body.trailers().filter(|_| !self.lost)", ("!self.lost", "true"),
        "trailers belong to the present exchange")

    verify("exchange", {"REUSABLE": reusable, "TRANSACT": transact, "READ_BODY": read_body, "READ": read,
                        "FINISH": finish, "CHECK_IDLE": check, "FIRST_PROBE": first, "LAST": last}, [
        ("send on a connection that is not ready",
         "if !ready(self.phase, self.is_reusable(), idle) { return Err(Error); }", ""),
        ("stay reusable while the head is awaited", "self.phase = advance(self.phase, Event::Begin); self.lost = true;",
         "self.lost = true;"),
        ("read the decoder of an earlier response", "self.lost = true; self.start_upload();", "self.start_upload();"),
        ("keep the old decoder for the new response", "self.body = self.decoder();", ""),
        ("read after a lost response", "if self.lost { return Err(Error); }", ""),
        ("reuse after a failed read", read, replace(read, "self.phase = advance(self.phase, Event::Fail);", "")),
        ("send the rest before the response is read", "|| !self.body.done", ""),
        ("accept a probe that saw input", "if !checked.is_idle() {", "if false {"),
        ("drop the retry of the last look", last, replace(last, "if read { if let Some(filled) = io.fill_now() "
         "{ *reading = true; return Ok(Some(filled?)); } }", "")),
    ])


def server():
    source = "server.rs"
    prepare = body(source, "fn prepare(&mut self, head: &RequestHead)")
    for old, new in [
        ("BodyDecoder::new(head.framing, self.config.limits)", "Decoder::new(head)"),
        ("self.io.pace.restart()", "self.restart_pace()"), ("Duration::ZERO", "0"),
        ("self.version = head.version; self.head_only = head.method == Method::Head;", ""),
        ("head.wants_keep_alive()", "head.keep"),
        ('head.version == Version::Http11 && !self.body.is_done() && head.headers.contains("expect")',
         "head.expect && !self.body.done"),
    ]:
        prepare = replace(prepare, old, new)

    drain = body(source, "fn drain( &mut self, drain: wait::Drain, mut left: u64, ) -> Result<Option<wait::Head>, Error>")
    short = drain[:drain.index("let drained =")]
    loop = group(drain, "loop {")
    end = drain[drain.index("let done ="):]
    for old, new in [("self.shutdown.is_cancelled()", "self.shutdown")]:
        short = replace(short, old, new)
    for old, new in [("self.io.drain_body(&mut self.body, &mut left)?", "self.drain_body(&mut left)?"),
                     ("self.io.fill().await?", "self.fill()?"), ("Ok::<_, Error>(false)", "Ok(false)")]:
        loop = replace(loop, old, new)
    for old, new in [("wait::drained(drained.await)?", "wait::drained(drained)?"),
                     ("self.shutdown.is_cancelled()", "self.shutdown")]:
        end = replace(end, old, new)

    conclude = body(source, "fn conclude( &mut self, clean: Option<wait::Clean>, ) -> Result<Option<wait::Head>, (Stage, Error)>")
    failed = group(conclude, "if let Err(error) = self.finish(&Headers::new()).await {")
    conclude = replace(conclude, failed, "return Err(error);")
    for old, new in [
        ("Status::INTERNAL_SERVER_ERROR", "500"), ("self.refuse(status).await", "self.refuse(status)"),
        ("self.finish(&Headers::new()).await", "self.finish()"),
        ("self.io.is_broken(), self.io.is_unflushed()", "self.broken, self.unflushed"),
        ("self.answered = Some(Instant::now());", ""),
        ("self.drain(drain, left).await", "self.drain(drain, left, expired)"),
        ("Err(error @ Error::Parse(_)) => { self.lost = true; result = Err((Stage::Body, error)); }",
         "Err(error @ Error::Parse) => { self.lost = true; result = Err(error); }"),
        ("self.close(wait::linger(&self.config, Some(Duration::ZERO))) .await;", "self.close();"),
    ]:
        conclude = replace(conclude, old, new)

    body_output = body(source, "fn body_output(&mut self) -> Result<&mut Sending, Error>")
    for old, new in [
        ("self.io.is_broken()", "self.broken"),
        ('Error::InvalidState("an earlier write was interrupted")', "Error::Other"),
        ("Ok(&mut self.sending)", "Ok(self.sending)"),
    ]:
        body_output = replace(body_output, old, new)
    write = body(source, "fn write(&mut self, data: &[u8]) -> Result<(), Error>", after="fn body_output(")
    cut(write, "match self .body_output()? .debit(data.len() as u64) .map_err(Error::InvalidState)? {",
        (".body_output()?", ".sending"), "streamed output chooses its action through the poison gate")
    respond = body(source, "fn respond(&mut self, response: Response) -> Result<(), Error>", after="fn begin(")
    cut(respond, "let body = match *self.body_output()? {", ("*self.body_output()?", "self.sending"),
        "one-shot output chooses its payload through the poison gate")
    finish = body(source, "fn finish(&mut self, trailers: &Headers) -> Result<(), Error>")
    for old, new in [
        (".map_err(Error::InvalidState)", ".map_err(|_| Error::Other)"),
        ("encode_last_chunk(&mut self.io.out, trailers)?; self.io.flush(wait::write(&self.config)).await?;",
         "self.flush_terminal_chunk()?;"),
    ]:
        finish = replace(finish, old, new)

    piece = body(source, "fn read_piece(&mut self, dst: &mut [u8]) -> Result<usize, Error>")
    spent = piece[piece.index("let spent ="):piece.index("let result = if spent {")]
    spent = replace(spent, "self.waited >= self.config.body_total_timeout.min(rate)",
                    "self.waited >= (if self.config.body_total_timeout < rate { self.config.body_total_timeout } else { rate })")
    spent = replace(spent, "!self.waited.is_zero()", "self.waited != 0")
    result = piece[piece.index("let result = if spent {"):piece.index("if let Err(error) = &result {")]
    for old, new in [
        ('self.io .take_body(&mut self.body, dst) .and_then(|piece| piece.ok_or(Error::Timeout(Phase::Body)))',
         "match self.take_buffered() { Ok(Some(n)) => Ok(n), _ => Err(Error::Other) }"),
        ("let _clock = Stopwatch::start(&mut self.waited);", ""),
        ("self.io.read_body(&mut self.body, dst, limit).await", "self.read_body(limit)"),
    ]:
        result = replace(result, old, new)
    failed = piece[piece.index("if let Err(error) = &result {"):piece.rindex("result")]
    failed = replace(failed, failed[failed.index("match error {"):failed.index("self.keep_alive = false;")],
                     "self.failed(error); ")

    # The counters of a request are reset here and nowhere else.
    text = flat((HTTP / "src" / source).read_text().split("#[test]")[0])
    for name in ["self.received = ", "self.waited = "]:
        cut(text, name, (name, name.replace("self", "other")), f"one reset of {name.split()[0]}")
    run = body(source, "fn run_staged_inner<H, F, const LISTED: bool>( self, handler: &H, ) "
               "-> Result<(), (Stage, Error)> where H: Fn(Exchange<S>) -> F, F: Future<Output = Result<(), Error>>,")
    cut(run, "core.prepare(&head);", ("&head", "&previous"), "every request is prepared")
    cut(run, "let Some(next) = core.conclude(Some(clean)).await? else { return Ok(()); }; permit = next;",
        ("permit = next;", "permit = wait::first();"), "the next head needs the permit of conclude")
    transport = body("transport.rs", "fn drain_body( &mut self, body: &mut BodyDecoder, left: &mut u64, ) "
                     "-> Result<Option<bool>, Error>")
    cut(transport, "server_input::drain_buffer( body, &self.input, &mut self.start, left, )?",
        ("&mut self.start", "&mut 0"), "the drain consumes the connection's input")

    # Places and byte charges are returned by ownership. Pin who owns them.
    serve = body("serve.rs", "fn accept_loop<A: Accept, C, F>( listener: A, spawner: Spawner, config: ServeConfig, "
                 "shutdown: CancellationToken, connect: C, ) -> io::Result<ServeReport> where "
                 "C: Fn(A::Stream, SocketAddr, CancellationToken) -> F + Clone + Send + 'static, "
                 "F: Future<Output = Result<(), (Stage, Error)>> + Send + 'static,")
    cut(serve, "Err(error) => { drop(permit);", ("drop(permit)", "std::mem::forget(permit)"),
        "a failed accept returns its place")
    admit = body("serve.rs", "fn admit(&self, peer: IpAddr, permit: OwnedPermit) -> Option<Release>")
    cut(admit, "Some((addresses, limit)) => addresses.join(peer, *limit, &self.seats), "
        "None => Some(self.any.clone()), }; seat(&mut self.seats.lock().unwrap(), permit, release)",
        ("permit, release", "permit, Some(self.any.clone())"), "a refused address takes no place")
    cut(serve, "let admit = |peer: SocketAddr| admission.admit(peer.ip(), permit.take()?);",
        ("permit.take()?", "permit.as_ref()?.clone()"), "one accepted socket takes the permit of the turn")
    cut(serve, "_keep: keep, };", ("_keep: keep", "_keep: ()"), "the connection task holds the place too")
    cut(body("serve.rs", "fn give_back(seats: &Seats)"), "let permit = unseat(&mut seats.lock().unwrap()); drop(permit);",
        ("drop(permit)", "std::mem::forget(permit)"), "a closed socket returns one place")
    cut(body("serve.rs", "fn join(self: &Arc<Self>, peer: IpAddr, limit: NonZeroUsize, seats: &Seats) -> Option<Release>"),
        "count_in(count, limit.get()).then(|| release.clone())", ("limit.get()", "usize::MAX"),
        "an address is counted under the limit and the lock")
    cut(body("serve.rs", "fn leave(&self, key: IpAddr)"),
        "let mut open = self.0.lock().unwrap(); let (count, _) = open.get_mut(&key)"
        '.expect("an open socket is counted"); count_out(count);',
        ("count_out(count);", "std::hint::black_box(count);"), "a closed socket gives its count back")
    cut(body("serve.rs", "fn leave(&self, key: IpAddr)"), "if vacant(*count) {", ("*count", "0"),
        "an entry goes with its last socket")
    cut(body("pool_open.rs", "fn count_in(count: &mut usize, limit: usize) -> bool"),
        "reserve(count, limit, || None::<()>), capacity::Reservation::Fresh", ("limit,", "usize::MAX,"),
        "an address is reserved under its limit")
    cut(body("monitor.rs", "fn peer_limit_rejected(&self)"), "peer_limit_rejections.fetch_add(refusal(), Relaxed);",
        ("refusal()", "0"), "a refusal is counted once")

    # A handed-on socket keeps its place: the stream and the task share the registration,
    # and only its last owner runs the release.
    io = "crates/ritsu/src/io.rs"
    cut(flat((ROOT / io).read_text()), "let keep = Keep(stream.keep()); (TcpStream(stream), keep)",
        ("stream.keep()", "Default::default()"), "the task shares the registration of its socket")
    cut(flat((ROOT / io).read_text()), "impl Drop for Held { fn drop(&mut self) { self.0.run() } }",
        ("self.0.run()", ""), "the last owner runs the release")
    for driver in ("linux", "kqueue"):
        cut(body(f"crates/ritsu/src/io/{driver}.rs", "fn keep(&self) -> Kept"), "self.interest.clone()",
            ("self.interest.clone()", "Default::default()"), f"{driver} keeps that registration")

    capacity = "ritsu-http/src/capacity_steps.rs"
    seat_steps = "ritsu-http/src/seat_steps.rs"
    seats = "ritsu-http/proofs/seats.rs"
    refuse("crates", seat_steps, seats, [
        ("give back twice", "    seats.pop()\n", "    let _ = seats.pop();\n    seats.pop()\n"),
        ("forget the place of an admitted socket", "        seats.push(permit);\n", ""),
        ("keep the place of a refused connection", "    if release.is_some() {", "    if true {"),
        ("drop an entry with a socket left", "    count == 0\n", "    count <= 1\n"),
        ("count a refusal twice", "    1\n}", "    2\n}"),
    ], also=[capacity])
    refuse("crates", capacity, seats, [
        ("admit one over the limit", "counter.read() < limit", "counter.read() <= limit"),
    ], also=[seat_steps])
    cut(serve, "let peer = seat.peer; seat.monitor.report(Event::Failed { peer, stage, error }); } drop(seat); };",
        ("drop(seat)", "std::mem::forget(seat)"), "the connection task destroys its seat")
    cut(serve, "let connection = Box::pin(connection); match either(stop.requested(), tasks.spawn_wait(connection)).await {",
        ("tasks.spawn_wait(connection)", "tasks.spawn_wait(other)"), "the accept loop submits that connection")
    dropped = body("h2/charges.rs", "fn drop(&mut self)")
    cut(dropped, "settlement::refund( &mut Tally(&self.budget.server.0), &mut Tally(&self.budget.used), "
        "&mut Tally(&self.budget.output), &mut self.amount, );", ("&mut self.amount", "&mut other"),
        "a dropped charge refunds the counters that it charged")

    verify("server", {"PREPARE": prepare, "DRAIN_SHORT": short, "DRAIN_LOOP": loop, "DRAIN_END": end,
                      "CONCLUDE": conclude, "BODY_OUTPUT": body_output, "FINISH": finish,
                      "SPENT": spent, "RESULT": result, "FAILED": failed}, [
        ("allow body output on a poisoned transport", "if self.broken { return Err(Error::Other); }", ""),
        ("finish without checking the shared gate", "self.body_output()?.finish()", "self.sending.finish()"),
        ("keep the body charge of the last request", "self.received = 0;", ""),
        ("keep the waiting time of the last request", "self.waited = 0;", ""),
        ("keep the last request's body", "self.body = Decoder::new(head);", ""),
        ("reuse with an unread body", "self.body.remaining() == Some(0)", "true"),
        ("reuse after an unfinished drain", "let done = wait::drained(drained)?;", "let done = true;"),
        ("await another head without a drain", "self.drain(drain, left, expired)", "Ok(Some(wait::first()))"),
        ("drop a buffered end at the deadline", "match self.take_buffered() { Ok(Some(n)) => Ok(n), _ => Err(Error::Other) }",
         "Err(Error::Other)"),
        ("read again after the allowance", "let result = if spent {", "let result = if false {"),
        ("keep a connection after a failed read", "self.keep_alive = false; } ", "} "),
    ])


def h2_wire():
    source = "h2/mod.rs"
    writer = body(source, "fn write(&mut self, v: [&[u8]; 5]) -> Result<Option<usize>, ()>")
    gather = writer[writer.index("let mut parts ="):writer.index("}; match result {")]
    writer = replace(writer, gather, "self.0.poll_write_vectored(v) ")
    for old, new in [("use std::io::IoSlice;", ""), ("self.0.poll_write(self.1, self.2, v[0])", "io.poll_write(v[0])"),
                     ("self.0.poll_write_vectored(v)", "io.poll_write_vectored(v)"), ("Poll::Pending", "Polled::Pending"),
                     ("Poll::Ready(Ok(n))", "Polled::Ready(Ok(n))"), ("Poll::Ready(_)", "Polled::Ready(_)")]:
        writer = replace(writer, old, new)
    for expected, wrong, label in [
        ("let mut parts = [IoSlice::new(&[]); 5]; let mut n = 0; for bytes in v { if !bytes.is_empty() "
         "{ parts[n] = IoSlice::new(bytes); n += 1; } }", ("parts[n] =", "parts[0] ="),
         "the nonempty slices are gathered in order"),
        ("( self.0.poll_write_vectored(self.1, self.2, &parts[..n]), v.iter().map(|part| part.len()).sum(), )",
         ("&parts[..n]", "&parts[..]"), "the count is checked against what was offered"),
    ]:
        cut(gather, expected, wrong, label)
    flush_adapter = body(source, "fn flush(&mut self) -> Result<bool, ()>")
    cut(flush_adapter, "match self.0.poll_flush(self.1, self.2) { Poll::Pending => Ok(false), "
        "Poll::Ready(r) => r.map(|()| true).map_err(|_| ()), }", ("Pending => Ok(false)", "Pending => Ok(true)"),
        "a pending flush covers nothing")
    cut(flat((HTTP / "src/h2/output.rs").read_text()),
        "requires v[2]@.len() == 0 ==> v[1]@.len() == 0, v[4]@.len() == 0 ==> v[3]@.len() == 0,",
        ("v[1]@.len() == 0", "true"), "the output offers no head without its body")

    write = body(source, "fn write( &mut self, cx: &mut Context<'_>, streams: &mut Streams, ) "
                 "-> Result<Option<output::Chain<mail::Command>>, Error>")
    write = replace(write, "self.attempt(cx)", "self.attempt()")
    flush = body(source, "fn flush( &mut self, cx: &mut Context<'_>, streams: &mut Streams, more: bool, ) "
                 "-> Result<(), Error>")
    call = flush[flush.index("!output::flush("):flush.index(".map_err(|()| Error::Cancel)?")]
    cut(call, "!output::flush( &mut Writer(&mut self.io, &mut self.state, cx), self.selected, pending, "
        "&mut self.flushed, &mut self.dirty, )", ("self.selected", "self.flushed"), "a flush covers what was written")
    flush = replace(flush, call + ".map_err(|()| Error::Cancel)?",
                    "!(match self.flush_transport(pending) { Ok(v) => v, Err(_) => return Err(Error::Cancel) })")
    flush = replace(flush, "!self.controls.is_empty()", "self.controls")

    reading = body(source, "fn read_into( &mut self, cx: &mut Context<'_>, now: u64, header: &mut [u8], ) "
                   "-> Result<usize, Error>")
    first = reading.index("if self.pos == self.end {")
    for expected, wrong, label in [
        ("if self.terminal || self.controls.len() >= 128 { return Err(FULL); }", (">= 128", "> 128"),
         "a terminal connection reads nothing"),
    ]:
        cut(reading[:first], expected, wrong, label)
    reading = reading[first:]
    for old, new in [
        ("let dst = match self.incoming {", "let (from, to) = match self.incoming {"),
        ("&mut self.buf[filled..len + header.len()]", "(filled, len + header.len())"),
        ("&mut self.buf[filled..len]", "(filled, len)"),
        ("None if self.next_header => &mut self.buf[..DATA_PREFIX],", "None if self.next_header => (0, DATA_PREFIX),"),
        ("None => &mut self.buf[..],", "None => (0, self.buf.len()),"),
        ("poll_read_some(&mut self.io, &mut self.state, cx, dst)", "self.read_range(from, to)"),
        ("Poll::Ready(Ok(0) | Err(_))", "Polled::Ready(Ok(0) | Err(_))"),
        ("Poll::Ready(Ok(n))", "Polled::Ready(Ok(n))"), ("Poll::Pending", "Polled::Pending"),
        ("ledger::split_header( dst, &mut self.end, len - filled, header, )", "self.split(from, to, len - filled, header)"),
    ]:
        reading = replace(reading, old, new)

    frames = body(source, "fn next(&mut self, now: u64) -> Result<Option<Frame<'_>>, Error>")
    incoming = group(frames, "if let Some((stream, flags, len, filled)) = self.incoming {")
    for old, new in [
        ("return Ok(None);", "return None;"),
        ("return Ok(Some(Frame {", "return Some(Frame {"),
        ("payload: frame::Payload::Data(&self.buf[..len]), }));",
         "payload: vstd::slice::slice_to_vec(vstd::slice::slice_subrange(self.buf.as_slice(), 0, len)), });"),
    ]:
        incoming = replace(incoming, old, new)
    incoming = "if let Some((stream, flags, len, filled)) = self.incoming { " + incoming + " }"
    shortcut = group(frames, "if (len >= PAGE / 2 || input.len() <= DATA_PREFIX) && input.len() < len + 9 {")
    for old, new in [("self.buf.copy_within(self.pos + 9..self.end, 0);", "self.shift(self.pos + 9, self.end);"),
                     ("return Ok(None);", "")]:
        shortcut = replace(shortcut, old, new)

    fail = body(source, "fn fail(&mut self, cx: &mut Context<'_>, last: u32, e: Error)")
    for old, new, count in [("std::mem::replace(&mut self.terminal, true)", "set_flag(&mut self.terminal)", 1),
                            ("self.attempt(cx)", "self.attempt()", 2),
                            ("self.io.poll_flush(&mut self.state, cx)", "self.poll_flush()", 1)]:
        fail = replace(fail, old, new, count)
    cut(flat((HTTP / "src" / source).read_text()), "const DATA_PREFIX: usize = 9 + 16 + 9;",
        ("9 + 16 + 9", "PAGE + 1"), "a read ahead is only two headers and a short DATA remainder")
    driver = flat((HTTP / "src/h2/driver.rs").read_text())
    cut(driver, "let whole = self.wire.incoming.is_none() && self.wire.pos == self.wire.end && codec.finish().is_ok();",
        ("self.wire.incoming.is_none()", "true"), "a peer that leaves inside a frame has not left cleanly")
    cut(driver, "clean = e == Error::NoError || (e == Error::Cancel && self.settled());",
        ("&& self.settled()", ""), "a lost connection is clean only if nothing was owed")

    verify("h2_wire", {"FAIL": fail, "WRITER": writer, "WRITE": write, "FLUSH": flush, "READ_INTO": reading,
                       "INCOMING": incoming, "BEGIN": shortcut}, [
        ("report a count beyond the offer", "Polled::Ready(Ok(n)) if n <= total =>", "Polled::Ready(Ok(n)) =>"),
        ("report a pending write as the end of the offer", "Polled::Pending => Ok(None),",
         "Polled::Pending => Ok(Some(total)),"),
        ("check a scalar write against a longer offer", "io.poll_write(v[0]), v[0].len()",
         "io.poll_write(v[0]), v[0].len() + 1"),
        ("count a failed write as progress", "Ok(Some(0)) | Err(()) => Err(Error::Cancel),",
         "Ok(Some(0)) | Err(()) => Ok(None),"),
        ("arm the SETTINGS deadline with bytes left", "if self.initial && self.pending() == 0 {", "if self.initial {"),
        ("report a pending write as progress", "Ok(None) => Ok(None),",
         "Ok(None) => { streams.written(1, true); Ok(None) }"),
        ("call an unflushed write idle", "{ return Ok(()); } streams.written(", "{ } streams.written("),
        ("read over what the frame holds", "(filled, len + header.len())", "(0, len + header.len())"),
        ("leave the next header in the page", "if n > len - filled {", "if false {"),
        ("keep stale input after a pending read", "self.pos = 0; self.end = 0; } } } Ok(0)", "} } } Ok(0)"),
        ("accept the end of the stream", "Polled::Ready(Ok(0) | Err(_)) => return Err(Error::Cancel),",
         "Polled::Ready(Err(_)) => return Err(Error::Cancel),"),
        ("deliver a frame before it is whole", "if filled + self.end < len {", "if filled + self.end + 1 < len {"),
        ("forget what the frame already holds", "self.incoming = Some((stream, flags, len, filled + self.end));",
         "self.incoming = Some((stream, flags, len, self.end));"),
        ("splice a GOAWAY into a committed frame", "if self.pending() == 0 { self.goaway(last, e);",
         "if true { self.goaway(last, e);"),
        ("end a failed connection twice", "set_flag(&mut self.terminal) { return; }", "set_flag(&mut self.terminal) { }"),
        ("announce the end of a cancelled connection", "if e == Error::Cancel { return; }", ""),
        ("keep the header in front of the payload", "self.shift(self.pos + 9, self.end);",
         "self.shift(self.pos, self.end);"),
    ])

def h2_mail():
    source = "h2/mail.rs"
    piece = body(source, "fn piece( b: &Arc<Budget>, headers: bool, end: bool, data: &mut Piece<'_>, ) -> Result<Option<Self>, ()>")
    kept = piece[piece.index("bytes: match"):piece.index("_charge: charge,")]
    cut(kept, "bytes: match std::mem::replace(data, Piece::Copy(&[])) { Piece::Copy(b) => Cow::Owned(b.to_vec()), "
        "Piece::Keep(b) => b, },", ("Cow::Owned(b.to_vec())", "Cow::Borrowed(&[])"), "a command keeps the bytes it was charged for")
    piece = replace(piece, kept, "data: take_bytes(data), ")
    for old, new in [("(*data).as_ref().len()", "data.len()"), ("_charge: charge,", "charge,"), ("Self {", "Command {")]:
        piece = replace(piece, old, new)

    take = replace(body(source, "fn take_command(&mut self, held: usize) -> (Option<Command>, bool)"),
                   "std::mem::take(&mut self.waiting)", "take_flag(&mut self.waiting)")
    written = replace(body(source, "fn written(&mut self, len: usize, terminal: bool) -> (Option<Command>, bool)"),
                      "std::mem::take(&mut self.waiting)", "take_flag(&mut self.waiting)")

    send = body(source, "fn send_piece(&self, headers: bool, end: bool, mut data: Piece<'_>) -> Result<(), ()>")
    locked_part = group(send, "let starved = {")
    locked_part = replace(locked_part, "let mut state = pending.0.lock(); ", "").replace("state.", "self.")
    for old, new in [("data.as_ref().len()", "data.len()"),
                     ("Command::piece(&self.mail.budget, headers, end, &mut data)?", "Command::piece(b, headers, end, data)?"),
                     ("self.started |= self.started;", "self.started = self.started || own_started;"),
                     ("let State { queue, slot, .. } = &mut *state; break locked::enqueue(pending.0, queue, slot, command, end) .map_err(|_| ())?;",
                      "proof { command_bytes(command); } let terminal = match locked::enqueue(&(), &mut self.queue, &mut self.slot, command, end) "
                      "{ Ok(t) => t.is_some(), Err(_) => return Err(()) }; return Ok(if terminal { Sent::Terminal } else { Sent::Queued });"),
                     ("self.waiting = true; fits", "self.waiting = true; Ok(Sent::Wait(fits))")]:
        locked_part = replace(locked_part, old, new)
    # The lock covers the checks and the append, and the pieces fit a page.
    cut(send, "let mut state = pending.0.lock(); if !matches!(state.slot, Slot::Empty) {",
        ("pending.0.lock()", "self.mail.lock()"), "room and enqueue see one locked mailbox")
    whole = flat((HTTP / "src" / source).read_text())
    cut(whole, "for (i, chunk) in bytes.chunks(PAGE).enumerate()", ("chunks(PAGE)", "chunks(2 * PAGE)"),
        "a static body goes out in pages")
    cut(whole, "for (i, chunk) in data.as_ref().chunks(PAGE).enumerate()", ("chunks(PAGE)", "chunks(2 * PAGE)"),
        "a long body goes out in pages")
    cut(whole, "if bytes.len() > CHUNK { return Err(()); }", ("> CHUNK", "> 4 * CHUNK"), "a field block fits a page")
    cut(whole, "pub(crate) const CHUNK: usize = 8192;", ("8192", "32768"), "a field block is at most 8 KiB")

    discard = body(source, "fn discard(&mut self)")
    needs = replace(body(source, "fn needs_page(&self) -> bool"),
                    "self.pages.back().is_none_or(|(p, _)| p.len() == PAGE)",
                    "match self.pages.back() { None => true, Some(page) => page.0.len() == PAGE }")
    install = body(source, "fn install( &mut self, budget: &Arc<Budget>, buf: &mut Vec<u8>, len: usize, end: bool, ) -> Result<(), ()>")
    install = replace(install, "vec![0; PAGE]", "Vec::new()")
    cut(body(source, "fn install( &mut self, budget: &Arc<Budget>, buf: &mut Vec<u8>, len: usize, end: bool, ) -> Result<(), ()>"),
        "ledger::install(&mut self.pages, buf, vec![0; PAGE], len, charge);", ("vec![0; PAGE]", "Vec::new()"),
        "the wire buffer is replaced by a whole page")
    push = body(source, "fn push(&mut self, budget: &Arc<Budget>, bytes: &[u8], end: bool) -> Result<(), ()>")
    for old, new in [("|| { budget.reserve(PAGE, false) }", "|| -> (r: Option<Charge>) { budget.reserve(PAGE, false) }"),
                     (" bytes,", " data,")]:
        push = replace(push, old, new)
    read = body(source, "fn read(&mut self, dst: &mut [u8]) -> Result<Option<usize>, ()>")

    driver = flat((HTTP / "src/h2/driver.rs").read_text())
    cut(driver, "&& self.tasks.len() + self.live.iter().filter(|s| s.request.is_some()).count() < 127 "
        "{ self.budget.reserve(HEAD, false)", ("< 127", "< 1270"), "a stream is admitted only with a seat and a charge")
    cut(whole, "let (mut page, offset) = settlement::release_page((page, charge, offset)); drop(s);",
        ("charge, offset)); drop(s);", "charge, offset)); std::mem::forget(s);"),
        "a consumed page is refunded under the lock")
    cut(whole, "settlement::release_base(&mut Tally(&self.server.0), *self.used.get_mut());",
        ("*self.used.get_mut()", "0"), "a connection returns its charge from the server's total")

    verify("h2_mail", {"PIECE": piece, "TAKE": take, "WRITTEN": written, "SEND": locked_part, "DISCARD": discard,
                       "NEEDS": needs, "INSTALL": install, "PUSH": push, "READ": read}, [
        ("charge a command for less than its bytes", "b.queue(len)?", "b.queue(len / 2)?"),
        ("consume the data before the queue has room", "let len = data.len();", "let len = take_bytes(data).len();"),
        ("take the next command while bytes are on the wire", "if self.active == 0 && !terminal {", "if !terminal {"),
        ("keep the written bytes on the wire", "self.active -= len;", "self.active -= 0;"),
        ("forget the held bytes of a merged write", "&mut self.active, held)", "&mut self.active, 0)"),
        ("append without a look at the room", "if fits {", "if true {"),
        ("count the pieces on the wire as free", "locked::room(&self.queue, self.active,",
         "locked::room(&self.queue, 0,"),
        ("keep the pages of a discarded body", "self.lost = request_pages::discard(&mut self.pages, self.eof);",
         "self.lost = self.eof;"),
        ("append to a full page", "Some(page) => page.0.len() == PAGE", "Some(page) => page.0.len() > PAGE"),
        ("keep the pages when the budget is full", "self.pages.clear(); self.offset = 0;", "self.offset = 0;"),
        ("keep the read offset of a refused install", "self.pages.clear(); self.offset = 0;", "self.pages.clear();"),
        ("keep the read offset of a refused push", "if stored.is_err() { self.offset = 0; }", ""),
        ("claim less than the page that is installed", "budget.reserve(PAGE, false) else",
         "budget.reserve(len, false) else"),
    ])

def h2_delivery():
    source = "h2/driver.rs"
    taken = body(source, "fn input_page( &mut self, cx: &mut Context<'_>, now: u64, "
                 "blocks: &mut usize, limit: usize, notify: &mut bool, ) -> Result<usize, Error>")
    arm = group(taken, "Action::Data(key, _, _) | Action::Trailers(key) => {")
    for old, new in [
        ("let mut state = s.mail.lock();", "let state = &mut s.mail.state;"),
        ("if let Action::Data(_, b, end) = action {", "if let Some((b, end)) = data {"),
        ("else if let Some(Fields::Trailers(t)) = fields {", "else if let Some(t) = trailers {"),
        ("drop(state); if let", "if let"), ("continue;", "return Ok(());"), ("drop(state); s.notify_input",
         "s.notify_input"),
    ]:
        arm = replace(arm, old, new)

    written = body(source, "fn written(&mut self, done: output::Chain<Command>, ready: &mut Ready) -> Result<(), Error>")
    head = "for (id, len, resume) in [first, second].into_iter().flatten() {"
    one = replace(group(written, head), "continue;", "return Ok(());")
    for old, new in [("s.mail.lock().written(len, s.receipt.is_some())", "s.mail.state.written(len, s.receipt.is_some())")]:
        one = replace(one, old, new)
    merge = written[:written.index(head)]
    # Verus has no specification for the comparison of &u32 with &mut u32.
    for old, new in [("let mut first = output::finish(done.first);", ""),
                     ("let mut second = output::finish(done.second);", ""),
                     ("if a == b {", "if *a == *b {"), ("*m += n;", "*m += *n;")]:
        merge = replace(merge, old, new)

    # The facts that the projection takes as given, and the other places that pick a row.
    wire = body("h2/mod.rs", "fn next(&mut self, now: u64) -> Result<Option<Frame<'_>>, Error>")
    cut(wire, "if self.pos == self.end { return Ok(None); } self.partial.get_or_insert(now); "
        "if let Some((stream, flags, len, filled)) = self.incoming {", ("self.incoming", "self.nothing"),
        "a collected DATA frame comes out before anything is decoded")
    whole = flat((HTTP / "src" / source).read_text())
    for expected, wrong, label in [
        ("let direct = self.wire.incoming.is_some(); "
         "let Some(f) = self.wire.next(now)? else { break };",
         ("incoming.is_some()", "incoming.is_none()"), "a direct install needs a collected frame"),
        ("routes::admit( &mut self.live, routes::open(key, mail, request, command, now + 300000), );",
         ("open(key,", "open(last,"), "a new mailbox belongs to the stream that opened"),
        ("let key = s.key; let handler = handler.clone(); let mail = s.mail.clone(); let endpoint = Endpoint { "
         "request, mail: mail.clone(),", ("s.mail.clone()", "self.live[0].mail.clone()"),
         "a handler gets the mailbox and the key of its own row"),
        ("for (id, len, resume) in [first, second].into_iter().flatten()", ("[first, second]", "[first]"),
         "both written commands are accounted"),
        ("if self.streams.consume(key, state.through) != 0 {", ("consume(key,", "consume(last,"),
         "a reader's progress opens its own window"),
        (".then(|| state.take_command(output::held(&self.wire.payload, key.id())));", ("key.id()", "0"),
         "the held bytes are counted per stream"),
        ("if let Some(mail) = routes::claim(s, self.wire.flushed) {", ("self.wire.flushed", "self.wire.selected"),
         "a receipt needs a finished flush"),
        ("routes::cancel(&mut self.streams, &mut self.wire.controls, s.key, false)?;", ("s.key,", "last,"),
         "a receipt resets its own stream"),
    ]:
        cut(whole, expected, wrong, label)

    # The age of a connection. The peer reaches one argument of routes::retire, and what
    # the driver does once nothing is owed does not wait for it.
    for expected, wrong, label in [
        ("let mut age = Some(millis(config.connection.max_connection_age));",
         ("max_connection_age", "idle_timeout"), "the age is the configured one"),
        ("if let Some(age) = age.take() { self.age = routes::Age::Young(now.saturating_add(age)); } "
         "let turn = poll_fn(", ("age.take()", "age"), "it counts from the first turn and is set once"),
        ("if matches!(self.age, routes::Age::Cut) && self.live.is_empty() { "
         "let drain = millis(config.connection.drain_timeout); grace.get_or_insert(now.saturating_add(drain)); }",
         ("now.saturating_add(drain)", "u64::MAX"), "a retired connection with no stream ends"),
        (".min(routes::age_due(self.age, self.stopped));", ("self.age,", "routes::Age::Cut,"),
         "a parked connection wakes for its age"),
    ]:
        cut(whole, expected, wrong, label)
    for expected, wrong, label in [
        ("self.ponged |= f.flags & 1 != 0 && matches!(f.payload, Payload::Ping(b) if b == AGE_PING);",
         ("f.flags & 1 != 0", "true"), "only the reply to our PING ends the round trip"),
        ("let input_again = self.input(cx, now, batch)?; routes::retire( &mut self.age, &mut self.streams, &mut self.stopped, "
         "&mut self.goaway, now, std::mem::take(&mut self.ponged), );", ("self.goaway, now,", "self.goaway, 0,"),
         "every turn looks at the age with its own tick"),
        ("self.wire.goaway(last, Error::NoError); if last == routes::NOTICE { self.wire.send(6, 0, 0, &AGE_PING); }",
         ("self.wire.send(6, 0, 0, &AGE_PING);", ""), "the PING follows the notice"),
    ]:
        cut(whole, expected, wrong, label)

    # The connection's returned credit and the reaping of a handler's seat.
    select = body(source, "fn select(&mut self, remaining: &mut usize, ready: &mut Ready) -> Result<bool, Error>")
    hand_over = select[select.index("let connection_grant ="):select.index("if connection_grant &&")]
    hand_over = replace(hand_over, "ready.next(None).is_some() || self.streams.connection_receive_room() < PAGE as u32",
                        "output_or_low_room")
    hand_over = replace(hand_over, "std::mem::take(&mut self.return_credit)", "take(&mut self.return_credit)")
    joined = body(source, "fn joined(&mut self, key: Key)")
    joined = replace(joined, "s.mail.revisit();", "s.mail.revisit(Ghost(()));")
    for expected, wrong, label in [
        ("if std::mem::take(&mut s.notify_input) { s.mail.changed.notify_one(); }",
         ("&mut s.notify_input", "&mut s.draining"), "the input batch wakes each marked reader at most once"),
        ("Action::None if data => self.return_credit = true,", ("= true", "= false"),
         "DATA for a closed stream owes the connection its credit"),
        ("self.return_credit |= s.draining;", ("|=", "&="), "a draining reader's progress owes it too"),
        ("let connection_grant = (self.return_credit || ready.next(None).is_some() "
         "|| self.streams.connection_receive_room() < PAGE as u32)", ("self.return_credit ||", "false ||"),
         "discard and stall credit do not wait for a response"),
        ("if connection_grant && (*remaining == 0 || self.goaway.is_some() || !self.wire.controls.is_empty()) "
         "{ return Ok(true); }", ("*remaining == 0", "*remaining > 0"), "a second grant needs a remaining selection"),
        ("if selected_credit { *remaining -= 1; } selected_credit = true; ready.cursor", ("-= 1", "-= 0"),
         "both grants spend their selection"),
        ("if s.draining || *remaining == 0 { return Ok(true); }", ("s.draining || ", ""),
         "a stalled stream does not defer its grant"),
        ("if let Ok(key) = result { self.joined(key); }", ("self.joined(key);", ""),
         "a joined handler releases its seat"),
        ("if let Poll::Ready(Some((_, Ok(key)))) = next { self.joined(key); }", ("self.joined(key);", ""),
         "so does a second one of the same turn"),
        ("let plan = routes::collect(s, &state.slot, now, state.returned, state.started);",
         ("state.returned", "true"), "a row retires on its own endpoint and task"),
        ("routes::cancel(&mut self.streams, &mut self.wire.controls, key, false)?; "
         "routes::retire_row(&mut self.live, i);", ("retire_row(&mut self.live, i);", "retire_row(&mut self.live, 0);"),
         "a closed row is the one removed"),
    ]:
        cut(whole, expected, wrong, label)

    verify("h2_delivery", {"DELIVER": arm, "ONE": one, "MERGE": merge, "HAND_OVER": hand_over, "JOINED": joined}, [
        ("defer credit forced by a stall or discard", "self.return_credit || output_or_low_room", "output_or_low_room"),
        ("drop the returned credit", "take(&mut self.return_credit),", "false,"),
        ("return the same credit twice", "take(&mut self.return_credit),", "self.return_credit,"),
        ("keep the seat of a joined task", "routes::joined(s);", ""),
        ("overlook the departure of a task", "s.mail.revisit(Ghost(()));", ""),
        ("store the bytes in another stream", "keyed(&self.live, key).unwrap();",
         "keyed(&self.live, key).unwrap(); let i = 0usize;"),
        ("move the buffer of a frame that came in one read", "if direct && (len >= PAGE / 2 || state.needs_page())",
         "if len >= PAGE / 2 || state.needs_page()"),
        ("forget to notify a reader about new bytes", "s.notify_input = true;", "s.notify_input = false;"),
        ("install a page shorter than the frame", "&mut self.wire.buf, len, end)", "&mut self.wire.buf, len / 2, end)"),
        ("forget the credit of a refused store", "self.return_credit = true; ", ""),
        ("reset another stream", "self.reset(id, e);", "self.reset(0, e);"),
        ("merge the writes of two streams", "if *a == *b {", "if true {"),
        ("lose the first of two merged writes", "*m += *n;", "*m += 0;"),
        ("count a merged write twice", "first = None;", ""),
        ("return the bytes of a command before it is whole", "if whole {", "if !whole {"),
        ("return the bytes to another stream", "let s = &mut self.live[i]; let (next",
         "let s = &mut self.live[0]; let (next"),
    ])

def handler_book():
    source = "handlers.rs"
    lock = ("let mut state = self.shared.state.lock().unwrap();", "let state = &mut self.shared.state;")
    insert = body(source, "fn insert(&self, peer: SocketAddr, stream: HandlerStream) -> bool")
    for old, new in [lock, ('assert!(old.is_none(), "a handler identity is used only once");',
                            "assert(old.is_none());")]:
        insert = replace(insert, old, new)
    remove = body(source, "fn remove(&self, key: &(u64, HandlerStream))")
    for old, new in [("let mut state = self.state.lock().unwrap();", "let state = &mut self.state;"),
                     ("if empty { self.changed.notify_one(); }", "")]:
        remove = replace(remove, old, new)
    after = "impl Drop for ConnectionHandlers"
    connection = body(source, "fn drop(&mut self)", after=after)
    for old, new in [
        ("let first = (self.connection, HandlerStream::Http1(0)); "
         "let last = (self.connection, HandlerStream::Http1(u64::MAX));", ""),
        ("loop {", "let ghost start = self.shared.state.active.view@; "
         "loop invariant self.connection == old(self).connection, "
         "forall|k: Key| (k.0 != self.connection || !(k.1 is Http1)) ==> "
         "(#[trigger] self.shared.state.active.view@.dom().contains(k) == start.dom().contains(k)), "
         "ensures forall|n: u64| !self.shared.state.active.view@.dom().contains(own(self.connection, n)), {"),
        ("let state = self.shared.state.lock().unwrap(); let next = state.active.range(first..=last).next()"
         ".map(|(&key, _)| key); drop(state);", "let next = self.shared.state.active.first_http1(self.connection);"),
    ]:
        connection = replace(connection, old, new)
    registered = body(source, "fn drop(&mut self)", after="impl Drop for Registered")
    for old, new in [
        ("current(|h| { if std::thread::panicking() { h.shared.panicked.fetch_add(1, Relaxed); }",
         "if let Some(h) = current {"),
        ("h.shared .remove(&(h.connection, HandlerStream::Http1(self.0))); });",
         "h.shared.remove(&(h.connection, HandlerStream::Http1(self.0))); }"),
    ]:
        registered = replace(registered, old, new)
    active = body(source, "fn drop(&mut self)", after="impl Drop for ActiveHandler")

    # Nothing else takes an identity out, and each Drop runs after its handler is destroyed:
    # Rust drops locals and what an await holds in the reverse order of their declaration.
    book = flat((HTTP / "src" / source).read_text())
    if book.count("active.remove(") != 1 or book.count("shared.remove(") + book.count("shared .remove(") != 3:
        raise ValueError("review who takes an identity out of the handler book")
    for path, expected, wrong, label in [
        ("h2/api.rs", "let active = handlers .admit(peer, HandlerStream::Http2(x.stream_id)) .ok_or(())?; "
         "let request = guarded_inline(", ("let active =", "let _ ="),
         "an HTTP/2 handler is declared after its entry"),
        ("server.rs", "let Some(_registered) = Registered::enter(peer) else { return Ok(()); }; "
         "handler(exchange).await", ("Some(_registered)", "Some(_)"),
         "an HTTP/1.1 handler runs while its entry is held"),
        ("serve.rs", "let mut home = Some(connection_handlers); let future = pin!(connect(stream, seat.peer, closing));",
         ("home = Some", "late = Some"), "a connection's future is declared after its entry"),
        ("server.rs", "let peer = if LISTED { exchange.peer } else { None };",
         ("if LISTED", "if true"), "only a listed connection registers"),
        ("server.rs", "self.run_staged_inner::<H, F, false>(handler) .await .map_err(|(_, error)| error)",
         ("F, false", "F, true"), "run does not register a hand-served connection"),
        ("server.rs", "self.run_staged_inner::<H, F, false>(handler).await",
         ("F, false", "F, true"), "run_staged does not register a hand-served connection"),
        ("serve.rs", ".run_staged_inner::<_, _, true>(handler)",
         ("_, true", "_, false"), "the H1 listener lists its connections"),
        ("h2/api.rs", ".run_staged_inner::<_, _, true>(&|mut x| {",
         ("_, true", "_, false"), "the mixed listener lists its H1 connections"),
    ]:
        cut(flat((HTTP / "src" / path).read_text()), expected, wrong, label)

    verify("handler_book", {"INSERT": insert, "REMOVE": remove, "CONNECTION": connection,
                            "REGISTERED": registered, "ACTIVE": active}, [
        ("admit after the seal", "if state.sealed {", "if false {"),
        ("remove nothing", "state.active.remove(key);", ""),
        ("keep the entries that a dropped connection left", "self.shared.remove(&key);", "break;"),
        ("remove the next request", "HandlerStream::Http1(self.0)", "HandlerStream::Http1((self.0 + 1) as u64)"),
        ("leave the task's entry", "self.shared.remove(&self.key);", ""),
    ])


if __name__ == "__main__":
    checkout()
    exchange()
    server()
    h2_wire()
    h2_mail()
    h2_delivery()
    handler_book()
