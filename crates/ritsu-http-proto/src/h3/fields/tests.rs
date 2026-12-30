use super::{check::validate, Field};

fn field(name: &str, value: &str) -> Field {
    Field {
        name: name.as_bytes().to_vec(),
        value: value.as_bytes().to_vec(),
        sensitive: false,
    }
}

// Check the slots before projection, which independently rejects malformed heads.
#[test]
fn section_validation_precedes_projection() {
    let head = [
        field(":method", "OPTIONS"),
        field(":scheme", "h3+test"),
        field(":path", "*"),
        field(":authority", "example.org"),
    ];
    assert!(validate(&head, false).is_some());
    for host in ["", ":80"] {
        let mut host_only = head[..3].to_vec();
        host_only.push(field("host", host));
        assert!(validate(&host_only, false).is_none());
    }
    let mut list = head.to_vec();
    list.extend([
        field("host", "EXAMPLE.org"),
        field("te", "Trailers"),
        field("content-length", "12,12 , 12,\t12"),
        field("x", "a b\tc"),
    ]);
    assert_eq!(validate(&list, false).unwrap().length, Some(12));
    for i in 0..head.len() {
        let mut missing = head.to_vec();
        missing.remove(i);
        assert!(validate(&missing, false).is_none());
    }
    for (i, value) in [
        (1, "3h"),
        (2, "relative"),
        (3, ":80"),
        (4, "example.com"),
        (5, "trailerx"),
    ] {
        let mut invalid = list.clone();
        invalid[i].value = value.as_bytes().to_vec();
        assert!(validate(&invalid, false).is_none());
    }
    for (name, value) in [
        (":path", "/"),
        ("connection", "close"),
        ("host", "x"),
        ("content-length", "0"),
        ("x", "x "),
        ("x", "\tx"),
        ("x", "a\nb"),
        ("X", "y"),
    ] {
        assert!(validate(&[field(name, value)], true).is_none());
    }
}
