//! Keep h2 and its Tokio dependencies out of the protocol crate, even in tests.
use bytes::BytesMut;
use h2::frame::{Head, Headers, Kind};
use ritsu_http_proto::h2::hpack::{encode, Block, Decoder, Field};

fn compare(headers: Headers, expected: &[Field]) {
    let (pseudo, regular) = headers.into_parts();
    let mut seen = 0;
    for field in expected {
        let value = match field.name.as_slice() {
            b":status" => pseudo.status.as_ref().unwrap().as_str().as_bytes(),
            b":method" => pseudo.method.as_ref().unwrap().as_str().as_bytes(),
            b":scheme" => pseudo.scheme.as_ref().unwrap().as_bytes(),
            b":path" => pseudo.path.as_ref().unwrap().as_bytes(),
            b":authority" => pseudo.authority.as_ref().unwrap().as_bytes(),
            name => {
                seen += 1;
                regular[std::str::from_utf8(name).unwrap()].as_bytes()
            }
        };
        assert_eq!(value, field.value);
    }
    assert_eq!(regular.len(), seen);
}

#[test]
fn appendix_c_and_literal_reencoding_agree_with_h2() {
    for section in 3..=6 {
        let mut native = Decoder::default();
        let mut reference = Default::default();
        for i in 1..=3 {
            let mut wire =
                std::fs::read(format!("../../fuzz/corpus/hpack/c{section}-{i}")).unwrap();
            if section >= 5 && i == 1 {
                wire.splice(..0, [63, 225, 1]); // 256-byte response table
            }
            let fields = native.decode(Block::Head, &wire).unwrap();
            for (bytes, context) in [
                (wire, &mut reference),
                (
                    encode(Block::Head, &fields).unwrap(),
                    &mut Default::default(),
                ),
            ] {
                let head = Head::new(Kind::Headers, 4, 1.into());
                let (mut headers, mut src) =
                    Headers::load(head, BytesMut::from(&bytes[..]), 0).unwrap();
                headers.load_hpack(&mut src, 65536, context).unwrap();
                assert!(src.is_empty());
                compare(headers, &fields);
            }
        }
    }
}
