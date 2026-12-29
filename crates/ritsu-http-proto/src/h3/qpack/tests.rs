use super::*;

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
