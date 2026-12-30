use ritsu_ws::{
    handshake::{HeadError, RequestReader},
    Config,
};
use std::time::Duration;

#[test]
fn handshake_size_line_and_field_ceilings_are_inclusive() {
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
