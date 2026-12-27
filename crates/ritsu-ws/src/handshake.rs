//! The opening handshake, without I/O.
//!
//! A server passes the parsed request to [`ServerOptions::respond`]. This fits
//! behind any HTTP/1.1 parser. [`RequestReader`] serves programs without one.
//! A client sends [`ClientHandshake::request`] and feeds it the response.
//!
//! No extension is ever offered or accepted.
use crate::head::{is_target, is_token, is_value, shown, without_query, Fields, HeadReader};
use base64::{engine::general_purpose::STANDARD, Engine};
use sha1::{Digest, Sha1};
use std::{fmt, io, net::Ipv6Addr};

pub use crate::head::HeadError;

/// The value of `Sec-WebSocket-Accept` for a `Sec-WebSocket-Key`.
pub fn accept_key(key: &str) -> String {
    let mut hash = Sha1::new();
    hash.update(key.as_bytes());
    hash.update(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    STANDARD.encode(hash.finalize())
}

/// The parsed head of a request. The caller has checked that it is HTTP/1.1.
///
/// Debug output hides the query and the values of `Authorization`,
/// `Proxy-Authorization`, `Cookie` and `Set-Cookie`. The same holds for the other
/// types here that contain header fields.
#[derive(Clone)]
pub struct UpgradeRequest<'a> {
    method: &'a str,
    target: &'a str,
    headers: Vec<(&'a str, &'a [u8])>,
}

impl fmt::Debug for UpgradeRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UpgradeRequest")
            .field("method", &self.method)
            .field("target", &without_query(self.target))
            .field("headers", &shown(self.headers.iter().copied(), &[]))
            .finish()
    }
}

impl<'a> UpgradeRequest<'a> {
    /// Header names are compared without case. Values carry no surrounding
    /// whitespace. Repeated headers are separate entries.
    pub fn new(
        method: &'a str,
        target: &'a str,
        headers: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    ) -> Self {
        Self {
            method,
            target,
            headers: headers.into_iter().collect(),
        }
    }
    /// The method, in its original case.
    pub fn method(&self) -> &'a str {
        self.method
    }
    /// The request target.
    pub fn target(&self) -> &'a str {
        self.target
    }
    /// Every header in order.
    pub fn headers(&self) -> impl Iterator<Item = (&'a str, &'a [u8])> + '_ {
        self.headers.iter().copied()
    }
    /// All values of one header, in order.
    pub fn header<'s>(&'s self, name: &'s str) -> impl Iterator<Item = &'a [u8]> + 's {
        self.headers
            .iter()
            .filter(move |(found, _)| found.eq_ignore_ascii_case(name))
            .map(|(_, value)| *value)
    }

    /// The value of a header that must not be repeated.
    fn single(&self, name: &'static str) -> Result<Option<&'a str>, Rejection> {
        let mut values = self.header(name);
        match (values.next(), values.next()) {
            (None, _) => Ok(None),
            (Some(value), None) => std::str::from_utf8(value)
                .map(Some)
                .map_err(|_| Rejection::Header(name)),
            _ => Err(Rejection::Header(name)),
        }
    }
}

/// Elements of a comma separated list over all values. Empty ones are skipped.
fn list<'a>(
    values: impl Iterator<Item = &'a [u8]>,
) -> impl Iterator<Item = Result<&'a str, std::str::Utf8Error>> {
    values
        .flat_map(|value| value.split(|b| *b == b','))
        .map(<[u8]>::trim_ascii)
        .filter(|item| !item.is_empty())
        .map(std::str::from_utf8)
}

fn contains<'a>(values: impl Iterator<Item = &'a [u8]>, token: &str) -> bool {
    list(values).any(|item| item.is_ok_and(|item| item.eq_ignore_ascii_case(token)))
}

type OriginHook = dyn Fn(Option<&str>, &UpgradeRequest<'_>) -> bool + Send + Sync;

/// The scheme of the pages that a server belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    /// Pages loaded without TLS, for `ws` connections.
    Http,
    /// Pages loaded over TLS, for `wss` connections.
    Https,
}

