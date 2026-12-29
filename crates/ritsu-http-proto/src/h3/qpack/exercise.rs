use super::{decode, encode, Block, Instructions};

pub fn exercise(data: &[u8]) {
    for kind in [Block::Head, Block::Trailers] {
        if let Ok(fields) = decode(kind, data) {
            assert!(fields.len() <= 100);
            let mut used = 0;
            for f in &fields {
                let bytes = f.name.len() + f.value.len();
                assert!(bytes <= 8192);
                used += 32 + bytes;
            }
            assert!(
                used <= match kind {
                    Block::Head => 65536,
                    Block::Trailers => 8192,
                }
            );
            let wire = encode(kind, &fields).unwrap();
            assert!(wire.len() <= 65536);
            assert!(decode(kind, &wire).unwrap() == fields);
        }
    }
    for mut whole in [Instructions::encoder(), Instructions::decoder()] {
        let mut pieces = whole;
        let expected = whole.feed(data);
        for chunk in data.chunks(1 + data.last().copied().unwrap_or(0) as usize % 10) {
            let _ = pieces.feed(chunk);
        }
        assert_eq!(pieces.feed(&[]), expected);
        assert_eq!(pieces, whole);
    }
}
