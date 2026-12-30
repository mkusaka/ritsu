//! The part of URL syntax an HTTP client needs.
#[path = "url_steps.rs"]
mod steps;
use ritsu_http_proto::{valid_host, without_query};
use std::fmt;

#[path = "origin_steps.rs"]
pub(crate) mod origins;
pub use origins::{Origin, Scheme};

impl Scheme {
    fn name(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
        }
    }
    fn port(self) -> u16 {
        origins::port(self, None)
    }
}

impl Origin {
    /// The scheme.
    pub fn scheme(&self) -> Scheme {
        self.scheme
    }

    /// Lowercase host name or address. An IPv6 address keeps its brackets.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The explicit port or the default of the scheme.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The value of a Host field. A default port is omitted.
    pub fn authority(&self) -> String {
        if self.port == self.scheme.port() {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// The text is not an absolute http or https URL without user information,
/// or it contains characters that must be percent-encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidUrl;
impl fmt::Display for InvalidUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid or unsupported URL")
    }
}
impl std::error::Error for InvalidUrl {}

/// An absolute http or https URL without its fragment.
///
/// Display writes the whole URL, which can be parsed again. A query can carry
/// a token, so use Debug for logs, which leaves the query out.
#[derive(Clone, PartialEq, Eq)]
pub struct Url {
    origin: Origin,
    target: String,
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let scheme = self.origin.scheme.name();
        write!(f, "{scheme}://{}{}", self.origin.authority(), self.target)
    }
}

impl fmt::Debug for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Url({})", without_query(&self.to_string()))
    }
}

impl Url {
    /// Parse an absolute URL. User information is rejected, since sending
    /// it would leak credentials and ignoring it would hide a mistake.
    ///
    /// The segments `.` and `..` of the path are resolved, also if their dots
    /// are written as `%2e`. Nothing else is decoded, so a server may still read
    /// `..%2f` or a backslash as a way up.
    pub fn parse(text: &str) -> Result<Self, InvalidUrl> {
        let text = text.split('#').next().unwrap_or_default();
        let (scheme, rest) = text.split_once("://").ok_or(InvalidUrl)?;
        let scheme = [Scheme::Http, Scheme::Https]
            .into_iter()
            .find(|known| scheme.eq_ignore_ascii_case(known.name()))
            .ok_or(InvalidUrl)?;
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, target) = rest.split_at(end);
        if !valid_host(authority.as_bytes()) {
            return Err(InvalidUrl);
        }
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) if !port.ends_with(']') => (host, port),
            _ => (authority, ""),
        };
        let explicit = match port {
            "" => None,
            digits => Some(digits.parse().map_err(|_| InvalidUrl)?),
        };
        let port = origins::port(scheme, explicit);
        let target = match target.starts_with('/') {
            true => target.to_owned(),
            false => format!("/{target}"),
        };
        if host.is_empty() || port == 0 {
            return Err(InvalidUrl);
        }
        let target = normal(target)?;
        let origin = Origin {
            scheme,
            host: host.to_ascii_lowercase(),
            port,
        };
        Ok(Self { origin, target })
    }

    /// Resolve a reference such as the value of a Location field.
    pub fn join(&self, reference: &str) -> Result<Self, InvalidUrl> {
        let reference = reference.split('#').next().unwrap_or_default();
        if let Some(rest) = reference.strip_prefix("//") {
            return Self::parse(&format!("{}://{rest}", self.origin.scheme.name()));
        }
        let first = reference.split(['/', '?']).next().unwrap_or_default();
        if first.contains(':') {
            return Self::parse(reference);
        }
        let base = self.target.split('?').next().unwrap_or_default();
        let merged = match reference.as_bytes().first() {
            None => self.target.clone(),
            Some(b'/') => reference.to_owned(),
            Some(b'?') => format!("{base}{reference}"),
            Some(_) => {
                let directory = base.rfind('/').map_or("/", |end| &base[..=end]);
                format!("{directory}{reference}")
            }
        };
        Ok(Self {
            origin: self.origin.clone(),
            target: normal(merged)?,
        })
    }

    /// Where to connect.
    pub fn origin(&self) -> &Origin {
        &self.origin
    }

    /// Path without dot segments, and query, as sent in a request line.
    pub fn target(&self) -> &str {
        &self.target
    }
}

/// Check a target and remove the dot segments of its path. The query stays as it is.
fn normal(target: String) -> Result<String, InvalidUrl> {
    if !steps::graphic(target.as_bytes()) {
        return Err(InvalidUrl);
    }
    let (path, query) = target.split_at(target.find('?').unwrap_or(target.len()));
    if path.split('/').all(|segment| dots(segment) == 0) {
        return Ok(target);
    }
    Ok(remove_dots(path) + query)
}

