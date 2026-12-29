pub use crate::frame::rules::CloseCode;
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
        let mut bytes = self.code.get().to_be_bytes().to_vec();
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
