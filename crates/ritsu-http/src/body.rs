//! Request bodies for the client.
use crate::Error;
use ritsu::stream::Stream;
use std::{fmt, pin::Pin, sync::Arc};

pub(crate) type Source = Pin<Box<dyn Stream<Item = Result<Vec<u8>, Error>> + Send>>;

/// A request body, either in memory or produced while it is sent.
pub struct Body(pub(crate) Content);

pub(crate) enum Content {
    Bytes(Arc<Vec<u8>>),
    Stream { source: Source, length: Option<u64> },
}

impl Body {
    /// No body.
    pub fn empty() -> Self {
        Vec::new().into()
    }

    /// Send pieces as the stream yields them. Empty pieces are skipped.
    ///
    /// A known length is announced and must match exactly. Without one, the
    /// body is chunked, which an HTTP/1.0 server cannot read. An error from
    /// the stream fails the request and closes the connection. Such a body
    /// cannot be sent twice, so the request is never repeated. The stream is
    /// dropped when it ends, or together with the connection.
    pub fn stream(
        length: Option<u64>,
        source: impl Stream<Item = Result<Vec<u8>, Error>> + Send + 'static,
    ) -> Self {
        Self(Content::Stream {
            source: Box::pin(source),
            length,
        })
    }

    /// Another copy for a repeated request, unless the body is a stream.
    pub(crate) fn replay(&self) -> Option<Self> {
        match &self.0 {
            Content::Bytes(bytes) => Some(Self(Content::Bytes(bytes.clone()))),
            Content::Stream { .. } => None,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        matches!(&self.0, Content::Bytes(bytes) if bytes.is_empty())
    }
}

impl fmt::Debug for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Content::Bytes(bytes) => write!(f, "Body({} bytes)", bytes.len()),
            Content::Stream { length, .. } => write!(f, "Body(stream of {length:?} bytes)"),
        }
    }
}

impl From<Vec<u8>> for Body {
    fn from(bytes: Vec<u8>) -> Self {
        Self(Content::Bytes(Arc::new(bytes)))
    }
}
impl From<String> for Body {
    fn from(text: String) -> Self {
        text.into_bytes().into()
    }
}
impl From<&[u8]> for Body {
    fn from(bytes: &[u8]) -> Self {
        bytes.to_vec().into()
    }
}
impl<const N: usize> From<&[u8; N]> for Body {
    fn from(bytes: &[u8; N]) -> Self {
        bytes.to_vec().into()
    }
}
impl From<&str> for Body {
    fn from(text: &str) -> Self {
        text.as_bytes().into()
    }
}
