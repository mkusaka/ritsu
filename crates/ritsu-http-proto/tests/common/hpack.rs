use ritsu_http_proto::h2::hpack::{encode, Block, Decoder};

fn check(decoder: &mut Decoder, role: Block, data: &[u8]) -> bool {
    let fields = match decoder.decode(role, data) {
        Err(e) => {
            assert!(decoder.decode(role, &[]).err() == Some(e));
            return false;
        }
        Ok(fields) => fields,
    };
    assert!(fields.len() <= 100);
    let mut used = 0;
    for field in &fields {
        let len = field.name.len() + field.value.len();
        assert!(len <= 8192);
        used += len + 32;
    }
    assert!(
        used <= match role {
            Block::Head => 65536,
            Block::Trailers => 8192,
        }
    );
    let wire = encode(role, &fields).unwrap();
    assert!(wire.len() <= used);
    let copy = Decoder::default().decode(role, &wire).unwrap();
    assert_eq!(copy.len(), fields.len());
    for (a, b) in fields.iter().zip(copy) {
        assert!(a.name == b.name && a.value == b.value);
        assert!(!a.sensitive || b.sensitive);
    }
    true
}

pub fn exercise(data: &[u8]) {
    let mut decoder = Decoder::default();
    if check(&mut decoder, Block::Head, data) {
        check(&mut decoder, Block::Trailers, data);
    }
    // Let a mutated second or third Appendix C block refer to earlier entries.
    for (first, second) in [
        (
            &include_bytes!("../../../../fuzz/corpus/hpack/c3-1")[..],
            &include_bytes!("../../../../fuzz/corpus/hpack/c3-2")[..],
        ),
        (
            &include_bytes!("../../../../fuzz/corpus/hpack/c5-1")[..],
            &include_bytes!("../../../../fuzz/corpus/hpack/c5-2")[..],
        ),
    ] {
        let mut decoder = Decoder::default();
        decoder.decode(Block::Head, first).unwrap();
        decoder.decode(Block::Head, second).unwrap();
        check(&mut decoder, Block::Head, data);
    }
    if let Some((&len, rest)) = data.split_first() {
        if let Some((a, b)) = rest.split_at_checked(len as usize) {
            let mut decoder = Decoder::default();
            if check(&mut decoder, Block::Head, a) {
                check(&mut decoder, Block::Head, b);
            }
        }
    }
}
