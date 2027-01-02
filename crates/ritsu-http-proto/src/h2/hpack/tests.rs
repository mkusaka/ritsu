use super::{codes::CODES, encode::prefix, Block::*, Error::*, *};
use alloc::{format, vec};

fn field(name: &[u8], value: &[u8]) -> Field {
    Field {
        name: name.into(),
        value: value.into(),
        sensitive: false,
    }
}

fn rejects(input: &[u8], error: Error) {
    let mut decoder = Decoder::default();
    assert!(decoder.decode(Head, input).err() == Some(error));
    assert!(decoder.decode(Head, &[0x82]).err() == Some(error));
}

#[test]
fn integers() {
    for (mask, value, wire) in [
        (31, 10, &[10][..]),
        (31, 1337, &[31, 154, 10]),
        (255, 42, &[42]),
    ] {
        assert_eq!(integer(wire, mask), Some((value, wire.len())));
        let mut out = Vec::new();
        prefix(&mut out, 0, mask, value);
        assert_eq!(out, wire);
    }
    let mut wire = [128; 11];
    wire[0] = 255;
    wire[10] = 0;
    assert_eq!(integer(&wire, 127), None);
    wire[9] = 0;
    assert_eq!(integer(&wire, 127), Some((127, 10)));
    assert_eq!(integer(&wire[..9], 127), None);
    rejects(
        &[0, 0, 127, 255, 255, 255, 255, 255, 255, 255, 255, 127],
        Compression,
    );
}

#[test]
fn representations() {
    for (wire, mut expected, used, never) in [
        (
            &b"\x40\x0acustom-key\x0dcustom-header"[..],
            field(b"custom-key", b"custom-header"),
            55,
            false,
        ),
        (
            b"\x04\x0c/sample/path",
            field(b":path", b"/sample/path"),
            0,
            false,
        ),
        (
            b"\x10\x08password\x06secret",
            field(b"password", b"secret"),
            0,
            true,
        ),
        (b"\x82", field(b":method", b"GET"), 0, false),
    ] {
        expected.sensitive = never;
        let mut decoder = Decoder::default();
        let fields = decoder.decode(Head, wire).unwrap();
        assert!(fields == [expected]);
        assert_eq!(decoder.used, used);
        if used == 0 {
            assert_eq!(encode(Head, &fields).unwrap(), wire);
        }
    }
}

#[test]
fn regular_static_names_do_not_repeat() {
    for (i, &(name, _)) in tables::STATIC.iter().enumerate() {
        if !name.starts_with(b":") {
            assert!(!tables::STATIC[i + 1..]
                .iter()
                .any(|&(other, _)| other == name));
        }
    }
    let mut length = field(b"content-length", b"0");
    assert_eq!(encode(Head, &[length.clone()]).unwrap(), b"\x0f\x0d\x010");
    length.sensitive = true;
    assert_eq!(encode(Head, &[length]).unwrap(), b"\x1f\x0d\x010");
    assert_eq!(encode(Head, &[field(b"date", b"")]).unwrap(), b"\xa1");
    assert_eq!(encode(Head, &[field(b":status", b"404")]).unwrap(), b"\x8d");
}

fn corpus(section: usize, i: usize) -> Vec<u8> {
    std::fs::read(format!("../../fuzz/corpus/hpack/c{section}-{i}")).unwrap()
}

#[test]
fn requests() {
    for section in [3, 4] {
        let mut decoder = Decoder::default();
        for i in 1..=3 {
            let mut expected = vec![
                field(b":method", b"GET"),
                field(b":scheme", if i == 3 { b"https" } else { b"http" }),
                field(b":path", if i == 3 { b"/index.html" } else { b"/" }),
                field(b":authority", b"www.example.com"),
            ];
            if i == 2 {
                expected.push(field(b"cache-control", b"no-cache"));
            }
            if i == 3 {
                expected.push(field(b"custom-key", b"custom-value"));
            }
            assert!(decoder.decode(Head, &corpus(section, i)).unwrap() == expected);
            assert_eq!(decoder.used, [57, 110, 164][i - 1]);
        }
    }
}

