//! A client for the screen that costs less than the server it drives. It repeats
//! prepared field blocks, reads with few calls and checks each reply.
use super::{Result, CHUNK};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    time::Duration,
};

const FRAME: usize = 16384;
const CREDIT: u32 = 8 << 20;

/// Kind, flags, stream and payload.
type Frame = (u8, u8, u32, Vec<u8>);

pub(super) struct Wire {
    socket: BufReader<TcpStream>,
    out: Vec<u8>,
    first: Vec<u8>,
    later: Vec<u8>,
    upload: usize,
    reply: usize,
    next: u32,
    started: bool,
    window: i64,
    stream_window: i64,
    unread: u32,
}

/// The first block fills the dynamic table, and each later one only refers to it.
fn blocks(shape: &str, fields: usize, upload: usize) -> (Vec<u8>, Vec<u8>) {
    fn literal(out: &mut Vec<u8>, text: &str) {
        out.push(u8::try_from(text.len()).unwrap());
        out.extend(text.bytes());
    }
    let mut first = vec![if upload == 0 { 0x82 } else { 0x83 }, 0x86];
    let mut later = first.clone();
    first.push(0x44);
    literal(&mut first, &format!("/cost/{shape}"));
    first.push(0x41);
    literal(&mut first, "localhost");
    let mut names: Vec<_> = (0..fields)
        .map(|i| (format!("x-{i:02}"), "abcdefghijklmnop".to_owned()))
        .collect();
    if upload != 0 {
        names.push(("content-length".into(), upload.to_string()));
    }
    for (name, value) in &names {
        first.push(0x40);
        literal(&mut first, name);
        literal(&mut first, value);
    }
    // The newest entry has index 62.
    let count = u8::try_from(names.len() + 2).unwrap();
    later.extend((0..count).rev().map(|age| 0x80 | (62 + age)));
    (first, later)
}

