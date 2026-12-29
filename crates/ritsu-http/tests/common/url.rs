//! Properties of URLs that hold for any input. Shared by tests/url.rs and the fuzz
//! target.
use ritsu_http::{proto::*, Url};

/// An accepted URL is written in a form that means the same, and references
/// resolve to URLs with the same property.
pub fn url(text: &str, reference: &str) {
    let stable = |url: &Url| {
        assert_eq!(Url::parse(&url.to_string()).as_ref(), Ok(url));
        assert!(url.target().starts_with('/'));
        assert!(url.target().bytes().all(|b| b.is_ascii_graphic()));
        let path = url.target().split('?').next().unwrap().to_ascii_lowercase();
        let mut segments = path.split('/').map(|segment| segment.replace("%2e", "."));
        assert!(!segments.any(|segment| segment == "." || segment == ".."));
        assert_ne!(url.origin().port(), 0);
        // Whatever a URL contains can be sent.
        let host = Headers::from_pairs([("Host", url.origin().authority())]).unwrap();
        let mut out = Vec::new();
        let none = BodyLength::None;
        encode_request(&mut out, &Method::Get, url.target(), &host, none, None).unwrap();
        let mut parser = RequestParser::new({
            let mut limits = Limits::default();
            limits.start_line = usize::MAX;
            limits.header_line = usize::MAX;
            limits.head_bytes = usize::MAX;
            limits
        });
        let head = parser.parse(&out).unwrap().1.unwrap();
        assert_eq!(head.target, url.target());
    };
    if let Ok(base) = Url::parse(text) {
        stable(&base);
        if let Ok(joined) = base.join(reference) {
            stable(&joined);
        }
    }
}

/// Raw input is a URL, a newline and a reference.
pub fn raw(data: &[u8]) {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let (url, reference) = text.split_once('\n').unwrap_or((text, "../x?y"));
    self::url(url, reference);
}