impl Scheme {
    /// Split an origin into its scheme and authority.
    fn split(origin: &str) -> Option<(Self, &str)> {
        let (scheme, authority) = origin.split_once("://")?;
        if scheme.eq_ignore_ascii_case("http") {
            Some((Self::Http, authority))
        } else if scheme.eq_ignore_ascii_case("https") {
            Some((Self::Https, authority))
        } else {
            None
        }
    }
    fn port(self) -> &'static str {
        match self {
            Self::Http => "80",
            Self::Https => "443",
        }
    }
}

/// Split off a port. An IPv6 address keeps its brackets.
fn split_port(authority: &str) -> (&str, Option<&str>) {
    match authority.rsplit_once(':') {
        Some((host, port)) if !port.contains(']') => (host, Some(port)),
        _ => (authority, None),
    }
}

/// Whether both name the same host and port under this scheme.
fn same_authority(scheme: Scheme, a: &str, b: &str) -> bool {
    let ((a, a_port), (b, b_port)) = (split_port(a), split_port(b));
    let default = scheme.port();
    a.eq_ignore_ascii_case(b) && a_port.unwrap_or(default) == b_port.unwrap_or(default)
}

/// Which web pages may connect. Browsers send cookies along with a WebSocket
/// request from any site, so a server that relies on cookies must check this.
#[derive(Default)]
pub enum OriginPolicy {
    /// Accept requests without an origin, and `http` or `https` origins whose
    /// host and port equal the `Host` header. A proxy that rewrites `Host` breaks
    /// this comparison.
    ///
    /// This alone does not stop DNS rebinding, where the name of a hostile page
    /// resolves to this server and both headers agree. Set
    /// [`ServerOptions::hosts`] as well, above all for servers on loopback or a
    /// private network. It also accepts a page loaded over plain HTTP. Use
    /// [`Self::SameOrigin`] to refuse those.
    #[default]
    SameHost,
    /// Like [`Self::SameHost`], but the origin must have this scheme. Use
    /// [`Scheme::Https`] if clients reach the server over TLS, also when a proxy
    /// terminates it.
    SameOrigin(Scheme),
    /// Accept every origin.
    Any,
    /// Decide with a function of the origin and the request.
    Custom(Box<OriginHook>),
}

impl OriginPolicy {
    fn allows(&self, origin: Option<&str>, host: &str, request: &UpgradeRequest<'_>) -> bool {
        match self {
            Self::Any => true,
            Self::Custom(check) => check(origin, request),
            Self::SameHost | Self::SameOrigin(_) => origin.is_none_or(|origin| {
                Scheme::split(origin).is_some_and(|(scheme, authority)| {
                    let expected = match self {
                        Self::SameOrigin(expected) => scheme == *expected,
                        _ => true,
                    };
                    expected && same_authority(scheme, authority, host)
                })
            }),
        }
    }
}

impl fmt::Debug for OriginPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::SameHost => "SameHost",
            Self::SameOrigin(Scheme::Http) => "SameOrigin(Http)",
            Self::SameOrigin(Scheme::Https) => "SameOrigin(Https)",
            Self::Any => "Any",
            Self::Custom(_) => "Custom(..)",
        })
    }
}

/// How a server answers an upgrade request.
#[derive(Debug, Default)]
pub struct ServerOptions {
    /// Which origins may connect. [`OriginPolicy::SameHost`] by default.
    pub origin: OriginPolicy,
    /// Names under which clients reach this server, such as `chat.example` or
    /// `localhost`. Requests for others are refused, which stops DNS rebinding.
    /// An entry without a port matches every port. Empty, the default, accepts
    /// every name.
    pub hosts: Vec<String>,
    /// Supported subprotocols, most preferred first. Each must be a token.
    pub protocols: Vec<String>,
}

/// An accepted upgrade. Send it, then switch to frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upgrade {
    /// The selected subprotocol, if the client offered a supported one.
    pub protocol: Option<String>,
    accept: String,
}

