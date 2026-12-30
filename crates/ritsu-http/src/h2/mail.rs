use super::{slot::Slot, *};
use crate::Response;
use ritsu::sync::Notify;
use ritsu_http_proto::{
    encode_last_chunk, encode_response,
    h2::{
        hpack::{encode, Block, Field},
        streams::Request,
    },
    write_date, BodyLength, Headers, Method, Status,
};
use std::borrow::Cow;
use std::sync::{
    atomic::{
        AtomicBool, AtomicUsize,
        Ordering::{Acquire, Relaxed, Release},
    },
    Arc, Mutex,
};

use ledger::Counter;
pub(super) use ledger::MIB;
// Wire buffers, stream tables, control queue and one bounded HPACK decode.
pub(super) const BASE: usize = 448 * 1024;
pub(super) const HEAD: usize = 256 * 1024;
pub(crate) const CHUNK: usize = 8192;
pub(crate) struct Server(pub AtomicUsize, pub usize);
#[cfg(test)]
impl Default for Server {
    fn default() -> Self {
        Self(AtomicUsize::new(0), 512 * MIB)
    }
}
struct Tally<'a>(&'a AtomicUsize);
impl Counter for Tally<'_> {
    fn claim(&mut self, n: usize, limit: usize) -> bool {
        self.0
            .try_update(Relaxed, Relaxed, |used| ledger::add(used, n, limit))
            .is_ok()
    }
    fn release(&mut self, n: usize) {
        self.0.fetch_sub(n, Relaxed);
    }
}
pub(crate) struct Budget {
    server: Arc<Server>,
    pub used: AtomicUsize,
    pub output: AtomicUsize,
    pub ready: Notify,
    signalled: AtomicBool,
    starved: AtomicBool,
    #[cfg(test)]
    pub locks: AtomicUsize,
    #[cfg(test)]
    pub signals: AtomicUsize,
}
impl Budget {
    pub fn new(server: Arc<Server>) -> Option<Arc<Self>> {
        Self::admit(server, BASE)
    }
    pub fn http1(server: Arc<Server>, limits: ritsu_http_proto::Limits) -> Option<Arc<Self>> {
        // Both field arenas can double, including a 12-byte prefix per entry.
        let fields = limits.headers.checked_add(1)?.checked_mul(24)?;
        let buffers = limits
            .head_bytes
            .checked_add(limits.trailer_bytes)?
            .checked_add(limits.chunk_line)?
            .checked_add(fields)?;
        let bytes = buffers
            .checked_mul(2)?
            .checked_add(limits.start_line)?
            .checked_add(64 * 1024)?;
        Self::admit(server, bytes)
    }
    fn admit(server: Arc<Server>, bytes: usize) -> Option<Arc<Self>> {
        if bytes > 16 * MIB || !Tally(&server.0).claim(bytes, server.1) {
            return None;
        }
        Some(Arc::new(Self {
            server,
            used: AtomicUsize::new(bytes),
            output: AtomicUsize::new(0),
            ready: Notify::new(),
            signalled: AtomicBool::new(false),
            starved: AtomicBool::new(false),
            #[cfg(test)]
            locks: AtomicUsize::new(0),
            #[cfg(test)]
            signals: AtomicUsize::new(0),
        }))
    }
    pub fn begin_collect(&self) {
        // A producer either published before this swap or owes a new signal.
        self.signalled.swap(false, Acquire);
    }
    pub(crate) fn reserve(self: &Arc<Self>, n: usize, output: bool) -> Option<Charge> {
        self.charge(n, output).ok()
    }
    fn charge(self: &Arc<Self>, n: usize, output: bool) -> Result<Charge, ledger::Full> {
        let amount = ledger::reserve(
            &mut Tally(&self.server.0),
            &mut Tally(&self.used),
            &mut Tally(&self.output),
            self.server.1,
            n,
            output,
        )?;
        Ok(Charge {
            budget: self.clone(),
            amount,
        })
    }
    /// None if the siblings hold all the output. Signal the driver, then wait.
    fn queue(self: &Arc<Self>, n: usize) -> Result<Option<Charge>, ()> {
        match self.charge(n, true) {
            Ok(charge) => Ok(Some(charge)),
            Err(ledger::Full::Output) => {
                self.starved.store(true, Relaxed);
                Ok(None)
            }
            // Nothing says when memory returns.
            Err(ledger::Full::Memory) => Err(()),
        }
    }
    /// Whether to wake the streams that found the output full. True only with space
    /// for any piece, so that each round of retries admits one and nobody spins.
    pub fn relieved(&self) -> bool {
        self.starved.load(Relaxed)
            && self.output.load(Relaxed) + PAGE <= MIB
            && self.starved.swap(false, Relaxed)
    }
}
impl Drop for Budget {
    fn drop(&mut self) {
        Tally(&self.server.0).release(*self.used.get_mut());
    }
}
pub(crate) struct Charge {
    budget: Arc<Budget>,
    amount: ledger::Amount,
}
impl Charge {
    fn shrink(&mut self, n: usize) {
        ledger::shrink(
            &mut Tally(&self.budget.server.0),
            &mut Tally(&self.budget.used),
            &mut Tally(&self.budget.output),
            &mut self.amount,
            n,
        );
    }
}
impl Drop for Charge {
    fn drop(&mut self) {
        self.shrink(0)
    }
}

