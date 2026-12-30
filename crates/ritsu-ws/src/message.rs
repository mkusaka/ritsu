pub use crate::frame::rules::CloseCode;
use crate::frame::EncodeError;

#[cfg(verus_only)]
use vstd::{prelude::*, utf8::encode_utf8};

/// A complete data message.
#[cfg_attr(verus_only, verus_verify)]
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
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseFrame {
    code: CloseCode,
    reason: String,
}

#[cfg(verus_only)]
verus! {
impl CloseFrame {
    pub closed spec fn status(&self) -> CloseCode { self.code }
    pub closed spec fn bytes(&self) -> Seq<u8> { encode_utf8(self.reason@) }
}
}

impl CloseFrame {
    /// The reason is limited to 123 bytes of UTF-8.
    pub fn new(code: CloseCode, reason: impl Into<String>) -> Result<Self, EncodeError> {
        Self::from_string(code, reason.into())
    }
}

#[cfg_attr(verus_only, verus_verify)]
impl CloseFrame {
    #[cfg_attr(verus_only, verus_spec(r => ensures
        encode_utf8(reason@).len() <= 123 ==> r.is_ok(),
        r.is_ok() ==> r.unwrap().status() == code && r.unwrap().bytes() == encode_utf8(reason@)
    ))]
    pub(crate) fn from_string(code: CloseCode, reason: String) -> Result<Self, EncodeError> {
        if reason.as_str().len() > 123 {
            return Err(EncodeError::ControlTooLong);
        }
        Ok(Self { code, reason })
    }
}

#[cfg_attr(verus_only, verus_verify)]
impl CloseFrame {
    #[cfg_attr(verus_only, verus_spec(r => ensures r.status() == self.status(), r.bytes().len() == 0))]
    pub(crate) fn reply(&self) -> Self {
        Self::status_only(self.code)
    }

    #[cfg_attr(verus_only, verus_spec(r => ensures r.status() == code, r.bytes().len() == 0))]
    pub(crate) fn status_only(code: CloseCode) -> Self {
        Self {
            code,
            reason: String::new(),
        }
    }

    /// The status code.
    #[cfg_attr(verus_only, verus_spec(r => ensures r == self.status()))]
    pub fn code(&self) -> CloseCode {
        self.code
    }
    /// The reason, possibly empty. It is chosen by the peer. Do not trust it.
    #[cfg_attr(verus_only, verus_spec(r => ensures encode_utf8(r@) == self.bytes()))]
    pub fn reason(&self) -> &str {
        &self.reason
    }
    /// The payload of the close frame.
    #[cfg_attr(verus_only, verus_spec(r => ensures r@ == seq![(self.status().wire() >> 8) as u8, self.status().wire() as u8] + self.bytes()))]
    pub fn to_bytes(&self) -> Vec<u8> {
        let code = self.code.get();
        let mut bytes = Vec::with_capacity(2);
        bytes.extend_from_slice(&[(code >> 8) as u8, code as u8]);
        bytes.extend_from_slice(self.reason().as_bytes());
        bytes
    }
}

impl From<CloseCode> for CloseFrame {
    fn from(code: CloseCode) -> Self {
        Self::status_only(code)
    }
}

/// Lets a code stand for a frame in calls such as
/// [`WebSocket::close`](crate::WebSocket::close).
impl From<CloseCode> for Option<CloseFrame> {
    fn from(code: CloseCode) -> Self {
        Some(code.into())
    }
}
