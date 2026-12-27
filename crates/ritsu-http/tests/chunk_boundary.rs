use ritsu_http::proto::{encode_chunk, encode_last_chunk, BodyEvent, ChunkedDecoder, Headers};

#[test]
fn empty_chunk_is_not_a_terminator_and_final_blank_is_consumed_once() {
    let mut output = b"prefix".to_vec();
    encode_chunk(&mut output, &[]);
    assert_eq!(output, b"prefix");
    encode_last_chunk(&mut output, &Headers::new()).unwrap();
    assert_eq!(output, b"prefix0\r\n\r\n");
    let suffix = b"HTTP/1.1 204 No Content\r\n\r\n";
    output.extend_from_slice(suffix);
    let wire = &output[6..];
    for split in 0..=wire.len() {
        let mut decoder = ChunkedDecoder::new(Default::default());
        let (used, event) = decoder.decode(&wire[..split], 1).unwrap();
        let total = if split < 5 {
            assert_eq!((used, event), (split, BodyEvent::NeedInput));
            let (more, end) = decoder.decode(&wire[split..], 1).unwrap();
            assert_eq!(end, BodyEvent::End);
            used + more
        } else {
            assert_eq!(event, BodyEvent::End);
            used
        };
        assert_eq!(&wire[total..], suffix);
        assert_eq!(decoder.decode(suffix, 1).unwrap(), (0, BodyEvent::End));
        assert!(decoder.trailers().is_empty());
    }
}
