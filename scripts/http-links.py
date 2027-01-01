#!/usr/bin/env python3
"""Check the HTTP/1 adapter decisions of production; foreign effects are models.

A proof template receives production text with its awaits removed. A source cut
pins what a template cannot hold, such as a map lookup under a lock.
"""
import os
from pathlib import Path
import re
import subprocess
import tempfile

from rust_source import Source, blank, close
from wrong_rules import REFUSED, ROOT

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


def verify(name, parts, controls):
    layout = (HTTP / "proofs/support" / f"link_{name}.rs").read_text()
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
        ('timeout(config.connect_timeout, connector.connect(origin)) .await .map_err(|_| Error::Timeout("connect"))??',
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


if __name__ == "__main__":
    checkout()
