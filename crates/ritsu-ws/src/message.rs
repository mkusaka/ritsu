use crate::frame::EncodeError;

/// A complete data message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// UTF-8 text.
    Text(String),
    /// Arbitrary bytes.
    Binary(Vec<u8>),
}

/// A borrowed data message to send. Strings are text, byte slices are binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Payload<'a> {
    /// UTF-8 text.
    Text(&'a str),
    /// Arbitrary bytes.
    Binary(&'a [u8]),
}

impl<'a> Payload<'a> {
    /// The bytes of either kind.
    pub fn as_bytes(self) -> &'a [u8] {
        match self {
            Self::Text(text) => text.as_bytes(),
            Self::Binary(bytes) => bytes,
        }
    }
}
impl<'a> From<&'a Message> for Payload<'a> {
    fn from(message: &'a Message) -> Self {
        match message {
            Message::Text(text) => Self::Text(text),
            Message::Binary(bytes) => Self::Binary(bytes),
        }
    }
}
impl<'a> From<&'a str> for Payload<'a> {
    fn from(text: &'a str) -> Self {
        Self::Text(text)
    }
}
impl<'a> From<&'a [u8]> for Payload<'a> {
    fn from(bytes: &'a [u8]) -> Self {
        Self::Binary(bytes)
    }
}

/// A close status code that may appear on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CloseCode(u16);

impl CloseCode {
    /// The purpose of the connection is fulfilled.
    pub const NORMAL: Self = Self(1000);
    /// The endpoint goes away, for example a server that shuts down.
    pub const GOING_AWAY: Self = Self(1001);
    /// A violation of the protocol.
    pub const PROTOCOL: Self = Self(1002);
    /// A kind of data that the endpoint cannot accept.
    pub const UNSUPPORTED: Self = Self(1003);
    /// Data that does not match its type, such as text that is not UTF-8.
    pub const INVALID_DATA: Self = Self(1007);
    /// A violation of the policy of the endpoint.
    pub const POLICY: Self = Self(1008);
    /// A message beyond the limit of the endpoint.
    pub const TOO_BIG: Self = Self(1009);
    /// The server hit an unexpected condition.
    pub const INTERNAL: Self = Self(1011);

    /// Accept registered codes (1000 to 1003 and 1007 to 1014) and the ranges
    /// for libraries and applications (3000 to 4999). Codes that only report a
    /// local condition, such as 1005 and 1006, are refused.
    pub fn new(code: u16) -> Option<Self> {
        matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999).then_some(Self(code))
    }

    /// The number on the wire.
    pub fn get(self) -> u16 {
        self.0
    }
}

/// The content of a close frame that carries a status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseFrame {
    code: CloseCode,
    reason: String,
}

impl CloseFrame {
    /// The reason is limited to 123 bytes of UTF-8.
    pub fn new(code: CloseCode, reason: impl Into<String>) -> Result<Self, EncodeError> {
        let reason = reason.into();
        if reason.len() > 123 {
            return Err(EncodeError::ControlTooLong);
        }
        Ok(Self { code, reason })
    }
    /// The status code.
    pub fn code(&self) -> CloseCode {
        self.code
    }
    /// The reason, possibly empty. It is chosen by the peer. Do not trust it.
    pub fn reason(&self) -> &str {
        &self.reason
    }
    /// The payload of the close frame.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = self.code.0.to_be_bytes().to_vec();
        bytes.extend_from_slice(self.reason.as_bytes());
        bytes
    }
}

impl From<CloseCode> for CloseFrame {
    fn from(code: CloseCode) -> Self {
        Self {
            code,
            reason: String::new(),
        }
    }
}

/// Lets a code stand for a frame in calls such as
/// [`WebSocket::close`](crate::WebSocket::close).
impl From<CloseCode> for Option<CloseFrame> {
    fn from(code: CloseCode) -> Self {
        Some(code.into())
    }
}
