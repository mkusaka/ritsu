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

    pub(super) fn extension_total(previous: usize, count: usize, limit: usize) -> Option<usize> {
        match previous.checked_add(count) {
            Some(total) if total <= limit => Some(total),
            _ => None,
        }
    }

    pub(super) fn accumulate(total: u64, radix: u64, digit: u64) -> Option<u64> {
        match total.checked_mul(radix) {
            Some(base) => base.checked_add(digit),
            None => None,
        }
    }

    pub(super) fn body_window(available: usize, left: &mut u64, max: usize) -> usize {
        let offered = if available < max { available } else { max };
        let used = if *left < offered as u64 { *left as usize } else { offered };
        *left -= used as u64;
        used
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
