//! Ordered header fields that cannot contain a line break.
pub use super::packed::is_token;
pub(crate) use super::packed::trim;
use super::packed::{matches_name, prefix, Entries, PREFIX};
#[cfg(all(feature = "alloc", feature = "unstable-h2"))]
use alloc::vec::Vec;
#[cfg(feature = "alloc")]
use alloc::{borrow::ToOwned, string::String};
use core::{fmt, mem, str};
#[cfg(verus_only)]
use vstd::prelude::*;
#[path = "incoming.rs"]
mod incoming;
pub(super) use incoming::Incoming;

/// Why a header field was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(verus_only, verus_verify)]
pub enum InvalidHeader {
    /// The name is empty or contains a byte outside the token grammar.
    Name,
    /// The value contains a control byte such as CR, LF or NUL.
    Value,
}
impl fmt::Display for InvalidHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Name => "invalid header name",
            Self::Value => "invalid header value",
        })
    }
}
impl core::error::Error for InvalidHeader {}

#[path = "selection.rs"]
mod selection;
pub use selection::Headers;

impl<'a> Iterator for Entries<'a> {
    type Item = (&'a [u8], &'a [u8]);
    fn next(&mut self) -> Option<Self::Item> {
        self.split().map(|(_, name, value)| (name, value))
    }
}

/// Compares names and values in order. Marks do not count.
impl PartialEq for Headers {
    fn eq(&self, other: &Self) -> bool {
        self.raw().eq(other.raw())
    }
}
impl Eq for Headers {}

impl Clone for Headers {
    fn clone(&self) -> Self {
        // A mutable clone must never expose an HTTP/2 request's private URI suffix.
        Self {
            text: if self.end <= self.text.len() {
                self.text[..self.end].to_vec()
            } else {
                Default::default()
            },
            end: self.end,
            sensitive: self.sensitive.clone(),
        }
    }
}

const SECRET: [&str; 5] = [
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
    "sec-websocket-protocol",
];

impl fmt::Debug for Headers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let marked = self.sensitive.iter().map(String::as_str);
        let hidden = |name: &str| {
            let mut names = SECRET.into_iter().chain(marked.clone());
            names.any(|other| other.eq_ignore_ascii_case(name))
        };
        let fields = self.iter().map(|(name, value)| match hidden(name) {
            true => (name, "<redacted>".into()),
            false => (name, String::from_utf8_lossy(value)),
        });
        f.debug_map().entries(fields).finish()
    }
}

impl Headers {
    /// Create an empty list.
    pub fn new() -> Self {
        Self::default()
    }

    /// Start with `Content-Type: text/plain; charset=utf-8`.
    pub fn plain_text() -> Self {
        Self {
            end: selection::TEXT,
            ..Self::new()
        }
    }

    /// Start with `Content-Type: application/json`.
    pub fn json() -> Self {
        Self {
            end: selection::JSON,
            ..Self::new()
        }
    }