impl Upgrade {
    /// Always 101.
    pub fn status(&self) -> u16 {
        101
    }
    /// The complete list of response headers.
    pub fn headers(&self) -> Vec<(&'static str, String)> {
        let mut headers = vec![
            ("Upgrade", "websocket".to_owned()),
            ("Connection", "Upgrade".to_owned()),
            ("Sec-WebSocket-Accept", self.accept.clone()),
        ];
        if let Some(protocol) = &self.protocol {
            headers.push(("Sec-WebSocket-Protocol", protocol.clone()));
        }
        headers
    }
    /// The response head as sent on the wire.
    pub fn to_bytes(&self) -> Vec<u8> {
        response("101 Switching Protocols", &self.headers())
    }
}

fn response(status: &str, headers: &[(&str, String)]) -> Vec<u8> {
    head(&format!("HTTP/1.1 {status}"), headers)
}

fn head<N: AsRef<str>>(start: &str, headers: &[(N, String)]) -> Vec<u8> {
    let mut text = format!("{start}\r\n");
    for (name, value) in headers {
        text.extend([name.as_ref(), ": ", value, "\r\n"]);
    }
    text.push_str("\r\n");
    text.into_bytes()
}

/// Why a server refuses an upgrade request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Rejection {
    /// The method is not GET.
    Method,
    /// The request target is malformed.
    Target,
    /// This header is missing, repeated or malformed.
    Header(&'static str),
    /// The request announces a body.
    Body,
    /// The version is not 13.
    Version,
    /// The `Host` header is not in [`ServerOptions::hosts`].
    UnknownHost,
    /// The [`OriginPolicy`] refused the origin.
    Origin,
}

impl Rejection {
    /// The status code of the response.
    pub fn status(self) -> u16 {
        match self {
            Self::Method => 405,
            Self::Origin | Self::UnknownHost => 403,
            Self::Version => 426,
            Self::Target | Self::Header(_) | Self::Body => 400,
        }
    }
    /// The headers that explain the refusal. The response has no body. An HTTP
    /// server adds the fields that frame it. It may keep the connection, except
    /// after [`Self::Body`], unless it discards that body.
    pub fn headers(self) -> Vec<(&'static str, String)> {
        match self {
            Self::Method => vec![("Allow", "GET".to_owned())],
            Self::Version => vec![("Sec-WebSocket-Version", "13".to_owned())],
            _ => Vec::new(),
        }
    }
    /// A complete response that closes the connection, for servers without HTTP.
    pub fn to_bytes(self) -> Vec<u8> {
        let status = match self.status() {
            403 => "403 Forbidden",
            405 => "405 Method Not Allowed",
            426 => "426 Upgrade Required",
            _ => "400 Bad Request",
        };
        let mut headers = self.headers();
        headers.push(("Content-Length", "0".to_owned()));
        let connection = if self == Self::Version {
            headers.push(("Upgrade", "websocket".to_owned()));
            "Upgrade, close"
        } else {
            "close"
        };
        headers.push(("Connection", connection.to_owned()));
        response(status, &headers)
    }
}

impl fmt::Display for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Method => f.write_str("method is not GET"),
            Self::Target => f.write_str("malformed request target"),
            Self::Header(name) => write!(f, "missing or invalid {name} header"),
            Self::Body => f.write_str("upgrade request with a body"),
            Self::Version => f.write_str("unsupported WebSocket version"),
            Self::UnknownHost => f.write_str("request for an unknown host"),
            Self::Origin => f.write_str("origin refused"),
        }
    }
}
impl std::error::Error for Rejection {}

