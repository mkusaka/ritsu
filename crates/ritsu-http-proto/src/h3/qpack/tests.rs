use super::*;
use alloc::{borrow::ToOwned, string::String, vec};
use Block::{Head, Trailers};

#[test]
fn stable_qpack_corpus_replay() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fuzz/corpus/qpack");
    let mut count = 0;
    for file in std::fs::read_dir(dir).unwrap() {
        exercise::exercise(&std::fs::read(file.unwrap().path()).unwrap());
        count += 1;
    }
    assert!(count > 0);
}

fn field(name: &[u8], value: &[u8], sensitive: bool) -> Field {
    Field {
        name: name.to_vec(),
        value: value.to_vec(),
        sensitive,
    }
}

#[test]
fn static_table_matches_rfc_9204_appendix_a() {
    // The fixture keeps the RFC's wrapped rows, omitting only the borders.
    let mut rows: Vec<(&str, String)> = Vec::new();
    for line in include_str!("rfc9204.txt").lines() {
        let cells: Vec<_> = line.split('|').map(str::trim).collect();
        if cells[1].is_empty() {
            let value = &mut rows.last_mut().unwrap().1;
            if value.ends_with(';') {
                value.push(' ');
            }
            value.push_str(cells[3]);
        } else {
            assert_eq!(cells[1].parse::<usize>().unwrap(), rows.len());
            rows.push((cells[2], cells[3].to_owned()));
        }
    }
    assert_eq!(rows.len(), 99);
    for (i, (name, value)) in rows.iter().enumerate() {
        let pair = (name.as_bytes(), value.as_bytes());
        assert_eq!(table::STATIC[i], pair);
        let mut wire = vec![0, 0, 192 + i.min(63) as u8];
        if i >= 63 {
            wire.push((i - 63) as u8);
        }
        let entry = [field(pair.0, pair.1, false)];
        assert!(decode(Head, &wire).unwrap() == entry);
        assert_eq!(encode(Head, &entry).unwrap(), wire);
        let mut named = vec![0, 0, 112 + i.min(15) as u8];
        if i >= 15 {
            named.push((i - 15) as u8);
        }
        named.extend_from_slice(b"\x01x");
        assert!(decode(Head, &named).unwrap() == [field(pair.0, b"x", true)]);
        let secret = [field(pair.0, pair.1, true)];
        let marked = encode(Head, &secret).unwrap();
        assert_eq!(marked[2] & 0xf8, 0x30);
        assert!(decode(Head, &marked).unwrap() == secret);
    }
}

#[test]
fn rfc_9204_b1_and_huffman_strings() {
    assert!(
        decode(Head, b"\0\0Q\x0b/index.html").unwrap() == [field(b":path", b"/index.html", false)]
    );
    // RFC 7541 C.4.1, used for both the literal name and value.
    let coded = b"\xf1\xe3\xc2\xe5\xf2\x3a\x6b\xa0\xab\x90\xf4\xff";
    let wire = [&b"\0\0\x3f\x05"[..], coded, b"\x8c", coded].concat();
    assert!(decode(Head, &wire).unwrap() == [field(b"www.example.com", b"www.example.com", true)]);
    assert!(decode(Head, &[0, 127, 128, 0, 193]).unwrap() == [field(b":path", b"/", false)]);
    assert!(
        decode(Head, &[0, 127, 128, 255, 255, 255, 255, 255, 255, 255, 63])
            .unwrap()
            .is_empty()
    );
}

#[test]
fn malformed_prefixes_dynamic_references_and_huffman_fail_closed() {
    assert_eq!(Error::DecompressionFailed as u64, 0x200);
    for wire in [
        &[][..],
        &[0],
        &[1, 0],
        &[0, 128],
        &[0, 127],
        &[0, 127, 129, 255, 255, 255, 255, 255, 255, 255, 63],
        &[0, 0, 255, 36],
        &[0, 0, 95, 84, 0],
        &[0, 0, 0, 0],
        &[0, 0, 16],
        &[0, 0, 64, 0],
        &[0, 0, 96, 0],
        &[0, 0, 128],
        &[0, 0, 255],
        &[0, 0, 39, 128],
        &[0, 0, 33],
        &[0, 0, 32, 2, 1],
        &[0, 0, 41, 255, 0],
        &[0, 0, 80, 129, 0],
        &[0, 0, 80, 132, 255, 255, 255, 255],
        &[0, 0, 255, 128, 128, 128, 128, 128, 128, 128, 128, 128, 0],
    ] {
        assert_eq!(
            decode(Head, wire).err(),
            Some(Error::DecompressionFailed),
            "{wire:?}"
        );
    }
}

#[test]
fn huffman_cannot_claim_more_than_the_remaining_budget() {
    // A one-byte name leaves 8191 bytes of per-field room for the value.
    let result = decode::decode(&table::STATIC, Head.limit(), b"\0\0\x21x\x80", &|_, out| {
        assert_eq!(out.len(), 8191);
        Ok(usize::MAX)
    });
    assert_eq!(result.err(), Some(Error::Limit));
}