pub(crate) enum Piece<'a> {
    Copy(&'a [u8]),
    Keep(Cow<'static, [u8]>),
}
impl AsRef<[u8]> for Piece<'_> {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Copy(b) => b,
            Self::Keep(b) => b,
        }
    }
}

pub(super) struct Command {
    pub headers: bool,
    pub end: bool,
    pub bytes: Cow<'static, [u8]>,
    _charge: Option<Charge>,
}
impl Command {
    /// A built-in reply. It retains nothing, so a full budget cannot refuse it.
    pub fn fixed(bytes: &'static [u8]) -> Self {
        Self {
            headers: true,
            end: true,
            bytes: Cow::Borrowed(bytes),
            _charge: None,
        }
    }
    #[cfg(test)]
    pub fn new(b: &Arc<Budget>, headers: bool, end: bool, data: &[u8]) -> Result<Self, ()> {
        Self::piece(b, headers, end, &mut Piece::Copy(data))?.ok_or(())
    }
    /// None leaves the data in place while the output is full.
    fn piece(
        b: &Arc<Budget>,
        headers: bool,
        end: bool,
        data: &mut Piece<'_>,
    ) -> Result<Option<Self>, ()> {
        let len = (*data).as_ref().len();
        // An empty END_STREAM still needs a receipt but retains no payload.
        let charge = if len == 0 {
            None
        } else {
            let Some(charge) = b.queue(len)? else {
                return Ok(None);
            };
            Some(charge)
        };
        Ok(Some(Self {
            headers,
            end,
            bytes: match std::mem::replace(data, Piece::Copy(&[])) {
                Piece::Copy(b) => Cow::Owned(b.to_vec()),
                Piece::Keep(b) => b,
            },
            _charge: charge,
        }))
    }
}
pub(super) struct State {
    pages: VecDeque<(Vec<u8>, Charge)>,
    offset: usize,
    pub through: u32,
    pub eof: bool,
    // The reply ended before the body was read. The rest is gone, which is not its end.
    lost: bool,
    pub trailers: Option<Headers>,
    // Keep tiny writes bounded too. Only the terminal command needs a receipt.
    queue: [Option<Command>; 2],
    waiting: bool,
    active: usize,
    pub slot: Slot<Command>,
    pub started: bool,
    pub returned: bool,
}
impl State {
    pub fn take_command(&mut self) -> (Option<Command>, bool) {
        let next = locked::dequeue(&mut self.queue, &mut self.slot);
        self.active = next.as_ref().map_or(0, |c| c.bytes.len());
        (next, std::mem::take(&mut self.waiting))
    }
    pub fn discard(&mut self) {
        self.lost = !self.eof || !self.pages.is_empty();
        self.pages.clear();
    }
    pub fn needs_page(&self) -> bool {
        self.pages.back().is_none_or(|(p, _)| p.len() == PAGE)
    }
    pub fn install(
        &mut self,
        budget: &Arc<Budget>,
        buf: &mut Vec<u8>,
        len: usize,
        end: bool,
    ) -> Result<(), ()> {
        let Some(charge) = budget.reserve(PAGE, false) else {
            self.pages.clear();
            return Err(());
        };
        ledger::install(&mut self.pages, buf, vec![0; PAGE], len, charge);
        self.eof = end;
        Ok(())
    }
    pub fn push(&mut self, budget: &Arc<Budget>, mut bytes: &[u8], end: bool) -> Result<(), ()> {
        while !bytes.is_empty() {
            if self.needs_page() {
                let Some(charge) = budget.reserve(PAGE, false) else {
                    // Never publish a prefix copied into the previous tail before reset.
                    self.pages.clear();
                    return Err(());
                };
                self.pages.push_back((Vec::with_capacity(PAGE), charge));
            }
            let (tail, _) = self.pages.back_mut().unwrap();
            let n = bytes.len().min(PAGE - tail.len());
            tail.extend(&bytes[..n]);
            bytes = &bytes[n..];
        }
        self.eof = end;
        Ok(())
    }
    fn read(&mut self, dst: &mut [u8]) -> Result<Option<usize>, ()> {
        if self.lost || matches!(self.slot, Slot::Closed) {
            return Err(());
        }
        if dst.is_empty() {
            return Ok(Some(0));
        }
        let Some((page, _)) = self.pages.front() else {
            return Ok(self.eof.then_some(0));
        };
        let n = dst.len().min(page.len() - self.offset);
        dst[..n].copy_from_slice(&page[self.offset..self.offset + n]);
        self.offset += n;
        self.through += n as u32;
        if self.offset == page.len() {
            self.pages.pop_front();
            self.offset = 0;
        }
        Ok(Some(n))
    }
}
pub(crate) struct Mail {
    state: Mutex<State>,
    dirty: AtomicBool,
    pub changed: Notify,
    pub budget: Arc<Budget>,
    _charge: Charge,
}
impl Mail {
    pub fn new(mut charge: Charge, request: Option<&mut Request>, end: bool) -> Arc<Self> {
        // Compact the header arena. Include the 12-byte entry prefix and allow every
        // name to have a separately owned sensitivity mark. Reserve trailers up front.
        // A built-in 501 never creates an Endpoint to drop.
        let returned = request.is_none();
        let mut retained = 32 * 1024;
        if let Some(r) = request {
            r.headers = r.headers.clone();
            retained += r.target.capacity()
                + r.scheme.capacity()
                + r.authority.capacity()
                + r.method.as_str().len();
            for (name, value) in r.headers.iter() {
                retained += 12 + name.len() * 2 + value.len() + size_of::<String>();
            }
        }
        charge.shrink(retained);
        Arc::new(Self {
            budget: charge.budget.clone(),
            _charge: charge,
            changed: Notify::new(),
            dirty: AtomicBool::new(false),
            state: Mutex::new(State {
                pages: VecDeque::new(),
                offset: 0,
                through: 0,
                eof: end,
                lost: false,
                trailers: None,
                queue: [None, None],
                waiting: false,
                active: 0,
                slot: Slot::Empty,
                started: returned,
                returned,
            }),
        })
    }
    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        #[cfg(test)]
        self.budget.locks.fetch_add(1, Relaxed);
        self.state.lock().unwrap()
    }
    pub fn revisit(&self) {
        self.dirty.store(true, Release);
    }
    pub fn take_dirty(&self) -> bool {
        self.dirty.load(Acquire) && self.dirty.swap(false, Acquire)
    }
    pub fn signal(&self) {
        self.revisit();
        if self.budget.signalled.swap(true, Release) {
            return;
        }
        #[cfg(test)]
        self.budget.signals.fetch_add(1, Relaxed);
        self.budget.ready.notify_one();
    }
    pub fn close(&self) {
        let old = {
            let mut s = self.lock();
            s.pages.clear();
            s.trailers = None;
            let State { queue, slot, .. } = &mut *s;
            locked::close(queue, slot)
        };
        drop(old);
        self.changed.notify_one();
    }
}