impl ServerOptions {
    /// Check a request and choose the response. Neither outcome does I/O.
    pub fn respond(&self, request: &UpgradeRequest<'_>) -> Result<Upgrade, Rejection> {
        if request.method != "GET" {
            return Err(Rejection::Method);
        }
        if !is_target(request.target) {
            return Err(Rejection::Target);
        }
        let host = request
            .single("Host")?
            .filter(|host| is_host(host))
            .ok_or(Rejection::Header("Host"))?;
        if !belongs_to(request.target, host) {
            return Err(Rejection::Target);
        }
        let known = |name: &String| {
            let bare = split_port(name).1.is_none();
            let host = if bare { split_port(host).0 } else { host };
            name.eq_ignore_ascii_case(host)
        };
        if !self.hosts.is_empty() && !self.hosts.iter().any(known) {
            return Err(Rejection::UnknownHost);
        }
        if !contains(request.header("Upgrade"), "websocket") {
            return Err(Rejection::Header("Upgrade"));
        }
        if !contains(request.header("Connection"), "upgrade") {
            return Err(Rejection::Header("Connection"));
        }
        // Body bytes would otherwise be read as frames.
        if request.header("Transfer-Encoding").next().is_some()
            || request.header("Content-Length").any(|value| value != b"0")
        {
            return Err(Rejection::Body);
        }
        if request.single("Sec-WebSocket-Version")? != Some("13") {
            return Err(Rejection::Version);
        }
        let key = request
            .single("Sec-WebSocket-Key")?
            .filter(|key| STANDARD.decode(key).is_ok_and(|nonce| nonce.len() == 16))
            .ok_or(Rejection::Header("Sec-WebSocket-Key"))?;
        let mut offered = Vec::new();
        for item in list(request.header("Sec-WebSocket-Protocol")) {
            match item {
                Ok(name) if is_token(name) && !offered.contains(&name) => offered.push(name),
                _ => return Err(Rejection::Header("Sec-WebSocket-Protocol")),
            }
        }
        let origin = request.single("Origin")?;
        if !self.origin.allows(origin, host, request) {
            return Err(Rejection::Origin);
        }
        let protocol = self
            .protocols
            .iter()
            .find(|name| is_token(name) && offered.contains(&name.as_str()));
        Ok(Upgrade {
            protocol: protocol.cloned(),
            accept: accept_key(key),
        })
    }
}

/// A request head read by [`RequestReader`].
#[derive(Clone, PartialEq, Eq)]
pub struct RequestHead {
    method: String,
    target: String,
    headers: Fields,
}

impl fmt::Debug for RequestHead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_request().fmt(f)
    }
}

impl RequestHead {
    /// The view used by [`ServerOptions::respond`].
    pub fn as_request(&self) -> UpgradeRequest<'_> {
        let headers = self.headers.iter();
        UpgradeRequest::new(
            &self.method,
            &self.target,
            headers.map(|(name, value)| (name.as_str(), value.as_slice())),
        )
    }
}

/// Reads one HTTP/1.1 request head for servers that only speak WebSocket.
/// It accepts at most 16 KiB and 100 headers.
#[derive(Debug, Default)]
pub struct RequestReader(HeadReader);

impl RequestReader {
    /// Create an empty reader.
    pub fn new() -> Self {
        Self::default()
    }
    /// Add input. When the head is complete, return it with the number of bytes
    /// used from this input. The rest are frames. Otherwise all were used.
    /// Discard the reader after a head or an error.
    pub fn feed(&mut self, input: &[u8]) -> Result<Option<(usize, RequestHead)>, HeadError> {
        let Some(used) = self.0.feed(input)? else {
            return Ok(None);
        };
        let (line, headers) = self.0.parse()?;
        let line = std::str::from_utf8(line).map_err(|_| HeadError::StartLine)?;
        let mut parts = line.split(' ');
        let (method, target, version) = (parts.next(), parts.next(), parts.next());
        match (method, target, version, parts.next()) {
            (Some(method), Some(target), Some("HTTP/1.1"), None)
                if is_token(method) && is_target(target) =>
            {
                Ok(Some((
                    used,
                    RequestHead {
                        method: method.to_owned(),
                        target: target.to_owned(),
                        headers,
                    },
                )))
            }
            _ => Err(HeadError::StartLine),
        }
    }
}