impl Wire {
    pub fn open(
        port: u16,
        shape: &str,
        fields: usize,
        upload: usize,
        reply: usize,
    ) -> Result<Self> {
        let socket = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))?;
        socket.set_nodelay(true)?;
        socket.set_read_timeout(Some(Duration::from_secs(10)))?;
        socket.set_write_timeout(Some(Duration::from_secs(10)))?;
        let (first, later) = blocks(shape, fields, upload);
        let mut wire = Self {
            socket: BufReader::with_capacity(4 * FRAME, socket),
            out: b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec(),
            first,
            later,
            upload,
            reply,
            next: 1,
            started: false,
            window: 65535,
            stream_window: 65535,
            unread: 0,
        };
        // No push.
        wire.frame(4, 0, 0, &[0, 2, 0, 0, 0, 0]);
        wire.frame(8, 0, 0, &CREDIT.to_be_bytes());
        wire.flush()?;
        while !wire.started {
            wire.receive()?;
        }
        Ok(wire)
    }

    fn frame(&mut self, kind: u8, flags: u8, stream: u32, payload: &[u8]) {
        let len = u32::try_from(payload.len()).unwrap().to_be_bytes();
        self.out.extend_from_slice(&len[1..]);
        self.out.extend_from_slice(&[kind, flags]);
        self.out.extend_from_slice(&stream.to_be_bytes());
        self.out.extend_from_slice(payload);
    }

    fn flush(&mut self) -> Result<()> {
        self.socket.get_mut().write_all(&self.out)?;
        self.out.clear();
        Ok(())
    }

    /// Send this many requests at once and wait for all replies. Call done for each.
    pub fn batch(&mut self, depth: usize, mut done: impl FnMut()) -> Result<()> {
        let base = self.next;
        // What is left of each reply, and None before its head.
        let mut open = vec![(None, false); depth];
        let mut left = depth;
        for _ in 0..depth {
            let stream = self.next;
            self.next += 2;
            let block = std::mem::take(&mut self.first);
            let block = if block.is_empty() {
                self.later.clone()
            } else {
                block
            };
            self.frame(1, 4 | u8::from(self.upload == 0), stream, &block);
            let mut body = self.upload;
            if body as i64 > self.stream_window {
                return Err("the stream window is smaller than a request".into());
            }
            while body > 0 {
                let n = body.min(FRAME).min(self.window.max(0) as usize);
                if n == 0 {
                    self.flush()?;
                    self.replies(base, &mut open, &mut left, &mut done)?;
                    continue;
                }
                body -= n;
                self.window -= n as i64;
                self.frame(0, u8::from(body == 0), stream, &CHUNK[..n]);
            }
        }
        self.flush()?;
        while left > 0 {
            self.replies(base, &mut open, &mut left, &mut done)?;
        }
        Ok(())
    }

    fn replies(
        &mut self,
        base: u32,
        open: &mut [(Option<usize>, bool)],
        left: &mut usize,
        done: &mut impl FnMut(),
    ) -> Result<()> {
        let Some((kind, flags, stream, payload)) = self.receive()? else {
            return Ok(());
        };
        let index = stream.checked_sub(base).ok_or("a reply to an old stream")? as usize / 2;
        let (body, ended) = open.get_mut(index).ok_or("a reply to no request")?;
        if *ended || stream % 2 == 0 {
            return Err("a frame after the end of its stream".into());
        }
        if kind == 1 {
            // A size update of the table can precede the static entry of 200.
            let field = payload.iter().find(|byte| **byte & 0xe0 != 0x20);
            if body.is_some() || flags & 4 == 0 || field != Some(&0x88) {
                return Err("not one complete head with status 200".into());
            }
            *body = Some(self.reply);
        } else {
            let rest = body.as_mut().ok_or("data before the head")?;
            *rest = rest.checked_sub(payload.len()).ok_or("long body")?;
            if payload != CHUNK[..payload.len()] {
                return Err("wrong body bytes".into());
            }
        }
        if flags & 1 != 0 {
            if *body != Some(0) {
                return Err("short body".into());
            }
            *ended = true;
            *left -= 1;
            done();
        }
        Ok(())
    }

    /// Read one frame. Returns only what belongs to a reply.
    fn receive(&mut self) -> Result<Option<Frame>> {
        let mut head = [0; 9];
        self.socket.read_exact(&mut head)?;
        let len = u32::from_be_bytes([0, head[0], head[1], head[2]]) as usize;
        if len > FRAME {
            return Err("oversized frame".into());
        }
        let (kind, flags) = (head[3], head[4]);
        let stream = u32::from_be_bytes(head[5..].try_into()?);
        let mut payload = vec![0; len];
        self.socket.read_exact(&mut payload)?;
        let number = |bytes: &[u8]| -> Result<u32> { Ok(u32::from_be_bytes(bytes.try_into()?)) };
        match kind {
            // Neither fixture pads or gives a priority.
            0 if flags & 8 == 0 => {
                self.unread += len as u32;
                if self.unread >= CREDIT / 2 {
                    let credit = std::mem::take(&mut self.unread).to_be_bytes();
                    self.frame(8, 0, 0, &credit);
                }
                return Ok(Some((kind, flags, stream, payload)));
            }
            1 if flags & 0x28 == 0 => return Ok(Some((kind, flags, stream, payload))),
            4 if flags & 1 == 0 => {
                for setting in payload.chunks(6) {
                    let value = number(setting.get(2..).ok_or("short setting")?)?;
                    match setting[1] {
                        1 if value < 4096 => return Err("small field table".into()),
                        3 if value < 100 => return Err("too few streams".into()),
                        4 => self.stream_window = value.into(),
                        _ => (),
                    }
                }
                self.started = true;
                self.frame(4, 1, 0, &[]);
            }
            4 => (),
            6 if flags & 1 == 0 => self.frame(6, 1, 0, &payload),
            // Only the connection runs short, since each stream starts with enough.
            8 if stream == 0 => self.window += i64::from(number(&payload)?),
            8 => (),
            _ => return Err(format!("unexpected frame {kind} with flags {flags}").into()),
        }
        if self.socket.buffer().is_empty() {
            self.flush()?;
        }
        Ok(None)
    }

    /// Whether the server has sent nothing more and still listens.
    pub fn is_quiet(&mut self) -> Result<bool> {
        self.socket.get_ref().set_nonblocking(true)?;
        let quiet = loop {
            match self.socket.fill_buf() {
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break true,
                Ok([]) => break false,
                Ok(_) => (),
                Err(e) => return Err(e.into()),
            }
            self.socket.get_ref().set_nonblocking(false)?;
            if self.receive()?.is_some() {
                break false;
            }
            self.socket.get_ref().set_nonblocking(true)?;
        };
        self.socket.get_ref().set_nonblocking(false)?;
        Ok(quiet)
    }
}

#[test]
fn later_blocks_name_the_entries_of_the_first() {
    let (first, later) = blocks("get1", 1, 0);
    assert!(first.starts_with(b"\x82\x86\x44\x0a/cost/get1\x41\x09localhost\x40\x04x-00\x10"));
    assert_eq!(later, [0x82, 0x86, 0x80 | 64, 0x80 | 63, 0x80 | 62]);
    assert_eq!(blocks("post16k", 1, FRAME).1.len(), 6);
    assert_eq!(blocks("get30", 30, 0).1[2], 0x80 | 93);
}