/// 1 for a segment that means `.`, 2 for `..` and 0 for any other. An encoded
/// dot is the same as a plain one (RFC 3986, section 6.2.2.2).
fn dots(segment: &str) -> usize {
    let is = |form: &&str| segment.eq_ignore_ascii_case(form);
    if [".", "%2e"].iter().any(is) {
        1
    } else if ["..", ".%2e", "%2e.", "%2e%2e"].iter().any(is) {
        2
    } else {
        0
    }
}

fn remove_dots(path: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    let mut segments = path.split('/').skip(1).peekable();
    while let Some(segment) = segments.next() {
        let last = segments.peek().is_none();
        steps::push_segment(&mut kept, segment, dots(segment), last);
    }
    format!("/{}", kept.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_and_pool_keys_agree() {
        for (left, right, equal) in [
            ("HTTP://Example/x", "http://example:80/y", true),
            ("https://[ABCD::1]", "https://[abcd::1]:443/", true),
            ("http://a:443", "https://a", false),
            ("http://a", "http://a:81", false),
            ("http://a", "http://b", false),
            ("http://[::1]", "http://[0::1]", false),
        ] {
            let a = Url::parse(left).unwrap();
            let b = Url::parse(right).unwrap();
            assert_eq!(a.origin().same_as(b.origin()), equal);
            let pool = std::collections::HashMap::from([(a.origin().clone(), ())]);
            assert_eq!(pool.contains_key(b.origin()), equal);
        }
    }

    #[test]
    fn urls_split_into_origin_and_target() {
        for (text, authority, target) in [
            ("http://Example.com", "example.com", "/"),
            ("HTTP://a:80/x?y#z", "a", "/x?y"),
            ("https://a:80?q", "a:80", "/?q"),
            ("http://[::1]:8080/", "[::1]:8080", "/"),
            ("https://[::1]", "[::1]", "/"),
            ("http://a:/", "a", "/"),
            ("http://a/public/../admin", "a", "/admin"),
            ("http://a/b/./c/..", "a", "/b/"),
            ("http://a/../../b//c", "a", "/b//c"),
            ("http://a/b/%2e%2E/c/.%2e/%2E./%2e/d", "a", "/d"),
            (
                "http://a/b/..%2fc/%2e%2e%2e/..d/.e",
                "a",
                "/b/..%2fc/%2e%2e%2e/..d/.e",
            ),
            ("http://a/b/../c?x/../%2e%2e/y", "a", "/c?x/../%2e%2e/y"),
            ("http://a?x/../y", "a", "/?x/../y"),
        ] {
            let url = Url::parse(text).unwrap();
            assert_eq!(
                (&*url.origin().authority(), url.target()),
                (authority, target)
            );
            assert_eq!(Url::parse(&url.to_string()), Ok(url));
        }
        for text in [
            "",
            "a",
            "/x",
            "ftp://a/",
            "http:/a",
            "http://",
            "http:///x",
            "http://u@a/",
            "http://u:p@a/",
            "http://a:0/",
            "http://a:65536/",
            "http://a:b/",
            "http://a b/",
            "http://a/ b",
            "http://a/ b/../c",
            "http://a/\r\nX: y",
            "http://a\r\n/",
            "http://a/\u{e9}",
            "http://[::1/",
            "http://a\\@b/",
        ] {
            assert_eq!(Url::parse(text), Err(InvalidUrl), "{text:?}");
        }
    }

    #[test]
    fn references_resolve_against_the_current_url() {
        let base = Url::parse("http://a:81/b/c/d;p?q").unwrap();
        for (reference, expected) in [
            ("g", "http://a:81/b/c/g"),
            ("./g/", "http://a:81/b/c/g/"),
            ("/g?x/../y", "http://a:81/g?x/../y"),
            ("//g/h", "http://g/h"),
            ("?y", "http://a:81/b/c/d;p?y"),
            ("", "http://a:81/b/c/d;p?q"),
            ("#s", "http://a:81/b/c/d;p?q"),
            ("..", "http://a:81/b/"),
            ("../../../g", "http://a:81/g"),
            ("/a//b/./c", "http://a:81/a//b/c"),
            ("https://A/", "https://a/"),
            ("https://A/b/../c", "https://a/c"),
            ("//g/b/../c", "http://g/c"),
            ("%2E%2e/g", "http://a:81/b/g"),
        ] {
            let joined = base.join(reference).unwrap();
            assert_eq!(joined.to_string(), expected, "{reference:?}");
        }
        for reference in [
            "mailto:x",
            "javascript:alert(1)",
            "//u@g/",
            "/\r\nX: y",
            "g h",
            "g h/../x",
        ] {
            assert_eq!(base.join(reference), Err(InvalidUrl), "{reference:?}");
        }
    }
}
