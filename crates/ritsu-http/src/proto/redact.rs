//! What Debug output leaves out, so that logs do not collect credentials.
use std::{borrow::Cow, fmt};

const HIDDEN: &str = "<redacted>";

/// Parts of names that announce a credential, in lower case. Received fields
/// carry no marks, so unknown names are judged by their words. Hiding a
/// harmless value costs less than showing a secret one.
const WORDS: [&str; 10] = [
    "authorization",
    "auth-",
    "cookie",
    "token",
    "secret",
    "password",
    "api-key",
    "apikey",
    "session",
    "signature",
];

pub(super) fn is_sensitive(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    // The only field in which a browser can send a token with a WebSocket.
    name == "sec-websocket-protocol" || WORDS.iter().any(|word| name.contains(word))
}

/// The value of a field, unless its name is marked or announces a secret.
pub(super) struct Value<'a> {
    pub name: &'a str,
    pub value: &'a [u8],
    pub marked: bool,
}

impl fmt::Debug for Value<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.marked || is_sensitive(self.name) {
            return f.write_str(HIDDEN);
        }
        let holds_url = ["location", "content-location", "referer", "link", "refresh"]
            .iter()
            .any(|name| self.name.eq_ignore_ascii_case(name));
        let text = self.value.escape_ascii().to_string();
        let text = if holds_url { url(&text) } else { text.into() };
        write!(f, "\"{text}\"")
    }
}

/// A target or URL without user information, query and fragment. All three can
/// carry tokens. The path stays, although an application can put one there.
pub(crate) fn url(text: &str) -> Cow<'_, str> {
    let end = text.find(['?', '#']).map_or(text.len(), |at| at + 1);
    let (shown, rest) = text.split_at(end);
    let authority = shown.find("//").map_or(shown.len(), |at| at + 2);
    let slash = shown[authority..].find('/');
    let slash = slash.map_or(shown.len(), |at| authority + at);
    let user = shown[authority..slash].rfind('@').map(|at| authority + at);
    if user.is_none() && rest.is_empty() {
        return text.into();
    }
    let mut out = shown[..authority].to_owned();
    if user.is_some() {
        out.push_str(HIDDEN);
    }
    out.push_str(&shown[user.unwrap_or(authority)..]);
    if !rest.is_empty() {
        out.push_str(HIDDEN);
    }
    out.into()
}
