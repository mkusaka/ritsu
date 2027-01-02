// One more decoded entry than the HPACK field-count budget.
pub const TOO_MANY_DECODED: [u8; 101] = [130; 101];

// The existing encoded-size and continuation-count boundary, including HEADERS.
pub const CONTINUATION_PIECES: [usize; 17] = [
    16384, 16384, 16384, 16384, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
