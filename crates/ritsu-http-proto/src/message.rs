//! Message heads and their small component types.
#[cfg(not(ritsu_http_core_only))]
use super::{
    headers::is_token,
    parse::{valid_host, Framing},
    Headers,
};
#[cfg(feature = "alloc")]
use alloc::{borrow::ToOwned, boxed::Box, format, string::String};
#[cfg(not(ritsu_http_core_only))]
use core::fmt;

/// A request method. Names are case-sensitive.
#[cfg(not(ritsu_http_core_only))]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Method {
    /// GET
    Get,
    /// HEAD
    Head,
    /// POST
    Post,
    /// PUT
    Put,
    /// DELETE
    Delete,
    /// CONNECT
    Connect,
    /// OPTIONS
    Options,
    /// TRACE
    Trace,
    /// PATCH
    Patch,
    /// Any other valid token. Build it with [Method::parse].
    Other(ExtensionMethod),
}

/// The validated name of a method without its own variant.
#[cfg(not(ritsu_http_core_only))]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExtensionMethod(Box<str>);

#[cfg(not(ritsu_http_core_only))]
impl Method {
    /// Recognize a method, or return None if it is not a token.
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "GET" => Self::Get,
            "HEAD" => Self::Head,
            "POST" => Self::Post,
            "PUT" => Self::Put,
            "DELETE" => Self::Delete,
            "CONNECT" => Self::Connect,
            "OPTIONS" => Self::Options,
            "TRACE" => Self::Trace,
            "PATCH" => Self::Patch,
            _ if is_token(name.as_bytes()) => Self::Other(ExtensionMethod(name.into())),
            _ => return None,
        })
    }

    /// The name on the wire.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Get => "GET",
            Self::Head => "HEAD",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
            Self::Connect => "CONNECT",
            Self::Options => "OPTIONS",
            Self::Trace => "TRACE",
            Self::Patch => "PATCH",
            Self::Other(name) => &name.0,
        }
    }

    /// True if repeating the request has the effect of sending it once.
    /// Extension methods are assumed not to be idempotent.
    pub fn is_idempotent(&self) -> bool {
        matches!(
            self,
            Self::Get | Self::Head | Self::Put | Self::Delete | Self::Options | Self::Trace
        )
    }
}

/// Protocol version of a received message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Version {
    /// HTTP/1.0
    Http10,
    /// HTTP/1.1, also used for any later minor version.
    Http11,
}

/// A status code from 100 to 599.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Status(u16);

macro_rules! statuses {
    ($($name:ident $code:literal $reason:literal),* $(,)?) => {
        impl Status {
            $(#[doc = concat!(stringify!($code), " ", $reason)]
            pub const $name: Self = Self($code);)*

            /// The standard phrase, or an empty string for other codes.
            pub fn reason(self) -> &'static str {
                match self.0 {
                    $($code => $reason,)*
                    _ => "",
                }
            }
        }
    };
}
statuses! {
    CONTINUE 100 "Continue",
    SWITCHING_PROTOCOLS 101 "Switching Protocols",
    OK 200 "OK",
    CREATED 201 "Created",
    ACCEPTED 202 "Accepted",
    NO_CONTENT 204 "No Content",
    RESET_CONTENT 205 "Reset Content",
    PARTIAL_CONTENT 206 "Partial Content",
    MOVED_PERMANENTLY 301 "Moved Permanently",
    FOUND 302 "Found",
    SEE_OTHER 303 "See Other",
    NOT_MODIFIED 304 "Not Modified",
    TEMPORARY_REDIRECT 307 "Temporary Redirect",
    PERMANENT_REDIRECT 308 "Permanent Redirect",
    BAD_REQUEST 400 "Bad Request",
    UNAUTHORIZED 401 "Unauthorized",
    FORBIDDEN 403 "Forbidden",
    NOT_FOUND 404 "Not Found",
    METHOD_NOT_ALLOWED 405 "Method Not Allowed",
    REQUEST_TIMEOUT 408 "Request Timeout",
    NOT_ACCEPTABLE 406 "Not Acceptable",
    CONFLICT 409 "Conflict",
    GONE 410 "Gone",
    LENGTH_REQUIRED 411 "Length Required",
    PRECONDITION_FAILED 412 "Precondition Failed",
    CONTENT_TOO_LARGE 413 "Content Too Large",
    URI_TOO_LONG 414 "URI Too Long",
    UNSUPPORTED_MEDIA_TYPE 415 "Unsupported Media Type",
    RANGE_NOT_SATISFIABLE 416 "Range Not Satisfiable",
    EXPECTATION_FAILED 417 "Expectation Failed",
    MISDIRECTED_REQUEST 421 "Misdirected Request",
    UNPROCESSABLE_CONTENT 422 "Unprocessable Content",
    UPGRADE_REQUIRED 426 "Upgrade Required",
    PRECONDITION_REQUIRED 428 "Precondition Required",
    TOO_MANY_REQUESTS 429 "Too Many Requests",
    HEADER_FIELDS_TOO_LARGE 431 "Request Header Fields Too Large",
    INTERNAL_SERVER_ERROR 500 "Internal Server Error",
    NOT_IMPLEMENTED 501 "Not Implemented",
    BAD_GATEWAY 502 "Bad Gateway",
    SERVICE_UNAVAILABLE 503 "Service Unavailable",
    GATEWAY_TIMEOUT 504 "Gateway Timeout",
    VERSION_NOT_SUPPORTED 505 "HTTP Version Not Supported",
    INSUFFICIENT_STORAGE 507 "Insufficient Storage",
}

