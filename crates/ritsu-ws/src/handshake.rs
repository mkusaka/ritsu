//! The opening handshake, without I/O.
//!
//! A server passes the parsed request to [`ServerOptions::respond`]. This fits
//! behind any HTTP/1.1 parser. [`RequestReader`] serves programs without one.
//! A client sends [`ClientHandshake::request`] and feeds it the response.
//!
//! No extension is ever offered or accepted.
use crate::head::limits;
use base64::{engine::general_purpose::STANDARD, Engine};
use ritsu_http_proto::{
    self as proto, is_token, split_absolute, target_path, valid_host, valid_target, without_query,
    Headers, Method, RequestParser, ResponseParser, Version,
};
use sha1::{Digest, Sha1};
use std::{fmt, io};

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
/// `Proxy-Authorization`, `Cookie`, `Set-Cookie` and `Sec-WebSocket-Protocol`,
/// where browser clients put tokens. The same holds for the other
/// types here that contain header fields.
#[derive(Clone)]
pub struct UpgradeRequest<'a> {
    method: &'a str,
    target: &'a str,
    headers: Vec<(&'a str, &'a [u8])>,
}

/// For Debug output. Browser clients put tokens into this header.
fn hide_protocol(mut headers: Headers) -> Headers {
    headers.mark_sensitive("Sec-WebSocket-Protocol");
    headers
}

/// Stands for subprotocols in Debug output.
pub(crate) fn hidden(protocols: &[String]) -> Vec<&'static str> {
    vec!["<redacted>"; protocols.len()]
}

impl fmt::Debug for UpgradeRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UpgradeRequest")
            .field("method", &self.method)
            .field("target", &without_query(self.target))
            .field(
                "headers",
                &Headers::from_pairs(self.headers()).map(hide_protocol),
            )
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
    /// The target without scheme, authority and query, to choose or refuse an
    /// endpoint. [`ServerOptions::respond`] accepts every path. Percent encoding,
    /// dot segments and doubled slashes stay as sent, so accept known paths
    /// instead of refusing some.
    pub fn path(&self) -> &'a str {
        target_path(self.target)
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
#[non_exhaustive]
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
///
/// It cannot be changed, so nothing unchecked reaches the response head:
///
/// ```compile_fail,E0616
/// fn change(upgrade: &mut ritsu_ws::handshake::Upgrade) {
///     upgrade.protocol = Some("a\r\nSet-Cookie: b".into());
/// }
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct Upgrade {
    pub(crate) protocol: Option<String>,
    accept: String,
}

impl fmt::Debug for Upgrade {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Upgrade")
            .field("protocol", &hidden(self.protocol.as_slice()))
            .field("accept", &self.accept)
            .finish()
    }
}

impl Upgrade {
    /// Always 101.
    pub fn status(&self) -> u16 {
        101
    }
    /// The selected subprotocol, if the client offered a supported one.
    pub fn protocol(&self) -> Option<&str> {
        self.protocol.as_deref()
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
    let headers = headers
        .iter()
        .map(|(name, value)| (*name, value.as_bytes()));
    head(&format!("HTTP/1.1 {status}"), headers)
}

fn head<'a>(start: &str, headers: impl Iterator<Item = (&'a str, &'a [u8])>) -> Vec<u8> {
    let mut text = [start, "\r\n"].concat().into_bytes();
    for (name, value) in headers {
        for part in [name.as_bytes(), b": ", value, b"\r\n"] {
            text.extend_from_slice(part);
        }
    }
    text.extend_from_slice(b"\r\n");
    text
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
        if !valid_target(&Method::Get, request.target) {
            return Err(Rejection::Target);
        }
        let host = request
            .single("Host")?
            .filter(|host| names_a_host(host))
            .ok_or(Rejection::Header("Host"))?;
        // A whole URI names the host again.
        let other = split_absolute(request.target);
        if other.is_some_and(|(authority, _)| !authority.eq_ignore_ascii_case(host)) {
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
                Ok(name) if is_token(name.as_bytes()) && !offered.contains(&name) => {
                    offered.push(name)
                }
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
            .find(|name| is_token(name.as_bytes()) && offered.contains(&name.as_str()));
        Ok(Upgrade {
            protocol: protocol.cloned(),
            accept: accept_key(key),
        })
    }
}

/// A request head read by [`RequestReader`].
#[derive(Clone, PartialEq, Eq)]
pub struct RequestHead(proto::RequestHead);

impl fmt::Debug for RequestHead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_request().fmt(f)
    }
}

impl RequestHead {
    /// The view used by [`ServerOptions::respond`].
    pub fn as_request(&self) -> UpgradeRequest<'_> {
        let head = &self.0;
        UpgradeRequest::new(head.method.as_str(), &head.target, head.headers.iter())
    }
}

/// Reads one HTTP/1.1 request head for servers that only speak WebSocket, with
/// the parser of `ritsu-http`. It accepts at most 16 KiB and 100 headers.
pub struct RequestReader(RequestParser);

/// The parser would show the subprotocols of an unfinished head.
impl fmt::Debug for RequestReader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RequestReader(..)")
    }
}

impl Default for RequestReader {
    fn default() -> Self {
        Self::new()
    }
}