pub(crate) struct Endpoint {
    pub request: Request,
    pub mail: Arc<Mail>,
    pub started: bool,
}
impl Drop for Endpoint {
    fn drop(&mut self) {
        let mut state = self.mail.lock();
        state.returned = true;
        let abandoned = self.started && matches!(state.slot, Slot::Empty);
        drop(state);
        if abandoned {
            self.mail.close();
        }
        self.mail.signal();
    }
}
struct Pending<'a>(&'a Mail);
impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.0.close();
        self.0.signal();
    }
}
impl Endpoint {
    pub async fn read(&mut self, dst: &mut [u8]) -> Result<usize, ()> {
        loop {
            let n = self.mail.lock().read(dst)?;
            if let Some(n) = n {
                if n != 0 {
                    self.mail.signal();
                }
                return Ok(n);
            }
            self.mail.changed.notified().await;
        }
    }
    pub async fn read_chunk(&mut self) -> Result<Vec<u8>, ()> {
        loop {
            {
                let mut s = self.mail.lock();
                if s.lost || matches!(s.slot, Slot::Closed) {
                    return Err(());
                }
                let State {
                    pages,
                    offset,
                    through,
                    ..
                } = &mut *s;
                if let Some((mut page, charge, offset)) = ledger::take(pages, offset, through) {
                    drop(charge);
                    drop(s);
                    self.mail.signal();
                    page.drain(..offset);
                    return Ok(page);
                }
                if s.eof {
                    return Ok(Vec::new());
                }
            }
            self.mail.changed.notified().await;
        }
    }
    pub fn trailers(&self) -> Option<Headers> {
        self.mail.lock().trailers.clone()
    }
    pub(crate) async fn send(&self, headers: bool, end: bool, data: &[u8]) -> Result<(), ()> {
        self.send_piece(headers, end, Piece::Copy(data)).await
    }
    pub(crate) async fn body(&self, data: Piece<'_>, end: bool) -> Result<(), ()> {
        let len = data.as_ref().len();
        if let Piece::Keep(Cow::Borrowed(bytes)) = data {
            for (i, chunk) in bytes.chunks(PAGE).enumerate() {
                self.send_piece(
                    false,
                    end && (i + 1) * PAGE >= len,
                    Piece::Keep(Cow::Borrowed(chunk)),
                )
                .await?;
            }
        } else if len > PAGE {
            // A single pending suffix must not pin an unbounded application allocation.
            for (i, chunk) in data.as_ref().chunks(PAGE).enumerate() {
                self.send(false, end && (i + 1) * PAGE >= len, chunk)
                    .await?;
            }
        } else if len != 0 {
            let piece = match data {
                Piece::Keep(Cow::Owned(v)) if v.capacity() != len => {
                    Piece::Keep(Cow::Owned(v.into_boxed_slice().into_vec()))
                }
                other => other,
            };
            self.send_piece(false, end, piece).await?;
        }
        Ok(())
    }
    async fn send_piece(&self, headers: bool, end: bool, mut data: Piece<'_>) -> Result<(), ()> {
        // Failure after a previous chunk is just as terminal as cancellation.
        let mut pending = Pending(&self.mail);
        let receipt = loop {
            let starved = {
                let mut state = pending.0.lock();
                if !matches!(state.slot, Slot::Empty) {
                    return Err(());
                }
                // Include the driver's active piece and the terminal slot in the old 32 KiB cap.
                let queued: usize = state.queue.iter().flatten().map(|c| c.bytes.len()).sum();
                let fits = state.active + queued + data.as_ref().len() <= 2 * PAGE
                    && (end || state.queue[1].is_none());
                if fits {
                    let command = Command::piece(&self.mail.budget, headers, end, &mut data)?;
                    if let Some(command) = command {
                        state.started |= self.started;
                        let State { queue, slot, .. } = &mut *state;
                        break locked::enqueue(pending.0, queue, slot, command, end)
                            .map_err(|_| ())?;
                    }
                }
                state.waiting = true;
                fits
            };
            if starved {
                // Space may have returned before the mark. The driver looks again.
                self.mail.signal();
            }
            self.mail.changed.notified().await;
        };
        self.mail.signal();
        if let Some(mail) = receipt {
            // Keep just the cancellation guard's borrow across notification.
            pending.0 = mail;
            loop {
                let next = locked::finish(pending.0, &pending.0.lock().slot)?;
                let Some(mail) = next else { break };
                pending.0 = mail;
                mail.changed.notified().await;
            }
        }
        std::mem::forget(pending);
        Ok(())
    }
    pub async fn respond(&mut self, r: Response, trailers: Headers) -> Result<(), ()> {
        if self.started
            || r.status.is_informational()
            || ((r.status.is_bodiless() || r.status == Status::RESET_CONTENT) && !r.body.is_empty())
        {
            return Err(());
        }
        let head = self.request.method == Method::Head;
        if (head || r.status.is_bodiless()) && !trailers.is_empty() {
            return Err(());
        }
        // Both encoded blocks can survive an await. Count capacity, not payload length.
        let mut encoded = self.mail.budget.reserve(4 * CHUNK, false).ok_or(())?;
        let first = block(Some((r.status, Some(r.body.len() as u64))), &r.headers)?;
        let last = block(None, &trailers)?;
        encoded.shrink(first.capacity() + last.capacity());
        let body = if head { Vec::new() } else { r.body };
        self.started = true;
        self.send(true, body.is_empty() && last.is_empty(), &first)
            .await?;
        self.body(Piece::Keep(Cow::Owned(body)), last.is_empty())
            .await?;
        if !last.is_empty() {
            self.send(true, true, &last).await?;
        }
        Ok(())
    }
}