impl Status {
    /// Accept codes from 100 to 599.
    pub const fn new(code: u16) -> Option<Self> {
        match code {
            100..=599 => Some(Self(code)),
            _ => None,
        }
    }

    /// A status from a literal, for codes without a constant.
    ///
    /// ```
    /// use ritsu_http_proto::Status;
    /// const TEAPOT: Status = Status::from_static(418);
    /// ```
    ///
    /// # Panics
    /// Panics if the code is not from 100 to 599. In a constant, this is a
    /// compile error.
    #[expect(
        clippy::panic,
        reason = "panicking convenience constructor; wire status parsing uses the fallible Status::new"
    )]
    pub const fn from_static(code: u16) -> Self {
        match Self::new(code) {
            Some(status) => status,
            None => panic!("a status code is from 100 to 599"),
        }
    }

    /// The code as sent. It always has three digits.
    #[cfg(not(ritsu_http_core_only))]
    pub(super) fn digits(self) -> [u8; 3] {
        [self.0 / 100, self.0 / 10 % 10, self.0 % 10].map(|digit| b'0' + digit as u8)
    }

    /// The numeric code.
    pub fn code(self) -> u16 {
        self.0
    }

    /// True for 1xx codes, which precede the final response.
    pub fn is_informational(self) -> bool {
        self.0 < 200
    }

    /// True if the status alone ends HTTP/1.1 framing at the headers
    /// (1xx, 204 or 304). A 205 still needs framing for its empty content.
    pub fn is_bodiless(self) -> bool {
        self.is_informational() || matches!(self.0, 204 | 304)
    }
}

/// The request line and header fields of a received request.
///
/// Debug output leaves out the query of the target and the values that
/// [Headers] hides. The path is shown, so do not log it if it can contain a
/// secret.
#[cfg(not(ritsu_http_core_only))]
#[derive(Clone, PartialEq, Eq)]
pub struct RequestHead {
    /// Request method.
    pub method: Method,
    /// Target exactly as received: a path with query, an absolute URI, an
    /// authority for CONNECT, or an asterisk for OPTIONS.
    pub target: String,
    /// Version announced by the peer.
    pub version: Version,
    /// Fields in wire order.
    pub headers: Headers,
    /// How the body following this head is delimited.
    pub framing: Framing,
}

/// A target or URL for Debug output. Tokens are often in a query.
#[cfg(not(ritsu_http_core_only))]
pub fn without_query(url: &str) -> String {
    match url.split_once('?') {
        Some((shown, _)) => format!("{shown}?<redacted>"),
        None => url.to_owned(),
    }
}