#[test]
fn responses() {
    for section in [5, 6] {
        let mut decoder = Decoder::default();
        decoder.decode(Head, &[63, 225, 1]).unwrap(); // 256 bytes
        for i in 1..=3 {
            let mut expected = vec![
                field(b":status", [b"302", b"307", b"200"][i - 1]),
                field(b"cache-control", b"private"),
                field(
                    b"date",
                    if i == 3 {
                        b"Mon, 21 Oct 2013 20:13:22 GMT"
                    } else {
                        b"Mon, 21 Oct 2013 20:13:21 GMT"
                    },
                ),
                field(b"location", b"https://www.example.com"),
            ];
            if i == 3 {
                expected.push(field(b"content-encoding", b"gzip"));
                expected.push(field(
                    b"set-cookie",
                    b"foo=ASDJKHQKBZXOQWEOPIUAXQWEOIU; max-age=3600; version=1",
                ));
            }
            assert!(decoder.decode(Head, &corpus(section, i)).unwrap() == expected);
            assert_eq!(decoder.used, [222, 222, 215][i - 1]);
        }
    }
}

fn huffman_bytes(symbols: &[usize]) -> Vec<u8> {
    let mut bits = Vec::new();
    for &symbol in symbols {
        let code = CODES[symbol];
        for i in (0..31 - code.leading_zeros()).rev() {
            bits.push(((code >> i) & 1) as u8);
        }
    }
    bits.resize(bits.len().next_multiple_of(8), 1);
    bits.as_chunks::<8>()
        .0
        .iter()
        .map(|chunk| chunk.iter().fold(0, |n, b| 2 * n + b))
        .collect()
}

#[test]
fn appendix_b_every_code_at_every_bit_offset() {
    // The five-bit '0' visits all eight offsets. Compare against the RFC
    // bit column, not the lengths used to construct the production tree.
    for count in 0..8 {
        let mut symbols = vec![48; count];
        symbols.push(0);
        let mut out = [0; 8];
        for symbol in 0..=256 {
            symbols[count] = symbol;
            let data = huffman_bytes(&symbols);
            let result = bits::decode(&huffman::TREE, &data, &mut out);
            if symbol == 256 {
                assert_eq!(result, Err(Compression));
            } else {
                assert_eq!(result, Ok(count + 1));
                assert_eq!(&out[..count], &b"0000000"[..count]);
                assert_eq!(out[count], symbol as u8);
            }
        }
    }
    for bad in [&[255][..], &[0], &[0xff, 0xff, 0xff, 0xff], &[0x1e]] {
        assert_eq!(
            bits::decode(&huffman::TREE, bad, &mut [0; 8]),
            Err(Compression)
        );
    }
}

#[test]
fn repacking_retains_the_newest_entries_and_reuses_block_storage() {
    let mut decoder = Decoder::default();
    let mut wire = vec![0x40, 1, b'x', 100];
    wire.resize(104, 0);
    decoder.packed(Head, &wire).unwrap();
    let data = decoder.scratch.text.as_ptr();
    for n in 1..=255 {
        wire[4] = n;
        decoder.packed(Head, &wire).unwrap();
        assert_eq!(decoder.scratch.text.as_ptr(), data);
        assert!(decoder.entries.text.len() <= 8192);
    }
    // 30 entries at 133 bytes each. Probe both ends after multiple repacks.
    let fields = decoder.decode(Head, &[190, 219]).unwrap();
    assert_eq!(fields[0].value[0], 255);
    assert_eq!(fields[1].value[0], 226);
    assert_eq!(decoder.decode(Head, &[220]).err(), Some(Compression));
}

#[test]
fn storage_after_the_largest_blocks_fits_the_allowance_of_a_connection() {
    let literal = |tag: u8, n: usize| {
        let mut wire = vec![tag, 1, b'x', 127];
        let mut rest = n - 127;
        while rest >= 128 {
            wire.push(rest as u8 | 128);
            rest >>= 7;
        }
        wire.push(rest as u8);
        wire.resize(wire.len() + n, b'v');
        wire
    };
    let mut decoder = Decoder::default();
    // Each field doubles a buffer that is just too small for it.
    let head = [
        literal(0, 8100),
        literal(0, 8191).repeat(6),
        literal(0, 8026),
    ]
    .concat();
    decoder.packed(Head, &head).unwrap();
    for n in (200..4000).chain(200..4000) {
        decoder.packed(Head, &literal(0x40, n)).unwrap();
    }
    decoder.packed(Head, &head).unwrap();
    let arenas = [&decoder.entries, &decoder.spare, &decoder.scratch];
    let bytes: usize = arenas.iter().map(|a| a.text.capacity()).sum();
    // The scratch did grow past the text it holds.
    assert!(arenas[2].text.capacity() > 120 * 1024);
    assert!(bytes < 160 * 1024, "{bytes}");
    assert!(arenas.iter().all(|a| a.spans.capacity() <= 128));
}

