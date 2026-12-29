//! Ordered header fields that cannot contain a line break.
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
/// Debug output hides the values of Authorization, Proxy-Authorization, Cookie
/// and Set-Cookie, and of names passed to
/// [mark_sensitive](Self::mark_sensitive). It shows all others.
#[derive(Clone, Default)]
pub struct Headers {
    /// Entries in order, each with three lengths in front. See [Entry]. A
    /// parser also collects the next line behind them.
    text: Vec<u8>,
    /// Bytes of complete entries.
    end: usize,
    /// Further names whose values Debug hides.
    sensitive: Box<[String]>,
}

/// Three numbers in front of each entry: its whole length, that of the name
/// and that of the value. The name follows them and the value comes last. A
/// received line stays where it was read, so its colon lies between the two.
const PREFIX: usize = 12;

fn prefix(entry: usize, name: usize, value: usize) -> Option<[u8; PREFIX]> {
    // The first one is the largest.
    let entry = u32::try_from(entry).ok()?;
    let mut out = [0; PREFIX];
    out[..4].copy_from_slice(&entry.to_ne_bytes());
    out[4..8].copy_from_slice(&(name as u32).to_ne_bytes());
    out[8..].copy_from_slice(&(value as u32).to_ne_bytes());
    Some(out)
}

/// Splits complete entries off the front.
#[derive(Clone)]
pub(super) struct Entries<'a>(&'a [u8]);
impl<'a> Entries<'a> {
    /// The entry with its prefix, its name and its value.
    fn split(&mut self) -> Option<(usize, &'a [u8], &'a [u8])> {
        let (prefix, _) = self.0.split_first_chunk::<PREFIX>()?;
        let number = |at: usize| {
            let bytes = [prefix[at], prefix[at + 1], prefix[at + 2], prefix[at + 3]];
            u32::from_ne_bytes(bytes) as usize
        };
        let (entry, rest) = self.0.split_at(number(0));
        self.0 = rest;
        let name = &entry[PREFIX..PREFIX + number(4)];
        Some((entry.len(), name, &entry[entry.len() - number(8)..]))
    }
}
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

const SECRET: [&str; 4] = [
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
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
        let value = trim(value.as_ref());
        if !value.iter().all(|&b| super::framing::is_text(b)) {
            return Err(InvalidHeader::Value);
        }
        let size = PREFIX + name.len() + value.len();
        // More than 4 GiB in one field.
        let prefix = prefix(size, name.len(), value.len()).ok_or(InvalidHeader::Value)?;
        self.text.reserve(size);
        self.text.extend_from_slice(&prefix);
        self.text.extend_from_slice(name.as_bytes());
        self.text.extend_from_slice(value);
        self.end = self.text.len();
        Ok(())
    }

    /// Replace every field of this name with one value.
    pub fn set(&mut self, name: &str, value: impl AsRef<[u8]>) -> Result<(), InvalidHeader> {
        let last = self.end;
        self.append(name, value)?;
        self.keep(|at, other| at == last || !other.eq_ignore_ascii_case(name.as_bytes()));
        Ok(())
    }

    /// Hide the values of this name in Debug output. This covers present and
    /// later fields of this list and of its clones. Case is ignored.
    pub fn mark_sensitive(&mut self, name: &str) {
        let marks = std::mem::take(&mut self.sensitive).into_vec();
        self.sensitive = marks.into_iter().chain([name.to_owned()]).collect();
    }

    /// Remove every field of this name.
    pub fn remove(&mut self, name: &str) {
        self.keep(|_, other| !other.eq_ignore_ascii_case(name.as_bytes()));
    }

    /// Keep only fields whose name is accepted.
    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.keep(|_, name| keep(as_text(name)));
    }

    /// Move the entries to keep over the others. The first argument is where
    /// an entry began.
    fn keep(&mut self, mut keep: impl FnMut(usize, &[u8]) -> bool) {
        let (mut from, mut to) = (0, 0);
        while let Some((size, name, _)) = Entries(&self.text[from..self.end]).split() {
            if keep(from, name) {
                self.text.copy_within(from..from + size, to);
                to += size;
            }
            from += size;
        }
        self.text.truncate(to);
        self.end = to;
    }

    /// First value of this name. Another program can use the last one, so read a
    /// field that decides about access with [get_only](Self::get_only).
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
        self.raw()
            .filter(move |(other, _)| other.eq_ignore_ascii_case(name.as_bytes()))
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
        self.raw().map(|(name, value)| (as_text(name), value))
    }

    /// As [iter](Self::iter), without looking at the names.
    pub(super) fn raw(&self) -> Entries<'_> {
        Entries(&self.text[..self.end])
    }
}

