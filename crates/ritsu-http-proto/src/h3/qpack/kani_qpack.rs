use super::{decode, encode, number, stream, Block, Error, Instructions};
use alloc::vec;

#[kani::proof]
#[kani::unwind(8)]
fn qpack_integer_and_prefix() {
    // Two arbitrary section prefix octets without a continuation, and all
    // integer values supported by the literal encoder.
    let [count, base]: [u8; 2] = kani::any();
    assert_eq!(
        stream::section(&[count, base]).is_ok(),
        count == 0 && base < 127
    );
    let n = usize::from(kani::any_where(|n: &u16| *n <= 8192));
    let mut wire = vec![0, 0];
    number::emit(&mut wire, 192, 63, n);
    let field = stream::section(&wire).unwrap();
    let cut = kani::any_where(|i: &usize| *i <= field.len());
    assert_eq!(
        number::number(&field[..cut], 192, 63),
        (cut == field.len()).then_some((n, field.len())),
        "QPACK integer round trip"
    );
}

fn indexed<const FIELD: u8>(name: &[u8], value: &[u8]) {
    let raw = [0, 0, FIELD];
    let fields = decode(Block::Head, &raw).unwrap();
    assert!(
        fields.len() == 1
            && fields[0].name.as_slice() == name
            && fields[0].value.as_slice() == value
    );
    assert_eq!(
        encode(Block::Head, &fields).unwrap(),
        raw,
        "QPACK indexed round trip"
    );
}

#[kani::proof]
#[kani::unwind(12)]
fn qpack_static_section() {
    // A complete static section choosing either of two short entries.
    // Each case keeps its field octets concrete inside the table lookup.
    if kani::any() {
        indexed::<0xc1>(b":path", b"/");
    } else {
        indexed::<0xc2>(b"age", b"0");
    }
}

#[kani::proof]
#[kani::unwind(12)]
fn qpack_instructions() {
    // All splits of four octets, including partial cancellation and sticky
    // errors; separately reach the final continuation-shift boundary.
    let data: [u8; 4] = kani::any();
    let cut = kani::any_where(|n: &usize| *n <= data.len());
    let mut whole = if kani::any() {
        Instructions::decoder()
    } else {
        Instructions::encoder()
    };
    let mut split = whole;
    let expected = whole.feed(&data);
    let _ = split.feed(&data[..cut]);
    let result = split.feed(&data[cut..]);
    assert!(
        result == expected && split == whole,
        "QPACK instruction split"
    );
    assert!(
        Instructions::decoder().feed(&[0x7f, 0]).is_ok(),
        "QPACK cancellation continuation"
    );
    let mut overlong = [0x80; 10];
    overlong[0] = 0x7f;
    assert_eq!(
        Instructions::decoder().feed(&overlong),
        Err(Error::DecoderStream)
    );
}