/// Why a client handshake fails.
#[derive(Debug)]
#[non_exhaustive]
pub enum HandshakeError {
    /// The caller supplied an invalid host, target, protocol or header.
    InvalidRequest(&'static str),
    /// The operating system has no random numbers.
    Random(io::Error),
    /// The response is not acceptable HTTP/1.1.
    Head(HeadError),
    /// The server answered with another status than 101. Redirects and
    /// authentication are up to the caller.
    Status(u16),
    /// This response header is missing, repeated or has the wrong value.
    Header(&'static str),
}

impl fmt::Display for HandshakeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest(part) => write!(f, "invalid {part} in upgrade request"),
            Self::Random(_) => f.write_str("no random numbers available"),
            Self::Head(_) => f.write_str("malformed upgrade response"),
            Self::Status(status) => write!(f, "server refused the upgrade with status {status}"),
            Self::Header(name) => write!(f, "missing or invalid {name} header in response"),
        }
    }
}
impl std::error::Error for HandshakeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Random(error) => Some(error),
            Self::Head(error) => Some(error),
            _ => None,
        }
    }
}
impl From<HeadError> for HandshakeError {
    fn from(error: HeadError) -> Self {
        Self::Head(error)
    }
}

/// A name or a bracketed IPv6 address, with an optional port.
fn is_host(host: &str) -> bool {
    let (named, port) = match host.strip_prefix('[').and_then(|rest| rest.split_once(']')) {
        Some((address, port)) => (address.parse::<Ipv6Addr>().is_ok(), port),
        None => {
            let (name, port) = host.split_at(host.find(':').unwrap_or(host.len()));
            let allowed = |b: u8| b.is_ascii_alphanumeric() || b"-._~!$&'()*+;=%".contains(&b);
            (!name.is_empty() && name.bytes().all(allowed), port)
        }
    };
    let digits = |port: &str| port.bytes().all(|b| b.is_ascii_digit());
    named && (port.is_empty() || port.strip_prefix(':').is_some_and(digits))
}

/// A target is a path, or a whole URI that names the host again. Anything else
/// has no meaning for GET, and checks of the path could overlook it.
fn belongs_to(target: &str, host: &str) -> bool {
    let Some((scheme, rest)) = target.split_once("://") else {
        return target.starts_with('/');
    };
    let mut letters = scheme.bytes();
    let is_scheme = letters.next().is_some_and(|b| b.is_ascii_alphabetic())
        && letters.all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b));
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    target.starts_with('/') || (is_scheme && rest[..end].eq_ignore_ascii_case(host))
}

/// Describes the request of a client.
#[derive(Clone)]
pub struct ClientRequest {
    host: String,
    target: String,
    origin: Option<String>,
    protocols: Vec<String>,
    headers: Vec<(String, String)>,
    sensitive: Vec<String>,
}

fn as_bytes(headers: &[(String, String)]) -> impl Iterator<Item = (&str, &[u8])> {
    let headers = headers.iter();
    headers.map(|(name, value)| (name.as_str(), value.as_bytes()))
}

impl fmt::Debug for ClientRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientRequest")
            .field("host", &self.host)
            .field("target", &without_query(&self.target))
            .field("origin", &self.origin)
            .field("protocols", &self.protocols)
            .field("headers", &shown(as_bytes(&self.headers), &self.sensitive))
            .finish()
    }
}