/// Names are tokens, so they are ASCII.
fn as_text(name: &[u8]) -> &str {
    std::str::from_utf8(name).expect("names are checked when they are added")
}

/// Collects a received line behind the complete entries. It becomes an entry
/// where it is. Before the first field, the buffer holds the start line.
#[derive(Default)]
pub(super) struct Incoming {
    headers: Headers,
    /// Where the current line began.
    line: usize,
    fields: usize,
}

/// Lengths only. The text can hold a credential.
impl fmt::Debug for Incoming {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Incoming")
            .field("headers", &self.headers)
            .field("line", &self.line().len())
            .finish()
    }
}

impl Incoming {
    /// The buffer for a scanner, and the limit that keeps this line within
    /// the given one.
    pub fn target(&mut self, limit: usize) -> (&mut Vec<u8>, usize) {
        let limit = self.line.saturating_add(limit);
        (&mut self.headers.text, limit)
    }

    /// The current line so far.
    pub fn line(&self) -> &[u8] {
        &self.headers.text[self.line..]
    }

    /// True before anything was received.
    pub fn is_empty(&self) -> bool {
        self.headers.text.is_empty()
    }

    /// Prepare for text of this size, with the prefix of each line.
    pub fn reserve(&mut self, size: usize) {
        self.headers.text.reserve_exact(size);
    }

    /// Forget the start line and collect fields.
    pub fn begin(&mut self) {
        self.headers.text.clear();
        self.open();
    }

    fn open(&mut self) {
        self.headers.text.extend_from_slice(&[0; PREFIX]);
        self.line = self.headers.text.len();
    }

    /// Turn the current line into a field. Its colon is at this position and
    /// the limit is the largest number of fields.
    pub fn push(&mut self, colon: usize) -> Result<&[u8], InvalidHeader> {
        let line = &self.headers.text[self.line..];
        let (name, value) = (&line[..colon], trim(&line[colon + 1..]));
        if !is_token(name) {
            return Err(InvalidHeader::Name);
        }
        if !value.iter().all(|&b| super::framing::is_text(b)) {
            return Err(InvalidHeader::Value);
        }
        // Drop the space behind the value, so that it ends the entry.
        let blank = line[colon + 1..].iter().rev();
        let blank = blank.take_while(|b| matches!(b, b' ' | b'\t')).count();
        let blank = if value.is_empty() { 0 } else { blank };
        let start = self.headers.end;
        let size = PREFIX + line.len() - blank;
        let prefix = prefix(size, colon, value.len()).ok_or(InvalidHeader::Value)?;
        self.headers.text[start..start + PREFIX].copy_from_slice(&prefix);
        self.headers.text.truncate(start + size);
        self.headers.end = start + size;
        self.fields += 1;
        self.open();
        Ok(&self.headers.text[start + PREFIX..start + PREFIX + colon])
    }

    pub fn fields(&self) -> usize {
        self.fields
    }

    /// Drop the unused end of the buffer after the last field.
    pub fn finish(&mut self) {
        self.headers.text.truncate(self.headers.end);
        self.line = self.headers.end;
    }

    pub fn headers(&self) -> &Headers {
        &self.headers
    }

    /// Finish and hand over, ready for another head.
    pub fn take(&mut self) -> Headers {
        self.finish();
        std::mem::take(self).headers
    }
}

/// Room for a head that begins with this input. An incomplete one grows later.
pub(super) fn head_size(input: &[u8], max_fields: usize) -> usize {
    let mut lines = input.split(|&b| b == b'\n');
    let start = lines.next().map_or(0, <[u8]>::len);
    let fields = lines.take_while(|line| *line != b"\r").take(max_fields);
    // One more prefix is open when the empty line arrives.
    let fields = fields.map(|line| PREFIX + line.len()).sum::<usize>() + PREFIX;
    start.max(fields)
}

/// Whether this is a token, the grammar of names of fields, methods and
/// protocols.
pub fn is_token(bytes: &[u8]) -> bool {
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

#[cfg(test)]
mod tests {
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
