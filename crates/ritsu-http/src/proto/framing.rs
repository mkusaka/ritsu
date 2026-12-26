// Shared with proofs/framing.rs. The Rust wrapper emits these items as
// written. The Verus wrapper adds contracts to the same function bodies.
framing! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum LineStep {
        More,
        Complete,
        BareCr,
        BareLf,
        TooLong,
    }

    pub(super) fn line_byte(bytes: &mut Vec<u8>, cr: &mut bool, byte: u8, limit: usize) -> LineStep {
        if *cr {
            if byte != b'\n' {
                return LineStep::BareCr;
            }
            *cr = false;
            return LineStep::Complete;
        }
        if byte == b'\r' {
            *cr = true;
        } else if byte == b'\n' {
            return LineStep::BareLf;
        } else if bytes.len() >= limit {
            return LineStep::TooLong;
        } else {
            bytes.push(byte);
        }
        LineStep::More
    }

    // Stop before any bytes belonging to the next line, body or message.
    pub(super) fn scan_line(bytes: &mut Vec<u8>, cr: &mut bool, input: &[u8], limit: usize) -> (usize, LineStep) {
        let mut i = 0usize;
        let mut step = LineStep::More;
        while i < input.len() && matches!(step, LineStep::More) {
            step = line_byte(bytes, cr, input[i], limit);
            i += 1;
        }
        (i, step)
    }

    // The head limit counts CRLF and any skipped leading blank. Apply
    // it before inspecting the next byte, even mid-line.
    pub(super) fn head_line(bytes: &mut Vec<u8>, cr: &mut bool, input: &[u8],
        limit: usize, total: &mut usize, cap: usize) -> Option<(usize, LineStep)> {
        if *total >= cap {
            return None;
        }
        let budget = cap - *total;
        let len = if input.len() < budget { input.len() } else { budget };
        let result = scan_line(bytes, cr, &input[..len], limit);
        *total += result.0;
        Some(result)
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum HeadPart {
        LeadingBlank,
        Start,
        Field,
        End,
    }

    pub(super) fn head_part(started: bool, empty: bool, skip_blank: bool, total: usize) -> HeadPart {
        if started {
            if empty { HeadPart::End } else { HeadPart::Field }
        } else if empty && skip_blank && total == 2 {
            HeadPart::LeadingBlank
        } else {
            HeadPart::Start
        }
    }

    pub(super) fn extension_total(previous: usize, count: usize, limit: usize) -> Option<usize> {
        match previous.checked_add(count) {
            Some(total) if total <= limit => Some(total),
            _ => None,
        }
    }

    fn accumulate(total: u64, radix: u64, digit: u64) -> Option<u64> {
        match total.checked_mul(radix) {
            Some(base) => base.checked_add(digit),
            None => None,
        }
    }

    fn append_digit(total: u64, byte: u8, radix: u64) -> Option<u64> {
        let digit = match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' if radix == 16 => byte - b'a' + 10,
            b'A'..=b'F' if radix == 16 => byte - b'A' + 10,
            _ => return None,
        };
        accumulate(total, radix, digit as u64)
    }

    // The complete numeric field, without whitespace or chunk extensions.
    pub(super) fn number(input: &[u8], radix: u64) -> Option<u64> {
        let mut value = Some(0u64);
        let mut i = 0usize;
        while i < input.len() && value.is_some() {
            value = append_digit(value.unwrap(), input[i], radix);
            i += 1;
        }
        if input.is_empty() { None } else { value }
    }

    fn body_window(available: usize, left: &mut u64, max: usize) -> usize {
        let offered = if available < max { available } else { max };
        let used = if *left < offered as u64 { *left as usize } else { offered };
        *left -= used as u64;
        used
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum Chunk {
        Size,
        Data(u64),
        /// Expecting CRLF after data. True once CR has been seen.
        DataEnd(bool),
        Trailers,
        Done,
    }

    pub(super) fn take<'a>(input: &'a [u8], left: &mut u64, max: usize) -> &'a [u8] {
        &input[..body_window(input.len(), left, max)]
    }

    pub(super) fn chunk_start(size: u64) -> Chunk {
        if size == 0 { Chunk::Trailers } else { Chunk::Data(size) }
    }

    pub(super) fn chunk_data(input: &[u8], left: u64, max: usize) -> (&[u8], Chunk) {
        let mut remaining = left;
        let data = take(input, &mut remaining, max);
        let next = if remaining == 0 { Chunk::DataEnd(false) } else { Chunk::Data(remaining) };
        (data, next)
    }

    pub(super) fn chunk_delimiter(seen: bool, byte: u8) -> Option<Chunk> {
        match (seen, byte) {
            (false, b'\r') => Some(Chunk::DataEnd(true)),
            (true, b'\n') => Some(Chunk::Size),
            _ => None,
        }
    }

    pub(super) fn consistent(previous: Option<u64>, value: u64) -> bool {
        match previous {
            None => true,
            Some(length) => length == value,
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum Boundary {
        Plain,
        Ambiguous,
        InvalidVersion,
        CheckCoding,
    }

    pub(super) fn boundary(length: Option<u64>, transfer: bool, legacy: bool) -> Boundary {
        if !transfer {
            Boundary::Plain
        } else if length.is_some() {
            Boundary::Ambiguous
        } else if legacy {
            Boundary::InvalidVersion
        } else {
            Boundary::CheckCoding
        }
    }

    // Visible ASCII, space, tab and opaque bytes above ASCII.
    pub(super) fn is_text(byte: u8) -> bool {
        byte == b'\t' || (byte >= b' ' && byte != 0x7f)
    }
}
