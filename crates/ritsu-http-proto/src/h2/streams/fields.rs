//! Validate decoded request fields before publishing anything to the owner.
use super::{hpack, Error};
use crate::{
    encode::is_forbidden_trailer, framing, headers::trim, valid_host, valid_target, Headers, Method,
};
use alloc::boxed::Box;
use core::str;
use Error::Protocol;

/// Validated fields returned only for an admitted request or final trailers.
pub enum Fields {
    /// Initial fields paired with `Action::Open`.
    Head(Request),
    /// Final ordinary fields paired with `Action::Trailers`.
    Trailers(Headers),
}

/// An HTTP/2 request without synthetic HTTP/1 framing. Intentionally no
/// Debug implementation: targets and pseudo-fields can contain secrets.
pub struct Request {
    /// Case-sensitive HTTP method, never CONNECT.
    pub method: Method,
    headers: Headers,
    scheme_end: usize,
    authority_end: usize,
    /// Declared number of unpadded content octets, if present.
    pub content_length: Option<u64>,
}

impl Request {
    pub(crate) fn new(
        method: Method,
        uri: [&str; 3],
        mut headers: Headers,
        content_length: Option<u64>,
    ) -> Self {
        headers.store_uri(uri);
        Self {
            method,
            headers,
            scheme_end: uri[0].len(),
            authority_end: uri[0].len() + uri[1].len(),
            content_length,
        }
    }

    /// Regular fields, with Cookie crumbs joined and sensitivity preserved.
    pub fn headers(&self) -> &Headers {
        &self.headers
    }

    /// Original URI scheme.
    #[expect(
        clippy::string_slice,
        reason = "Request::new stores the length of the first complete UTF-8 component"
    )]
    pub fn scheme(&self) -> &str {
        &self.headers.uri()[..self.scheme_end]
    }

    /// Authority, falling back to Host when the pseudo-field is absent.
    #[expect(
        clippy::string_slice,
        reason = "Request::new stores the two ends of complete UTF-8 components"
    )]
    pub fn authority(&self) -> &str {
        &self.headers.uri()[self.scheme_end..self.authority_end]
    }

    /// Undecoded path and query or OPTIONS asterisk.
    #[expect(
        clippy::string_slice,
        reason = "Request::new stores the end of the first two complete UTF-8 components"
    )]
    pub fn target(&self) -> &str {
        &self.headers.uri()[self.authority_end..]
    }
}

pub(super) fn decode(
    decoder: &mut super::Decoder,
    bytes: &[u8],
    trailers: bool,
) -> Result<(Option<Fields>, Option<u64>), Error> {
    let kind = if trailers {
        hpack::Block::Trailers
    } else {
        hpack::Block::Head
    };
    let decoder = decoder.get_or_insert_with(Box::default);
    let list = decoder.packed(kind, bytes).map_err(|e| match e {
        hpack::Error::Compression => Error::Compression,
        hpack::Error::Limit => Error::EnhanceYourCalm,
    })?;
    // Do not stop HPACK on a field error. The whole block has been decoded.
    let mut method = None;
    let mut scheme = None;
    let mut authority = None;
    let mut path = None;
    let mut host = None;
    let mut length = None;
    let mut cookies = 0;
    let mut first = 0;
    for i in 0..list.len() {
        let (raw, value, _) = list.get(i);
        let name = str::from_utf8(raw).map_err(|_| Protocol)?;
        if name.bytes().any(|b| b.is_ascii_uppercase()) || trim(value) != value {
            return Err(Protocol);
        }
        if name.starts_with(':') {
            if trailers || i != first || !value.iter().copied().all(framing::is_text) {
                return Err(Protocol);
            }
            first += 1;
            let slot = match name {
                ":method" => &mut method,
                ":scheme" => &mut scheme,
                ":authority" => &mut authority,
                ":path" => &mut path,
                _ => return Err(Protocol),
            };
            if slot
                .replace(str::from_utf8(value).map_err(|_| Protocol)?)
                .is_some()
            {
                return Err(Protocol);
            }
            continue;
        }
        match name {
            "connection" | "proxy-connection" | "keep-alive" | "transfer-encoding" | "upgrade" => {
                return Err(Protocol)
            }
            _ if trailers && is_forbidden_trailer(name.as_bytes()) => return Err(Protocol),
            "te" if !value.eq_ignore_ascii_case(b"trailers") => return Err(Protocol),
            "host" => {
                let text = str::from_utf8(value).map_err(|_| Protocol)?;
                if host.replace(text).is_some() {
                    return Err(Protocol);
                }
            }
            "content-length" => {
                for part in value.split(|&b| b == b',') {
                    let n = framing::number(trim(part), 10).ok_or(Protocol)?;
                    if !framing::consistent(length, n) {
                        return Err(Protocol);
                    }
                    length = Some(n);
                }
            }
            "cookie" => cookies += 1,
            _ => (),
        }
    }
    let uri = [
        scheme.unwrap_or_default(),
        authority.or(host).unwrap_or_default(),
        path.unwrap_or_default(),
    ];
    let headers = Headers::from_hpack(list, first, cookies, uri.iter().map(|s| s.len()).sum())
        .map_err(|_| Protocol)?;
    if trailers {
        return Ok((Some(Fields::Trailers(headers)), None));
    }
    let method = Method::parse(method.ok_or(Protocol)?).ok_or(Protocol)?;
    if let (Some(a), Some(h)) = (authority, host) {
        if !a.eq_ignore_ascii_case(h) {
            return Err(Protocol);
        }
    }
    if method == Method::Connect {
        let target = authority.ok_or(Protocol)?;
        if scheme.is_some()
            || path.is_some()
            || !valid_target(&method, target)
            || !target.as_bytes().last().is_some_and(u8::is_ascii_digit)
        {
            return Err(Protocol);
        }
        return Ok((None, length));
    }
    let authority = authority.or(host).ok_or(Protocol)?;
    let scheme = scheme.ok_or(Protocol)?;
    let target = path.ok_or(Protocol)?;
    if authority.is_empty()
        || authority.starts_with(':')
        || !valid_host(authority.as_bytes())
        || !scheme
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
        || !scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
        || !(target.starts_with('/') || target == "*")
        || !valid_target(&method, target)
    {
        return Err(Protocol);
    }
    let request = Request::new(method, uri, headers, length);
    Ok((Some(Fields::Head(request)), length))
}