impl ClientRequest {
    /// `host` includes the port unless it is the default one. `target` is the
    /// path with an optional query. All parts are checked by [`Self::start`].
    pub fn new(host: impl Into<String>, target: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            target: target.into(),
            origin: None,
            protocols: Vec::new(),
            headers: Vec::new(),
            sensitive: Vec::new(),
        }
    }
    /// Send an `Origin` header.
    pub fn origin(mut self, origin: impl Into<String>) -> Self {
        self.origin = Some(origin.into());
        self
    }
    /// Offer a subprotocol. Earlier ones are preferred.
    pub fn protocol(mut self, name: impl Into<String>) -> Self {
        self.protocols.push(name.into());
        self
    }
    /// Add a header such as `Authorization` or `Cookie`. Headers that belong to
    /// the handshake are refused.
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// Hide the values of this header in Debug output as well, also in that of
    /// the handshake. Case is ignored.
    pub fn mark_sensitive(mut self, name: impl Into<String>) -> Self {
        self.sensitive.push(name.into());
        self
    }

    /// Check the request and draw a fresh key.
    pub fn start(&self) -> Result<ClientHandshake, HandshakeError> {
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).map_err(|error| HandshakeError::Random(error.into()))?;
        self.with_nonce(nonce)
    }

    fn with_nonce(&self, nonce: [u8; 16]) -> Result<ClientHandshake, HandshakeError> {
        use HandshakeError::InvalidRequest;
        if !is_host(&self.host) {
            return Err(InvalidRequest("host"));
        }
        if !self.target.starts_with('/') || !is_target(&self.target) {
            return Err(InvalidRequest("target"));
        }
        for (index, name) in self.protocols.iter().enumerate() {
            if !is_token(name) || self.protocols[..index].contains(name) {
                return Err(InvalidRequest("subprotocol"));
            }
        }
        let key = STANDARD.encode(nonce);
        let accept = accept_key(&key);
        let mut headers: Vec<(String, String)> = [
            ("Host", self.host.clone()),
            ("Upgrade", "websocket".to_owned()),
            ("Connection", "Upgrade".to_owned()),
            ("Sec-WebSocket-Key", key),
            ("Sec-WebSocket-Version", "13".to_owned()),
        ]
        .map(|(name, value)| (name.to_owned(), value))
        .into();
        if !self.protocols.is_empty() {
            let names = self.protocols.join(", ");
            headers.push(("Sec-WebSocket-Protocol".to_owned(), names));
        }
        if let Some(origin) = &self.origin {
            if origin.is_empty() || !is_value(origin.as_bytes()) {
                return Err(InvalidRequest("origin"));
            }
            headers.push(("Origin".to_owned(), origin.clone()));
        }
        for (name, value) in &self.headers {
            const RESERVED: [&str; 7] = [
                "host",
                "upgrade",
                "connection",
                "origin",
                "content-length",
                "transfer-encoding",
                "trailer",
            ];
            let lower = name.to_ascii_lowercase();
            if !is_token(name)
                || !is_value(value.as_bytes())
                || RESERVED.contains(&lower.as_str())
                || lower.starts_with("sec-websocket-")
            {
                return Err(InvalidRequest("header"));
            }
            headers.push((name.clone(), value.clone()));
        }
        let start = format!("GET {} HTTP/1.1", self.target);
        Ok(ClientHandshake {
            request: head(&start, &headers),
            target: self.target.clone(),
            headers,
            sensitive: self.sensitive.clone(),
            accept,
            protocols: self.protocols.clone(),
            reader: HeadReader::default(),
        })
    }
}

/// One attempt to open a connection. The key must not be used twice.
pub struct ClientHandshake {
    request: Vec<u8>,
    target: String,
    headers: Vec<(String, String)>,
    sensitive: Vec<String>,
    accept: String,
    protocols: Vec<String>,
    reader: HeadReader,
}

impl fmt::Debug for ClientHandshake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientHandshake")
            .field("target", &without_query(&self.target))
            .field("headers", &shown(as_bytes(&self.headers), &self.sensitive))
            .field("reader", &self.reader)
            .finish_non_exhaustive()
    }
}

impl ClientHandshake {
    /// The request as sent on the wire.
    pub fn request(&self) -> &[u8] {
        &self.request
    }
    /// The request target, for a client that writes the request itself.
    pub fn target(&self) -> &str {
        &self.target
    }
    /// The complete list of request headers.
    pub fn headers(&self) -> impl Iterator<Item = (&str, &str)> {
        let headers = self.headers.iter();
        headers.map(|(name, value)| (name.as_str(), value.as_str()))
    }