#[cfg(not(ritsu_http_core_only))]
impl fmt::Debug for RequestHead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RequestHead")
            .field("method", &self.method)
            .field("target", &without_query(&self.target))
            .field("version", &self.version)
            .field("headers", &self.headers)
            .field("framing", &self.framing)
            .finish()
    }
}

#[cfg(not(ritsu_http_core_only))]
impl RequestHead {
    /// The target without scheme, authority and query. Use this and not
    /// [target](Self::target) to choose or refuse a resource, because a client
    /// may send a whole URI.
    ///
    /// Nothing else is changed. Percent encoding, dot segments and doubled
    /// slashes stay as they were sent, so `/a`, `/%61`, `//a` and `/b/../a` are
    /// four paths. Choose from known paths and refuse all others. A rule that
    /// only refuses some paths misses their other spellings. After decoding a
    /// segment, check the result, since it can hold a slash or two dots.
    ///
    /// Without a path in the target this is `/`. For `OPTIONS *` it is `*`, and
    /// for CONNECT the host with its port.
    pub fn path(&self) -> &str {
        target_path(&self.target)
    }

    /// The part of the target after the first question mark.
    pub fn query(&self) -> Option<&str> {
        self.target.split_once('?').map(|(_, query)| query)
    }

    /// True if the peer allows another request on the same connection.
    pub fn wants_keep_alive(&self) -> bool {
        wants_keep_alive(self.version, &self.headers)
    }

    /// True if the client offers to switch to this protocol.
    pub fn offers_upgrade(&self, protocol: &str) -> bool {
        self.version == Version::Http11
            && self.headers.has_token("connection", "upgrade")
            && self.headers.has_token("upgrade", protocol)
    }
}

/// The status line and header fields of a received response. Debug output
/// leaves out the values that [Headers] hides.
#[cfg(not(ritsu_http_core_only))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseHead {
    /// Status code.
    pub status: Status,
    /// Version announced by the peer.
    pub version: Version,
    /// Fields in wire order.
    pub headers: Headers,
}

#[cfg(not(ritsu_http_core_only))]
impl ResponseHead {
    /// True if the peer allows another request on the same connection.
    /// The framing of the body can still require closing it.
    pub fn wants_keep_alive(&self) -> bool {
        wants_keep_alive(self.version, &self.headers)
    }
}

#[cfg(not(ritsu_http_core_only))]
fn wants_keep_alive(version: Version, headers: &Headers) -> bool {
    !headers.has_token("connection", "close")
        && (version == Version::Http11 || headers.has_token("connection", "keep-alive"))
}

/// Split an absolute URI into its authority and the rest.
pub fn split_absolute(target: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = target.split_once("://")?;
    let mut bytes = scheme.bytes();
    let valid = bytes.next().is_some_and(|b| b.is_ascii_alphabetic())
        && bytes.all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b));
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    valid.then(|| rest.split_at(end))
}

/// The path of a target in any form, without its query and otherwise as sent.
#[expect(
    clippy::string_slice,
    reason = "str::find returns a character boundary or the slice uses target.len()"
)]
pub fn target_path(target: &str) -> &str {
    let target = split_absolute(target).map_or(target, |(_, path)| path);
    let end = target.find('?').unwrap_or(target.len());
    match &target[..end] {
        "" => "/",
        path => path,
    }
}

/// Each target form belongs to particular methods.
#[cfg(not(ritsu_http_core_only))]
pub fn valid_target(method: &Method, target: &str) -> bool {
    if !target.bytes().all(|b| b.is_ascii_graphic() && b != b'#') {
        return false;
    }
    if *method == Method::Connect {
        let port = target.rsplit_once(':').map_or("", |(_, port)| port);
        return !port.is_empty() && !target.starts_with(':') && valid_host(target.as_bytes());
    }
    if target == "*" {
        return *method == Method::Options;
    }
    target.starts_with('/')
        || split_absolute(target)
            .is_some_and(|(host, _)| !host.is_empty() && valid_host(host.as_bytes()))
}
