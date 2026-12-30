use ritsu_http_proto::{encode_last_chunk, Headers};

#[test]
fn connection_controls_cannot_be_trailers() {
    for name in ["Keep-Alive", "Proxy-Connection"] {
        let mut headers = Headers::new();
        headers.append(name, "x").unwrap();
        assert!(encode_last_chunk(&mut Vec::new(), &headers).is_err());
    }
}
