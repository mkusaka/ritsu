//! Validated request streams and response HEADERS, without transport.
mod check;
mod join;
mod length;
#[cfg(test)]
mod tests;

use super::{
    frame,
    qpack::{self, Block, Error as PackError, Field},
    Error,
};
use crate::{
    encode::is_forbidden_trailer, h2::hpack::bounds::charge, is_token, valid_host, valid_target,
    Headers, Method,
};
use check::Slots;
use join::Sections;
use std::str::from_utf8;

pub use crate::h2::streams::{Fields, Request};
pub use join::{Read, Receiver};

struct Wire;

impl Sections for Wire {
    type Output = Fields;

    fn decode(trailers: bool, bytes: &[u8]) -> Result<Vec<Field>, PackError> {
        qpack::decode(
            if trailers {
                Block::Trailers
            } else {
                Block::Head
            },
            bytes,
        )
    }

    fn project(trailers: bool, list: &[Field], slots: Slots<'_>) -> Option<Fields> {
        let mut headers = Headers::new();
        let mut cookie: Option<Vec<u8>> = None;
        for f in list {
            if f.name.starts_with(b":") {
                continue;
            }
            if trailers && is_forbidden_trailer(&f.name) {
                return None;
            }
            let name = from_utf8(&f.name).ok()?;
            if name == "cookie" {
                if let Some(v) = &mut cookie {
                    v.extend_from_slice(b"; ");
                    v.extend_from_slice(&f.value);
                } else {
                    cookie = Some(f.value.clone());
                }
            } else {
                headers.append(name, &f.value).ok()?;
            }
            if f.sensitive {
                headers.mark_sensitive(name);
            }
        }
        if let Some(v) = cookie {
            headers.append("cookie", v).ok()?;
        }
        if trailers {
            return Some(Fields::Trailers(headers));
        }
        let method = Method::parse(from_utf8(slots.method?).ok()?)?;
        let authority = slots.authority.or(slots.host)?;
        let scheme = slots.scheme?;
        let target = from_utf8(slots.path?).ok()?;
        if !valid_host(authority) || !valid_target(&method, target) {
            return None;
        }
        Some(Fields::Head(Request {
            method,
            scheme: from_utf8(scheme).ok()?.to_owned(),
            authority: from_utf8(authority).ok()?.to_owned(),
            target: target.to_owned(),
            headers,
            content_length: slots.length,
        }))
    }
}

impl Receiver {
    /// Read one frame. Retain the whole prefix on `Ok(None)`. A head is
    /// provisional until `finish` grants delivery; errors are terminal.
    pub fn receive<'a>(&mut self, input: &'a [u8]) -> Read<'a, Fields> {
        self.step::<Wire>(input)
    }
}

/// Encode a response HEADERS frame. Supply exactly one leading `:status` for
/// a head, none for trailers. Mark sensitive values before calling. The
/// sender still owns response ordering and agreement with the actual body.
pub fn response(kind: Block, fields: &[Field], peer_limit: Option<u64>) -> Result<Vec<u8>, Error> {
    let trailers = matches!(kind, Block::Trailers);
    let mut size = 0;
    let mut length = None;
    if !trailers && fields.is_empty() {
        return Err(Error::Message);
    }
    for (i, f) in fields.iter().enumerate() {
        let n = f.name.as_slice();
        let v = f.value.as_slice();
        size = charge(size, i, n.len(), v.len(), kind.limit()).ok_or(Error::ExcessiveLoad)?;
        if peer_limit.is_some_and(|cap| size as u64 > cap) {
            return Err(Error::ExcessiveLoad);
        }
        if !trailers && i == 0 {
            if n != b":status"
                || !matches!(v, [b'1'..=b'5', b'0'..=b'9', b'0'..=b'9'])
                || v == b"101"
            {
                return Err(Error::Message);
            }
            continue;
        }
        if !is_token(n)
            || !check::clean_bytes(n, true)
            || !check::clean_bytes(v, false)
            || check::connection(n)
            || n == b"te"
            || (trailers && is_forbidden_trailer(n))
        {
            return Err(Error::Message);
        }
        if n == b"content-length" {
            if fields[0].value.starts_with(b"1") || fields[0].value == b"204" {
                return Err(Error::Message);
            }
            length = Some(length::length(v, length).ok_or(Error::Message)?);
        }
    }
    let bytes = qpack::encode(kind, fields).map_err(|_| Error::ExcessiveLoad)?;
    frame::encode(1, &bytes)
}