#[test]
fn table_updates_and_eviction() {
    for bad in [
        &[0x80][..],
        &[0xbe],
        &[0x82, 32],
        &[0x82, 33, 0], // A late update, even if parseable as a literal.
        &[32, 32, 32],
        &[33, 32],
        &[63, 226, 31],
        &[0x40],
        &[0, 1],
        &[0, 0, 1],
        &[0, 0x81, 255, 0],
    ] {
        rejects(bad, Compression);
    }
    let mut decoder = Decoder::default();
    decoder.decode(Head, &[33, 33]).unwrap();
    assert_eq!(decoder.limit, 1);
    decoder.decode(Head, &[32, 63, 225, 31]).unwrap();
    assert_eq!(decoder.limit, 4096);
    decoder
        .decode(Head, b"\x40\x01x\x01a\x40\x01y\x01b")
        .unwrap();
    assert!(decoder.decode(Head, &[191]).unwrap() == [field(b"x", b"a")]);
    // Shrink to exactly one field, then replace it using its own name.
    let fields = decoder.decode(Head, &[63, 3, 126, 1, b'c', 190]).unwrap();
    assert!(fields == [field(b"y", b"c"), field(b"y", b"c")]);
    assert_eq!(decoder.used, 34);
    decoder.decode(Head, &[126, 2, b'a', b'b']).unwrap();
    assert_eq!(decoder.used, 0);
    assert!(decoder.decode(Head, &[190]).is_err());
}

#[test]
fn field_charge_boundaries() {
    for (count, name, value, expected) in [
        (99, 8192, 0, Some(8224)),
        (100, 1, 0, None),
        (0, 8193, 0, None),
        (0, 1, 8191, Some(8224)),
        (0, 1, 8192, None),
    ] {
        assert_eq!(
            bounds::charge(0, count, name, value, Head.limit()),
            expected
        );
    }
}

#[test]
fn trailer_overhead_is_reserved_before_reading_the_value() {
    // Leave exactly 32 bytes. HPACK permits empty strings before HTTP validation.
    let mut wire = encode(Trailers, &[field(b"x", &vec![0; 8127])]).unwrap();
    wire.extend([0, 0, 0]);
    assert_eq!(Decoder::default().decode(Trailers, &wire).unwrap().len(), 2);
    // A one-byte name exhausts the budget before the missing value is parsed.
    wire.truncate(wire.len() - 2);
    wire.extend([1, b'x']);
    assert_eq!(
        Decoder::default().decode(Trailers, &wire).err(),
        Some(Limit)
    );
}

#[test]
fn budget_boundaries() {
    let mut decoder = Decoder::default();
    assert_eq!(decoder.decode(Head, &[130; 100]).unwrap().len(), 100);
    #[allow(dead_code)]
    mod fixtures {
        include!("../../../tests/common/field_budget_inputs.rs");
    }
    rejects(&fixtures::TOO_MANY_DECODED, Limit);
    rejects(&[0; 65537], Limit);
    for (block, count) in [(Head, 8), (Trailers, 1)] {
        let mut fields = vec![field(b"x", &vec![0; 8159]); count];
        let wire = encode(block, &fields).unwrap();
        assert!(decoder.decode(block, &wire).unwrap() == fields);
        fields.last_mut().unwrap().value.push(0);
        assert_eq!(encode(block, &fields), Err(Limit));
        let wire = encode(Head, &fields[count - 1..]).unwrap();
        let mut large = encode(block, &fields[..count - 1]).unwrap();
        large.extend(wire);
        assert!(Decoder::default().decode(block, &large).err() == Some(Limit));
    }
    for n in [8191, 8192] {
        let data = huffman_bytes(&vec![48; n]);
        let mut wire = vec![0, 1, b'x'];
        prefix(&mut wire, 128, 127, data.len());
        wire.extend(data);
        if n == 8191 {
            assert_eq!(decoder.decode(Head, &wire).unwrap()[0].value.len(), n);
        } else {
            rejects(&wire, Limit);
        }
    }
    // An exact 4096-byte entry charged sixteen times fills a head.
    let mut wire = encode(Head, &[field(b"x", &vec![1; 4063])]).unwrap();
    wire[0] = 64;
    wire.extend([190; 15]);
    assert_eq!(decoder.decode(Head, &wire).unwrap().len(), 16);
    wire.push(190);
    rejects(&wire, Limit);
}

