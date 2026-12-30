use ritsu_ws::{
    handshake::{HeadError, RequestReader},
    Config,
};
use std::time::Duration;

#[test]
fn handshake_size_line_and_field_ceilings_are_inclusive() {
    for (input, error) in [
        ("GET / HTTP/1.1\n", HeadError::LineEnding),
        ("GET / HTTP/1.1\r\n\r\n", HeadError::Field),
        (
            "GET / HTTP/1.1\r\nHost: a\r\nHost: b\r\n\r\n",
            HeadError::Field,
        ),
        ("GET / HTTP/1.1\r\nBad Field: a\r\n\r\n", HeadError::Field),
    ] {
        assert_eq!(
            RequestReader::new().feed(input.as_bytes()).unwrap_err(),
            error
        );
    }
    let prefix = "GET / HTTP/1.1\r\nHost: a\r\n";
    let check = |fields: String, accepted: bool| {
        let head = format!("{prefix}{fields}\r\n");
        let result = RequestReader::new().feed(head.as_bytes());
        if accepted {
            assert_eq!(result.unwrap().unwrap().0, head.len());
        } else {
            assert!(matches!(result, Err(HeadError::TooLarge)));
        }
    };
    for extra in [0, 1] {
        check("X: a\r\n".repeat(99 + extra), extra == 0);
        check(
            format!("X: {}\r\n", "a".repeat(8192 - 3 + extra)),
            extra == 0,
        );
        let first = format!("X: {}\r\nY: ", "a".repeat(8192 - 3));
        let remaining = 16384 - prefix.len() - first.len() - 4;
        check(
            format!("{first}{}\r\n", "b".repeat(remaining + extra)),
            extra == 0,
        );
    }
}

#[test]
fn documented_frame_buffer_and_timer_defaults() {
    let c = Config::default();
    assert_eq!(c.limits.max_frame, 16 << 20);
    assert_eq!(c.limits.max_message, 16 << 20);
    assert_eq!(c.read_buffer, 16 << 10);
    assert_eq!(c.write_buffer, 64 << 10);
    assert_eq!(c.read_ahead, 64 << 10);
    assert_eq!(c.fragment_size, None);
    assert_eq!(c.close_timeout, Duration::from_secs(5));
    assert_eq!(c.handshake_timeout, Some(Duration::from_secs(10)));
    assert_eq!(c.send_timeout, Some(Duration::from_secs(60)));
    assert_eq!(c.server_close_timeout, Duration::from_secs(1));
    assert_eq!(c.ping_interval, Some(Duration::from_secs(20)));
    assert_eq!(c.idle_timeout, Some(Duration::from_secs(60)));
    assert_eq!(c.message_timeout, Some(Duration::from_secs(300)));
}

#[test]
fn control_opcodes_and_message_boundaries() {
    use ritsu_ws::frame::{Decoder, Limits, Opcode, Role};
    use ritsu_ws::{CloseCode, CloseFrame};
    for op in [Opcode::Ping, Opcode::Pong, Opcode::Close] {
        assert!(op.is_control());
    }
    for op in [Opcode::Continuation, Opcode::Text, Opcode::Binary] {
        assert!(!op.is_control());
    }
    let mut decoder = Decoder::new(Role::Client, Limits::default());
    assert!(decoder.is_idle());
    decoder.decode(&mut [0x01, 1, b'a']).unwrap();
    assert!(!decoder.is_idle());
    decoder.decode(&mut [0x80, 0]).unwrap();
    assert!(decoder.is_idle());
    let reason = format!("{}x", "é".repeat(61));
    let frame = CloseFrame::new(CloseCode::NORMAL, &reason).unwrap();
    assert_eq!(frame.reason(), reason);
    assert_eq!(frame.to_bytes().len(), 125);
    assert!(CloseFrame::new(CloseCode::NORMAL, "é".repeat(62)).is_err());
}

#[test]
fn handshake_accessors_keep_case_target_and_repeated_fields() {
    use ritsu_ws::handshake::{ClientRequest, UpgradeRequest};
    let fields = [("X", b"1".as_slice()), ("x", b"2".as_slice())];
    let request = UpgradeRequest::new("Get", "/a?b", fields);
    assert_eq!(request.method(), "Get");
    assert_eq!(request.target(), "/a?b");
    assert_eq!(request.headers().collect::<Vec<_>>(), fields);
    let client = ClientRequest::new("example.org", "/a?b").start().unwrap();
    assert_eq!(client.target(), "/a?b");
    assert!(client
        .headers()
        .any(|(name, value)| name.eq_ignore_ascii_case("host") && value == "example.org"));
}
