//! Generated heads for the comparison of the parsers in ritsu-ws and ritsu-http.
#[path = "common/heads.rs"]
mod heads;

use heads::both;
use proptest::{
    collection::vec,
    prelude::*,
    sample::{select, Index},
    test_runner::{Config, FileFailurePersistence},
};

fn config() -> Config {
    Config {
        failure_persistence: Some(Box::new(FileFailurePersistence::WithSource("regressions"))),
        ..Config::default()
    }
}

const NEEDED: &str = "Host: a\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
    Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n";
const ANSWER: &str = "Upgrade: websocket\r\nConnection: Upgrade\r\n\
    Sec-WebSocket-Accept: AAAAAAAAAAAAAAAAAAAAAAAAAAA=\r\n";

/// Lines on which parsers are known to disagree.
fn line() -> impl Strategy<Value = String> {
    let odd = select(vec![
        "Content-Length: 0\r\n",
        "Content-Length: 5\r\n",
        "Content-Length: 00\r\n",
        "Content-Length: 0, 0\r\n",
        "Content-Length: +0\r\n",
        "Content-Length : 0\r\n",
        "Content-Length:\r\n",
        "Transfer-Encoding: chunked\r\n",
        "Transfer-Encoding: identity\r\n",
        "Transfer-Encoding:\r\n",
        "Host: a\r\n",
        "Host: b\r\n",
        "Host: a:80:80\r\n",
        "Host: [::1]\r\n",
        "Host: [x]\r\n",
        "Host:\r\n",
        "Connection: keep-alive, upgrade\r\n",
        "Connection: close\r\n",
        "Upgrade: h2c, websocket\r\n",
        "Sec-WebSocket-Protocol: chat\r\n",
        "Sec-WebSocket-Protocol: chat, b\r\n",
        "Sec-WebSocket-Extensions: x\r\n",
        " folded\r\n",
        "\tfolded\r\n",
        "A: b\n",
        "A: b\r",
        "A: b\r\r\n",
        "\r\n",
        "\n",
    ]);
    prop_oneof![
        3 => odd.prop_map(str::to_owned),
        2 => "[!-9;-~]{0,5}[ \t]?:[ \t]{0,2}[ -~\t]{0,9}[ \t]{0,2}\r\n",
        1 => "[\\x00-\\x7f]{0,6}:[\\x00-\u{ff}]{0,6}\r\n",
    ]
}

fn start() -> impl Strategy<Value = String> {
    prop_oneof![
        4 => Just("GET /chat?a=b HTTP/1.1\r\n".to_owned()),
        4 => Just("HTTP/1.1 101 Switching Protocols\r\n".to_owned()),
        2 => "(\r\n)?(GET|POST|OPTIONS|CONNECT|x) (/|\\*|a|a:1|http://a/b|ws://a|//a/b|/a#b)[a-z/?:]{0,3} HTTP/1\\.1\r\n",
        1 => "GET / HTTP/[0-2]\\.?[0-9]?\r\n",
        1 => "HTTP/1\\.[0-9] [0-9]{2,4}( [ -~]{0,4})?\r\n",
        1 => "[ -~]{0,20}\r?\n",
    ]
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn heads_are_read_alike(
        start in start(),
        needed in select(vec!["", NEEDED, NEEDED, ANSWER, ANSWER]),
        lines in vec(line(), 0..5),
        at in any::<Index>(),
        rest in "(\r\n)?(\r\n)?[ -~]{0,5}",
        changes in vec((any::<Index>(), any::<u8>()), 0..3),
    ) {
        let mut lines = lines;
        lines.insert(at.index(lines.len() + 1), needed.to_owned());
        let mut input = (start + &lines.concat() + &rest).into_bytes();
        both(&input);
        for (at, byte) in changes {
            let at = at.index(input.len().max(1));
            if at < input.len() {
                input[at] = byte;
            }
        }
        both(&input);
    }
}

#[test]
fn sizes_differ_only_as_listed() {
    let head = |name: usize, value: usize, fields: usize| {
        let long = format!("{}: {}\r\n", "n".repeat(name), "v".repeat(value));
        format!(
            "GET / HTTP/1.1\r\n{NEEDED}{long}{}\r\nX",
            "A: b\r\n".repeat(fields)
        )
    };
    for input in [
        head(1, 8_188, 0),
        head(1, 8_189, 0),
        head(1, 8_190, 0),
        head(1, 16_000, 0),
        head(1, 17_000, 0),
        head(1, 8_000, 94),
        head(1, 1, 93),
        head(1, 1, 94),
        head(1, 1, 95),
        head(9_000, 1, 0),
    ] {
        both(input.as_bytes());
    }
}