    // The HPACK writer uses the same prefix. Validate before publishing the
    // ordinary run, joining Cookie at the end without a temporary crumb list.
    #[cfg(feature = "unstable-h2")]
    #[expect(
        clippy::unwrap_used,
        reason = "from_hpack reserves a packed Cookie entry within the decoded field bound"
    )]
    pub(crate) fn from_hpack(
        block: &crate::h2::hpack::bounds::Arena,
        first: usize,
        cookies: usize,
        uri_len: usize,
    ) -> Result<Self, InvalidHeader> {
        let mut headers = Self::new();
        let mut start = block.start(first);
        let len = block.text.len() - start - cookies.saturating_sub(1) * (PREFIX + 6 - 2);
        let len = len + uri_len;
        let mut text = Vec::with_capacity(len);
        for i in first..block.len() {
            let (name, value, sensitive) = block.get(i);
            if !is_token(name) {
                return Err(InvalidHeader::Name);
            }
            if !crate::collect::valid_value(value) {
                return Err(InvalidHeader::Value);
            }
            if name == b"cookie" {
                text.extend_from_slice(&block.text[start..block.start(i)]);
                start = block.start(i + 1);
            } else if sensitive {
                headers.mark_sensitive(as_text(name));
            }
        }
        text.extend_from_slice(&block.text[start..]);
        if cookies != 0 {
            let at = text.len();
            text.extend_from_slice(&[0; PREFIX]);
            text.extend_from_slice(b"cookie");
            let mut separator = false;
            for i in first..block.len() {
                let (name, value, _) = block.get(i);
                if name == b"cookie" {
                    if separator {
                        text.extend_from_slice(b"; ");
                    }
                    text.extend_from_slice(value);
                    separator = true;
                }
            }
            // As in append(), trim the final join space for an empty last crumb.
            if text.last() == Some(&b' ') {
                text.pop();
            }
            let size = text.len() - at;
            text[at..at + PREFIX].copy_from_slice(&prefix(size, 6, size - PREFIX - 6).unwrap());
        }
        headers.end = text.len();
        debug_assert_eq!(text.capacity(), len);
        debug_assert!(text.len() + uri_len <= len);
        headers.text = text;
        Ok(headers)
    }

    #[cfg(feature = "unstable-h2")]
    pub(crate) fn store_uri(&mut self, uri: [&str; 3]) {
        for part in uri {
            self.text.extend_from_slice(part.as_bytes());
        }
    }

    #[cfg(feature = "unstable-h2")]
    #[expect(
        clippy::unwrap_used,
        reason = "store_uri appends only complete str components after end"
    )]
    pub(crate) fn uri(&self) -> &str {
        str::from_utf8(&self.text[self.end..]).unwrap()
    }

    /// Build a list from names and values in order.
    pub fn from_pairs<N: AsRef<str>, V: AsRef<[u8]>>(
        pairs: impl IntoIterator<Item = (N, V)>,
    ) -> Result<Self, InvalidHeader> {
        let mut headers = Self::new();
        for (name, value) in pairs {
            headers.append(name.as_ref(), value)?;
        }
        Ok(headers)
    }

    /// Number of fields, counting repeated names separately.
    pub fn len(&self) -> usize {
        self.raw().count()
    }

    /// True without any field.
    pub fn is_empty(&self) -> bool {
        self.end == 0
    }

    /// Add a field after the existing ones. Spaces and tabs around the
    /// value are removed. An invalid field leaves the list unchanged.
    pub fn append(&mut self, name: &str, value: impl AsRef<[u8]>) -> Result<(), InvalidHeader> {
        if !is_token(name.as_bytes()) {
            return Err(InvalidHeader::Name);
        }
        self.append_bytes(name.as_bytes(), value.as_ref())
    }

    /// Replace every field of this name with one value.
    pub fn set(&mut self, name: &str, value: impl AsRef<[u8]>) -> Result<(), InvalidHeader> {
        let last = self.bytes().len();
        self.append(name, value)?;
        self.keep(crate::compact::bytes(|at, other: &[u8]| {
            at == last || !other.eq_ignore_ascii_case(name.as_bytes())
        }));
        Ok(())
    }

    /// Hide the values of this name in Debug output. This covers present and
    /// later fields of this list and of its clones. Case is ignored.
    pub fn mark_sensitive(&mut self, name: &str) {
        let marks = mem::take(&mut self.sensitive).into_vec();
        self.sensitive = marks.into_iter().chain([name.to_owned()]).collect();
    }

    /// Remove every field of this name.
    pub fn remove(&mut self, name: &str) {
        self.keep(crate::compact::bytes(|_, other: &[u8]| {
            !other.eq_ignore_ascii_case(name.as_bytes())
        }));
    }

    /// First value of this name if it is valid UTF-8.
    pub fn get_str(&self, name: &str) -> Option<&str> {
        self.get(name).and_then(|v| str::from_utf8(v).ok())
    }

    /// The value of this name if there is exactly one and it is UTF-8.
    pub fn get_only(&self, name: &str) -> Option<&str> {
        let mut values = self.get_all(name);
        let (Some(value), None) = (values.next(), values.next()) else {
            return None;
        };
        str::from_utf8(value).ok()
    }

    /// Every value of this name in wire order.
    pub fn get_all<'a, 'n>(
        &'a self,
        name: &'n str,
    ) -> impl Iterator<Item = &'a [u8]> + use<'a, 'n> {
        self.raw()
            .filter(move |(other, _)| matches_name(other, name.as_bytes()))
            .map(|(_, value)| value)
    }

    /// True if any field has this name.
    pub fn contains(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// True if a comma-separated list field contains this token. Case is
    /// ignored, so do not use this for values such as entity tags.
    pub fn has_token(&self, name: &str, token: &str) -> bool {
        self.get_all(name).any(|value| {
            value
                .split(|&b| b == b',')
                .any(|item| trim(item).eq_ignore_ascii_case(token.as_bytes()))
        })
    }

    /// True if a list of entity tags, such as If-None-Match, contains this
    /// one or is an asterisk. The tag includes its quotes. Weak and strong
    /// tags compare equal, as RFC 9110 requires for If-None-Match. If-Match
    /// needs a strong comparison instead. A malformed list ends there.
    pub fn matches_etag(&self, name: &str, etag: &str) -> bool {
        let wanted = etag.strip_prefix("W/").unwrap_or(etag).as_bytes();
        self.get_all(name).any(|mut rest| {
            loop {
                while let [b' ' | b'\t' | b',', tail @ ..] = rest {
                    rest = tail;
                }
                if rest == b"*" {
                    return true;
                }
                rest = rest.strip_prefix(b"W/").unwrap_or(rest);
                let Some(text) = rest.strip_prefix(b"\"") else {
                    return false;
                };
                // A tag may contain commas.
                let Some(end) = text.iter().position(|&b| b == b'"') else {
                    return false;
                };
                if &rest[..end + 2] == wanted {
                    return true;
                }
                rest = &rest[end + 2..];
            }
        })
    }

    /// Names and values in wire order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.raw().map(|(name, value)| (as_text(name), value))
    }
}