impl RequestReader {
    /// Create an empty reader.
    pub fn new() -> Self {
        Self(RequestParser::new(limits()))
    }
    /// Add input. When the head is complete, return it with the number of bytes
    /// used from this input. The rest are frames. Otherwise all were used.
    /// Discard the reader after a head or an error.
    pub fn feed(&mut self, input: &[u8]) -> Result<Option<(usize, RequestHead)>, HeadError> {
        let (used, head) = self.0.parse(input)?;
        let Some(head) = head else {
            return Ok(None);
        };
        only_http11(head.version)?;
        Ok(Some((used, RequestHead(head))))
    }
}

/// Stricter than `ritsu-http`, because HTTP/1.0 has no upgrades. The parser
/// reports later minor versions as HTTP/1.1.
fn only_http11(version: Version) -> Result<(), HeadError> {
    match version {
        Version::Http11 => Ok(()),
        Version::Http10 => Err(HeadError::StartLine),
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

/// Stricter than `ritsu-http`, which must accept an empty name. The checks of
/// the origin and of the known hosts compare names, so there must be one.
fn names_a_host(host: &str) -> bool {
    !host.is_empty() && !host.starts_with(':') && valid_host(host.as_bytes())
}

/// Describes the request of a client.
#[derive(Clone)]
pub struct ClientRequest {
    host: String,
    target: String,
    origin: Option<String>,
    protocols: Vec<String>,
    headers: Headers,
    /// A header could not be added. Reported by [`Self::start`].
    invalid: bool,
}

impl fmt::Debug for ClientRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientRequest")
            .field("host", &self.host)
            .field("target", &without_query(&self.target))
            .field("origin", &self.origin)
            .field("protocols", &hidden(&self.protocols))
            .field("headers", &self.headers)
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
            headers: Headers::new(),
            invalid: false,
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
    pub fn header(mut self, name: impl AsRef<str>, value: impl AsRef<str>) -> Self {
        let (name, value) = (name.as_ref(), value.as_ref());
        self.invalid |= is_reserved(name) || self.headers.append(name, value).is_err();
        self
    }

    /// Hide the values of this header in Debug output as well, also in that of
    /// the handshake. Case is ignored.
    pub fn mark_sensitive(mut self, name: impl AsRef<str>) -> Self {
        self.headers.mark_sensitive(name.as_ref());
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
        if !names_a_host(&self.host) {
            return Err(InvalidRequest("host"));
        }
        if !self.target.starts_with('/') || !valid_target(&Method::Get, &self.target) {
            return Err(InvalidRequest("target"));
        }
        for (index, name) in self.protocols.iter().enumerate() {
            if !is_token(name.as_bytes()) || self.protocols[..index].contains(name) {
                return Err(InvalidRequest("subprotocol"));
            }
        }
        if self.invalid {
            return Err(InvalidRequest("header"));
        }
        let key = STANDARD.encode(nonce);
        // Keeps the names whose values are hidden.
        let mut headers = self.headers.clone();
        headers.retain(|_| false);
        let mut add = |name: &str, value: &[u8]| headers.append(name, value);
        add("Host", self.host.as_bytes()).map_err(|_| InvalidRequest("host"))?;
        for (name, value) in [
            ("Upgrade", "websocket"),
            ("Connection", "Upgrade"),
            ("Sec-WebSocket-Key", &key),
            ("Sec-WebSocket-Version", "13"),
        ] {
            add(name, value.as_bytes()).map_err(|_| InvalidRequest("header"))?;
        }
        if !self.protocols.is_empty() {
            let names = self.protocols.join(", ");
            add("Sec-WebSocket-Protocol", names.as_bytes())
                .map_err(|_| InvalidRequest("subprotocol"))?;
        }
        if let Some(origin) = &self.origin {
            if origin.is_empty() || add("Origin", origin.as_bytes()).is_err() {
                return Err(InvalidRequest("origin"));
            }
        }
        for (name, value) in self.headers.iter() {
            add(name, value).map_err(|_| InvalidRequest("header"))?;
        }
        let start = format!("GET {} HTTP/1.1", self.target);
        Ok(ClientHandshake {
            request: head(&start, headers.iter()),
            target: self.target.clone(),
            headers,
            accept: accept_key(&key),
            protocols: self.protocols.clone(),
            reader: ResponseParser::new(limits()),
        })
    }
}

/// Headers that belong to the handshake or would announce a body.
fn is_reserved(name: &str) -> bool {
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
    RESERVED.contains(&lower.as_str()) || lower.starts_with("sec-websocket-")
}

/// One attempt to open a connection. The key must not be used twice.
pub struct ClientHandshake {
    request: Vec<u8>,
    target: String,
    headers: Headers,
    accept: String,
    protocols: Vec<String>,
    reader: ResponseParser,
}

impl fmt::Debug for ClientHandshake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientHandshake")
            .field("target", &without_query(&self.target))
            .field("headers", &hide_protocol(self.headers.clone()))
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
        // Every value came from a str.
        let headers = self.headers.iter();
        headers.map(|(name, value)| (name, std::str::from_utf8(value).unwrap_or_default()))
    }

    /// Add input from the server. When the response is complete and valid,
    /// return the number of bytes used from this input and the subprotocol. The
    /// rest are frames. Otherwise all were used. An error is final.
    pub fn feed(
        &mut self,
        input: &[u8],
    ) -> Result<Option<(usize, Option<String>)>, HandshakeError> {
        let (used, head) = self.reader.parse(input).map_err(HeadError::from)?;
        let Some(head) = head else {
            return Ok(None);
        };
        only_http11(head.version)?;
        let protocol = self.check(head.status.code(), head.headers.iter())?;
        Ok(Some((used, protocol)))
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