#[test]
fn encoded_block_boundary() {
    // Four strings of 30-bit symbols, then fill the remaining wire space.
    let data = huffman_bytes(&[10; 4096]);
    let mut wire = Vec::new();
    for _ in 0..4 {
        wire.extend([0, 0]);
        prefix(&mut wire, 128, 127, data.len());
        wire.extend_from_slice(&data);
    }
    let tail = 65536 - wire.len() - 5;
    wire.extend([0, 0]);
    prefix(&mut wire, 0, 127, tail);
    wire.extend(vec![0; tail]);
    assert_eq!(wire.len(), 65536);
    assert_eq!(Decoder::default().decode(Head, &wire).unwrap().len(), 5);
    wire.push(0x82);
    rejects(&wire, Limit);
}

#[test]
fn sensitive_even_on_exact_matches() {
    for name in [
        "authorization",
        "Proxy-Authorization",
        "cookie",
        "set-cookie",
        ":method",
    ] {
        let mut item = field(name.as_bytes(), b"");
        if name == ":method" {
            item.value = b"GET".to_vec();
            item.sensitive = true;
        }
        let wire = encode(Head, std::slice::from_ref(&item)).unwrap();
        assert_eq!(wire[0] >> 4, 1);
        item.sensitive = true;
        assert!(Decoder::default().decode(Head, &wire).unwrap() == [item]);
    }
}

#[test]
fn round_trip_promotes_unmarked_credentials_without_indexing() {
    let fields = [field(b"authorization", b""), field(b"authorization", b"x")];
    let wire = encode(Head, &fields).unwrap();
    let mut decoder = Decoder::default();
    let out = decoder.decode(Head, &wire).unwrap();
    assert!(out != fields);
    assert_eq!(out.len(), fields.len());
    for (input, output) in fields.iter().zip(out) {
        assert_eq!(output.name, input.name);
        assert_eq!(output.value, input.value);
        assert!(output.sensitive);
    }
    assert_eq!(decoder.used, 0);
}

#[test]
fn round_trip_preserves_a_live_table_and_respects_the_receive_budget() {
    let mut decoder = Decoder::default();
    decoder.decode(Head, b"\x40\x01x\x01a").unwrap();
    let mut fields = [
        field(b":method", b"GET"),
        field(b"CoOkIe", b""),
        field(b"x", &[0xff; 255]),
    ];
    let wire = encode(Trailers, &fields).unwrap();
    fields[1].sensitive = true;
    assert!(decoder.decode(Trailers, &wire).unwrap() == fields);
    assert!(decoder.decode(Head, &[190]).unwrap() == [field(b"x", b"a")]);

    // Only 8193 decoded bytes, but too many for trailers even though the wire fits.
    let fields = [field(b"x", &[0; 8160])];
    let wire = encode(Head, &fields).unwrap();
    assert!(wire.len() < Trailers.limit());
    assert!(decoder.decode(Head, &wire).unwrap() == fields);
    assert_eq!(decoder.decode(Trailers, &wire).err(), Some(Limit));
}

#[test]
fn all_static_and_binary_literals_round_trip() {
    for (i, (name, value)) in STATIC.into_iter().enumerate() {
        let mut decoder = Decoder::default();
        let fields = decoder.decode(Head, &[129 + i as u8]).unwrap();
        assert!(fields == [field(name, value)]);
        let wire = encode(Head, &fields).unwrap();
        let decoded = decoder.decode(Head, &wire).unwrap();
        assert_eq!(decoded[0].name, name);
        assert_eq!(decoded[0].value, value);
        assert_eq!(decoder.used, 0);
    }
    let fields = [
        field(&[0, 255], &(0..=255).collect::<Vec<_>>()),
        field(b"", b""),
    ];
    assert!(
        Decoder::default()
            .decode(Head, &encode(Head, &fields).unwrap())
            .unwrap()
            == fields
    );
}