/// Names are tokens, so they are ASCII.
#[expect(
    clippy::expect_used,
    reason = "append and from_hpack only admit ASCII tokens as field names"
)]
fn as_text(name: &[u8]) -> &str {
    str::from_utf8(name).expect("names are checked when they are added")
}

#[cfg(test)]
mod tests {
    #[test]
    fn incoming_reports_only_the_partial_length_and_discards_the_open_line() {
        let mut incoming = super::Incoming::new();
        incoming.begin();
        incoming.target(32).0.extend_from_slice(b"secret");
        let debug = alloc::format!("{incoming:?}");
        assert!(debug.contains("line: 6"));
        assert!(!debug.contains("secret"));
        incoming.finish();
        assert!(incoming.is_empty());
        assert!(incoming.line().is_empty());
    }

    #[test]
    fn fixed_content_types_act_like_the_same_owned_fields() {
        use super::Headers;
        for (mut fixed, value) in [
            (Headers::plain_text(), "text/plain; charset=utf-8"),
            (Headers::json(), "application/json"),
        ] {
            let mut owned = Headers::from_pairs([("Content-Type", value)]).unwrap();
            assert_eq!(fixed, owned);
            assert_eq!(fixed.get_only("CONTENT-TYPE"), Some(value));
            assert_eq!(fixed.clone(), owned);
            assert!(fixed.append("other", "bad\r\nvalue").is_err());
            assert!(fixed.text.is_empty());
            for headers in [&mut fixed, &mut owned] {
                headers.append("X-Other", "kept").unwrap();
                headers.set("content-type", "new").unwrap();
            }
            assert_eq!(fixed, owned);
            assert_eq!(
                fixed.iter().collect::<std::vec::Vec<_>>(),
                [
                    ("X-Other", b"kept".as_slice()),
                    ("content-type", b"new".as_slice()),
                ]
            );
        }
        let mut fixed = Headers::json();
        fixed.remove("content-type");
        assert!(fixed.is_empty());
    }

    #[test]
    fn a_head_in_one_piece_gets_one_buffer_of_its_size() {
        let input = b"GET /a HTTP/1.1\r\nHost: example.org\r\nAccept: text/html\r\nUser-Agent: test\r\n\r\n";
        let (_, head) = crate::RequestParser::new(crate::Limits::default())
            .parse(input)
            .unwrap();
        let headers = head.unwrap().headers;
        let needed = headers.text.len();
        // One prefix for the empty line, and a carriage return for each field.
        let most = needed + super::PREFIX + headers.len();
        assert!((needed..=most).contains(&headers.text.capacity()));
    }
}
