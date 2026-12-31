//! Validate decoded request fields before publishing anything to the owner.
use super::{hpack, Error};
use crate::{
    encode::is_forbidden_trailer, framing, headers::trim, valid_host, valid_target, Headers, Method,
};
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
    /// Original URI scheme.
    pub scheme: String,
    /// Authority, falling back to Host when the pseudo-field is absent.
    pub authority: String,
    /// Undecoded path and query or OPTIONS asterisk.
    pub target: String,
    /// Regular fields, with Cookie crumbs joined and sensitivity preserved.
    pub headers: Headers,
    /// Declared number of unpadded content octets, if present.
    pub content_length: Option<u64>,
}

pub(super) fn decode(
    decoder: &mut hpack::Decoder,
    bytes: &[u8],
    trailers: bool,
) -> Result<(Option<Fields>, Option<u64>), Error> {
    let kind = if trailers {
        hpack::Block::Trailers
    } else {
        hpack::Block::Head
    };
    let list = decoder.decode(kind, bytes).map_err(|e| match e {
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
    let mut headers = Headers::new();
    let mut cookie: Option<Vec<u8>> = None;
    let mut regular = trailers;
    for f in list {
        let name = std::str::from_utf8(&f.name).map_err(|_| Protocol)?;
        let value = f.value;
        if name.bytes().any(|b| b.is_ascii_uppercase()) || trim(&value) != value {
            return Err(Protocol);
        }
        if name.starts_with(':') {
            if regular || !value.iter().copied().all(framing::is_text) {
                return Err(Protocol);
            }
            let slot = match name {
                ":method" => &mut method,
                ":scheme" => &mut scheme,
                ":authority" => &mut authority,
                ":path" => &mut path,
                _ => return Err(Protocol),
            };
            if slot
                .replace(String::from_utf8(value).map_err(|_| Protocol)?)
                .is_some()
            {
                return Err(Protocol);
            }
            continue;
        }
        regular = true;
        match name {
            "connection" | "proxy-connection" | "keep-alive" | "transfer-encoding" | "upgrade" => {
                return Err(Protocol)
            }
            _ if trailers && is_forbidden_trailer(name.as_bytes()) => return Err(Protocol),
            "te" if !value.eq_ignore_ascii_case(b"trailers") => return Err(Protocol),
            "host" => {
                let text = std::str::from_utf8(&value).map_err(|_| Protocol)?;
                if host.replace(text.to_owned()).is_some() {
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
            "cookie" => {
                if !value.iter().copied().all(framing::is_text) {
                    return Err(Protocol);
                }
                if let Some(crumbs) = &mut cookie {
                    crumbs.extend_from_slice(b"; ");
                    crumbs.extend_from_slice(&value);
                } else {
                    cookie = Some(value);
                }
                continue;
            }
            _ => (),
        }
        // The packed writer checks token syntax and text before publishing.
        headers.append(name, value).map_err(|_| Protocol)?;
        if f.sensitive {
            headers.mark_sensitive(name);
        }
    }
    if let Some(value) = cookie {
        headers.append("cookie", value).map_err(|_| Protocol)?;
    }
    if trailers {
        return Ok((Some(Fields::Trailers(headers)), None));
    }
    let method = Method::parse(&method.ok_or(Protocol)?).ok_or(Protocol)?;
    if let (Some(a), Some(h)) = (&authority, &host) {
        if !a.eq_ignore_ascii_case(h) {
            return Err(Protocol);
        }
    }
    if method == Method::Connect {
        let target = authority.ok_or(Protocol)?;
        if scheme.is_some()
            || path.is_some()
            || !valid_target(&method, &target)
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
        || !valid_target(&method, &target)
    {
        return Err(Protocol);
    }
    let request = Request {
        method,
        scheme,
        authority,
        target,
        headers,
        content_length: length,
    };
    Ok((Some(Fields::Head(request)), length))
}
