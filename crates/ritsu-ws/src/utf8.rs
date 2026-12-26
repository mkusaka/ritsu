use std::str::from_utf8;

/// A sequence that is not UTF-8 and that no further byte can repair.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Invalid;

/// Validates text that arrives in arbitrary pieces.
#[derive(Debug, Default)]
pub(crate) struct Utf8 {
    // An incomplete sequence, always a valid prefix of one character.
    tail: [u8; 4],
    len: usize,
}

impl Utf8 {
    /// Append the complete characters to `text` and keep an incomplete end.
    pub(crate) fn push(&mut self, mut bytes: &[u8], text: &mut String) -> Result<(), Invalid> {
        while self.len > 0 {
            let Some((first, rest)) = bytes.split_first() else {
                return Ok(());
            };
            bytes = rest;
            // At most three bytes are incomplete, so the fourth fits.
            self.tail[self.len] = *first;
            self.len += 1;
            match from_utf8(&self.tail[..self.len]) {
                Ok(character) => {
                    text.push_str(character);
                    self.len = 0;
                }
                Err(error) if error.error_len().is_some() => return Err(Invalid),
                Err(_) => {}
            }
        }
        match from_utf8(bytes) {
            Ok(valid) => text.push_str(valid),
            Err(error) if error.error_len().is_some() => return Err(Invalid),
            Err(error) => {
                let (valid, tail) = bytes.split_at(error.valid_up_to());
                text.push_str(from_utf8(valid).map_err(|_| Invalid)?);
                self.tail[..tail.len()].copy_from_slice(tail);
                self.len = tail.len();
            }
        }
        Ok(())
    }

    /// Whether the text ends at a character boundary.
    pub(crate) fn is_complete(&self) -> bool {
        self.len == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(parts: &[&[u8]]) -> Result<String, Invalid> {
        let (mut state, mut text) = (Utf8::default(), String::new());
        for part in parts {
            state.push(part, &mut text)?;
        }
        state.is_complete().then_some(text).ok_or(Invalid)
    }

    #[test]
    fn agrees_with_std_at_every_pair_of_splits() {
        let cases: [&[u8]; 12] = [
            b"",
            "a\u{e9}\u{20ac}\u{1f600}z".as_bytes(),
            "\u{7ff}\u{800}\u{ffff}\u{10000}\u{10ffff}".as_bytes(),
            b"\xc0\xaf",
            b"\xe0\x80\xaf",
            b"\xed\xa0\x80",
            b"\xf4\x90\x80\x80",
            b"\xf0\x80\x80\x80",
            b"ok\x80",
            b"\xe2\x82",
            b"\xf0\x9f\x98",
            b"\xff",
        ];
        for bytes in cases {
            let expected = from_utf8(bytes).map(String::from).map_err(|_| Invalid);
            for a in 0..=bytes.len() {
                for b in a..=bytes.len() {
                    let parts = [&bytes[..a], &bytes[a..b], &bytes[b..]];
                    assert_eq!(feed(&parts), expected, "{bytes:x?} at {a} and {b}");
                }
            }
        }
    }

    #[test]
    fn rejects_at_the_first_impossible_byte() {
        let (mut state, mut text) = (Utf8::default(), String::new());
        assert_eq!(state.push(b"\xed", &mut text), Ok(()));
        // A surrogate is already certain here, before the third byte.
        assert_eq!(state.push(b"\xa0", &mut text), Err(Invalid));
    }
}