pub(crate) fn block(
    status: Option<(Status, Option<u64>)>,
    headers: &Headers,
) -> Result<Vec<u8>, ()> {
    let mut fields = vec![];
    let mut left = CHUNK;
    for (name, value) in headers.iter() {
        left = left.checked_sub(name.len() + value.len() + 32).ok_or(())?;
    }
    // Reuse exactly the H1 managed and forbidden-name checks, including future changes.
    let mut scratch = vec![];
    if let Some((status, len)) = status {
        encode_response(&mut scratch, status, headers, BodyLength::None, None).map_err(|_| ())?;
        fields.push(Field {
            name: b":status".to_vec(),
            value: status.code().to_string().into_bytes(),
            sensitive: false,
        });
        if let Some(len) = len.filter(|_| !status.is_bodiless()) {
            fields.push(Field {
                name: b"content-length".to_vec(),
                value: len.to_string().into_bytes(),
                sensitive: false,
            });
        }
        if !headers.contains("date") {
            let mut value = Vec::with_capacity(29);
            write_date(&mut value);
            fields.push(Field {
                name: b"date".to_vec(),
                value,
                sensitive: false,
            });
        }
    } else {
        encode_last_chunk(&mut scratch, headers).map_err(|_| ())?;
    }
    for (name, value) in headers.iter() {
        fields.push(Field {
            name: name.to_ascii_lowercase().into_bytes(),
            value: value.into(),
            sensitive: true,
        });
    }
    let bytes = encode(
        if status.is_some() {
            Block::Head
        } else {
            Block::Trailers
        },
        &fields,
    )
    .map_err(|_| ())?;
    if bytes.len() > CHUNK {
        return Err(());
    }
    Ok(bytes)
}
