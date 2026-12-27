//! Ordered header fields that cannot contain a line break.
use super::redact::Value;
use std::fmt;

/// Why a header field was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
impl std::error::Error for InvalidHeader {}

/// Header fields in wire order. Names compare without case. Every stored
/// field has been validated, so encoding one cannot inject another line.
///
/// Debug output hides the values of fields that carry credentials, such as
/// Authorization, Cookie and Set-Cookie, and of others whose name suggests it,
/// such as X-Api-Key. Use [mark_sensitive](Self::mark_sensitive) for the rest.
/// It also hides user information and queries in Location, Referer and similar
/// fields. The accessors return every value unchanged.
#[derive(Clone, Default)]
pub struct Headers {
    fields: Vec<(String, Vec<u8>)>,
    /// Further names whose values Debug hides.
    sensitive: Vec<String>,
}

/// Compares names and values in order. Marks do not count.
impl PartialEq for Headers {
    fn eq(&self, other: &Self) -> bool {
        self.fields == other.fields
    }
}
impl Eq for Headers {}

impl fmt::Debug for Headers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let fields = self.iter().map(|(name, value)| {
            let marked = |other: &String| other.eq_ignore_ascii_case(name);
            let marked = self.sensitive.iter().any(marked);
            let value = Value {
                name,
                value,
                marked,
            };
            (name, value)
        });
        f.debug_map().entries(fields).finish()
    }
}

impl Headers {
    /// Create an empty list.
    pub fn new() -> Self {
        Self::default()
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
        self.fields.len()
    }

    /// True without any field.
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    /// Add a field after the existing ones. Spaces and tabs around the
    /// value are removed. An invalid field leaves the list unchanged.
    pub fn append(&mut self, name: &str, value: impl AsRef<[u8]>) -> Result<(), InvalidHeader> {
        if !is_token(name.as_bytes()) {
            return Err(InvalidHeader::Name);
        }
        let value = trim(value.as_ref());
        if !value.iter().all(|&b| super::framing::is_text(b)) {
            return Err(InvalidHeader::Value);
        }
        self.fields.push((name.to_owned(), value.to_vec()));
        Ok(())
    }

    /// Replace every field of this name with one value.
    pub fn set(&mut self, name: &str, value: impl AsRef<[u8]>) -> Result<(), InvalidHeader> {
        self.append(name, value)?;
        let last = self.fields.len() - 1;
        let mut index = 0;
        self.fields.retain(|(other, _)| {
            index += 1;
            index - 1 == last || !other.eq_ignore_ascii_case(name)
        });
        Ok(())
    }

    /// Hide the values of this name in Debug output. This covers present and
    /// later fields of this list and of its clones. Case is ignored.
    pub fn mark_sensitive(&mut self, name: &str) {
        self.sensitive.push(name.to_owned());
    }

    /// Remove every field of this name.
    pub fn remove(&mut self, name: &str) {
        self.retain(|other| !other.eq_ignore_ascii_case(name));
    }

    /// Keep only fields whose name is accepted.
    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.fields.retain(|(name, _)| keep(name));
    }

    /// First value of this name.
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.get_all(name).next()
    }

    /// First value of this name if it is valid UTF-8.
    pub fn get_str(&self, name: &str) -> Option<&str> {
        self.get(name).and_then(|v| std::str::from_utf8(v).ok())
    }

    /// The value of this name if there is exactly one and it is UTF-8.
    pub fn get_only(&self, name: &str) -> Option<&str> {
        let mut values = self.get_all(name);
        let (Some(value), None) = (values.next(), values.next()) else {
            return None;
        };
        std::str::from_utf8(value).ok()
    }

    /// Every value of this name in wire order.
    pub fn get_all<'a, 'n>(
        &'a self,
        name: &'n str,
    ) -> impl Iterator<Item = &'a [u8]> + use<'a, 'n> {
        self.iter()
            .filter(move |(other, _)| other.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    }

    /// True if any field has this name.
    pub fn contains(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// True if a comma-separated list field contains this token. Case is
    /// ignored, so do not use this for values such as entity tags.
    pub fn has_token(&self, name: &str, token: &str) -> bool {
        self.get_all(name)
            .flat_map(|value| value.split(|&b| b == b','))
            .any(|item| trim(item).eq_ignore_ascii_case(token.as_bytes()))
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
        self.fields.iter().map(|(n, v)| (n.as_str(), v.as_slice()))
    }
}

pub(crate) fn is_token(bytes: &[u8]) -> bool {
    let symbol = |b: &u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(b);
    !bytes.is_empty() && bytes.iter().all(symbol)
}

pub(crate) fn trim(mut bytes: &[u8]) -> &[u8] {
    while let [b' ' | b'\t', rest @ ..] = bytes {
        bytes = rest;
    }
    while let [rest @ .., b' ' | b'\t'] = bytes {
        bytes = rest;
    }
    bytes
}