    /// Add input from the server. When the response is complete and valid,
    /// return the number of bytes used from this input and the subprotocol. The
    /// rest are frames. Otherwise all were used. An error is final.
    pub fn feed(
        &mut self,
        input: &[u8],
    ) -> Result<Option<(usize, Option<String>)>, HandshakeError> {
        let Some(used) = self.reader.feed(input)? else {
            return Ok(None);
        };
        let (line, fields) = self.reader.parse()?;
        let status = parse_status(line)?;
        let fields = fields.iter();
        let fields = fields.map(|(name, value)| (name.as_str(), value.as_slice()));
        Ok(Some((used, self.check(status, fields)?)))
    }

    /// Check a response that another component has parsed. Return the
    /// subprotocol. [`Self::feed`] includes this.
    pub fn check<'a>(
        &self,
        status: u16,
        headers: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    ) -> Result<Option<String>, HandshakeError> {
        if status != 101 {
            return Err(HandshakeError::Status(status));
        }
        let fields: Vec<_> = headers.into_iter().collect();
        let values = |name: &'static str| {
            fields
                .iter()
                .filter(move |(found, _)| found.eq_ignore_ascii_case(name))
                .map(|(_, value)| *value)
        };
        let single = |name: &'static str| {
            let mut found = values(name);
            match (found.next(), found.next()) {
                (value, None) => Ok(value),
                _ => Err(HandshakeError::Header(name)),
            }
        };
        if !single("Upgrade")?.is_some_and(|value| value.eq_ignore_ascii_case(b"websocket")) {
            return Err(HandshakeError::Header("Upgrade"));
        }
        if !contains(values("Connection"), "upgrade") {
            return Err(HandshakeError::Header("Connection"));
        }
        if single("Sec-WebSocket-Accept")? != Some(self.accept.as_bytes()) {
            return Err(HandshakeError::Header("Sec-WebSocket-Accept"));
        }
        if list(values("Sec-WebSocket-Extensions")).next().is_some() {
            return Err(HandshakeError::Header("Sec-WebSocket-Extensions"));
        }
        let protocol = match single("Sec-WebSocket-Protocol")? {
            None => None,
            Some(value) => {
                let mut offered = self.protocols.iter();
                let known = offered.find(|name| name.as_bytes() == value);
                Some(known.ok_or(HandshakeError::Header("Sec-WebSocket-Protocol"))?)
            }
        };
        Ok(protocol.cloned())
    }
}

/// The reason has no meaning and may contain any byte above ASCII.
fn parse_status(line: &[u8]) -> Result<u16, HeadError> {
    let rest = line
        .strip_prefix(b"HTTP/1.1 ")
        .ok_or(HeadError::StartLine)?;
    let (code, reason) = rest.split_at_checked(3).ok_or(HeadError::StartLine)?;
    let valid = matches!(code, [b'1'..=b'5', b'0'..=b'9', b'0'..=b'9']);
    if !valid || !matches!(reason, [] | [b' ', ..]) || !is_value(reason) {
        return Err(HeadError::StartLine);
    }
    Ok(code
        .iter()
        .fold(0, |sum, digit| sum * 10 + u16::from(digit - b'0')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_request_for_a_fixed_key() {
        let handshake = ClientRequest::new("server.example.com", "/chat")
            .protocol("chat")
            .protocol("superchat")
            .origin("http://example.com")
            .header("Cookie", "a=b")
            .with_nonce(*b"the sample nonce")
            .unwrap();
        // The key and digest of RFC 6455 section 1.3.
        assert_eq!(
            std::str::from_utf8(handshake.request()).unwrap(),
            "GET /chat HTTP/1.1\r\nHost: server.example.com\r\nUpgrade: websocket\r\n\
             Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\nSec-WebSocket-Protocol: chat, superchat\r\n\
             Origin: http://example.com\r\nCookie: a=b\r\n\r\n"
        );
        assert_eq!(handshake.accept, "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn keys_are_fresh() {
        let request = ClientRequest::new("a", "/");
        let (a, b) = (request.start().unwrap(), request.start().unwrap());
        assert_ne!(a.request(), b.request());
        assert_ne!(a.accept, b.accept);
    }
}