#[test]
fn limits_include_every_occurrence() {
    let mut wire = vec![0, 0];
    wire.extend([192; 100]);
    let mut fields = decode(Head, &wire).unwrap();
    fields.push(field(b"", b"", false));
    wire.push(192);
    assert_eq!(encode(Head, &fields), Err(Error::Limit));
    assert_eq!(decode(Head, &wire).err(), Some(Error::Limit));
    assert_eq!(decode(Head, &[0; 65537]).err(), Some(Error::Limit));
    for (kind, count) in [(Head, 8), (Trailers, 1)] {
        let mut fs = vec![field(b"x", &[0; 8159], false); count];
        let wire = encode(kind, &fs).unwrap();
        assert!(decode(kind, &wire).unwrap() == fs);
        fs[0].value.push(1);
        assert_eq!(encode(kind, &fs), Err(Error::Limit));
        let mut longer = wire;
        longer[5] += 1;
        longer.insert(7 + 8159, 1);
        assert_eq!(decode(kind, &longer).err(), Some(Error::Limit));
    }
    let mut f = field(b"", &[0; 8192], true);
    assert!(encode(Head, std::slice::from_ref(&f)).is_ok());
    f.value.push(1);
    assert_eq!(encode(Head, &[f]), Err(Error::Limit));
    let mut bomb = vec![0, 0, 32, 255, 130, 39]; // 5121 compressed bytes of five-bit '0'
    bomb.extend([0; 5121]);
    assert_eq!(decode(Head, &bomb).err(), Some(Error::Limit));
}

proptest::proptest! {
    #[test]
    fn round_trip_octets(input in proptest::collection::vec((proptest::collection::vec(proptest::num::u8::ANY,0..160),proptest::collection::vec(proptest::num::u8::ANY,0..256),proptest::bool::ANY),0..16)) {
        let fields: Vec<_> = input.into_iter().map(|(name,value,sensitive)| Field{name,value,sensitive}).collect();
        let wire = encode(Trailers,&fields).unwrap();
        proptest::prop_assert!(decode(Trailers,&wire).unwrap() == fields);
    }
}

#[test]
fn indexed_and_literal_lines_spend_only_their_room() {
    // Static index 1 is :path /, five bytes for the name and one for the value.
    for (wire, size) in [
        (&[192][..], 10),
        (&[193], 6),
        (&[81, 0], 5),
        (&[33, b'x', 1, b'y'], 2),
    ] {
        let read = |room| line::line(&table::STATIC, wire, room, &expand);
        assert!(read(size).unwrap().1.is_empty());
        assert_eq!(read(size - 1).err(), Some(Error::Limit));
        assert_eq!(read(0).err(), Some(Error::Limit));
    }
    // Two empty fields spend exactly 64 bytes; the last Huffman string gets no scratch.
    decode::decode(&table::STATIC, 64, &[0, 0, 32, 0, 32, 128], &|_, out| {
        assert!(out.is_empty());
        Ok(0)
    })
    .unwrap();
    let wire = [0, 0, 32, 0];
    for limit in [31, 32] {
        let result = decode::decode(&table::STATIC, limit, &wire, &expand);
        assert_eq!(result.is_ok(), limit == 32);
    }
    assert_eq!(
        decode(Head, &[0; 65536]).err(),
        Some(Error::DecompressionFailed)
    );
}

#[test]
fn integer_prefix_and_continuation_boundaries() {
    assert!(decode(Head, &[0, 0]).unwrap().is_empty());
    for (n, expected) in [
        (7, &[39, 0][..]),
        (135, &[39, 128, 1]),
        (392, &[39, 129, 3]),
    ] {
        let mut wire = Vec::new();
        number::emit(&mut wire, 32, 7, n);
        assert_eq!(wire, expected);
        assert_eq!(number::number(&wire, 32, 7), Some((n, wire.len())));
    }
    assert_eq!(number::number(&[32], 32, 7), Some((0, 1)));
    assert_eq!(number::number(&[40, 0], 32, 7), None);
    let mut overlong = [128; 11];
    overlong[0] = 39;
    overlong[10] = 0;
    assert_eq!(number::number(&overlong, 32, 7), None);
}

#[test]
fn zero_capacity_instructions_at_every_split() {
    let enc = Instructions::encoder();
    let dec = Instructions::decoder();
    for byte in 0..=255 {
        assert_eq!(Instructions::encoder().feed(&[byte]).is_ok(), byte == 32);
        assert_eq!(
            Instructions::decoder().feed(&[byte]).is_ok(),
            (64..128).contains(&byte)
        );
    }
    // 63 + (2^62 - 64) and one past it.
    let max = [127, 192, 255, 255, 255, 255, 255, 255, 255, 63];
    let mut overflow = max;
    overflow[1] += 1;
    for (initial, bytes, expected) in [
        (enc, &[32, 32][..], Ok(())),
        (enc, &[32, 33, 32], Err(Error::EncoderStream)),
        (dec, &[64, 127, 128, 1, 126], Ok(())),
        (dec, &max, Ok(())),
        (dec, &overflow, Err(Error::DecoderStream)),
        (dec, &[127, 128, 0, 128], Err(Error::DecoderStream)),
        (
            dec,
            &[127, 128, 128, 128, 128, 128, 128, 128, 128, 128],
            Err(Error::DecoderStream),
        ),
    ] {
        let mut whole = initial;
        assert_eq!(whole.feed(bytes), expected);
        for cut in 0..=bytes.len() {
            let mut split = initial;
            let _ = split.feed(&bytes[..cut]);
            assert_eq!(split.feed(&bytes[cut..]), expected);
            assert_eq!(split, whole);
        }
    }
    assert_eq!(Error::EncoderStream as u64, 0x201);
    assert_eq!(Error::DecoderStream as u64, 0x202);
}
