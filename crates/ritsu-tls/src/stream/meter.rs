//! Follows record boundaries, and counts the work and the input without application data.

/// Units of work in one turn of the task: `RECORD` for each record and the length of
/// those without data.
const TURN: usize = 16 * 1024;
/// Units before the connection fails. Four session tickets take about 1.5 KiB.
const ALLOWED: usize = 256 * 1024;
/// Added to the length of a record, because the smallest ones cost the most.
const RECORD: usize = 64;
/// Bytes of application data that give one unit back.
const EARN: usize = 16;

#[derive(Default)]
pub(super) struct Meter {
    /// The header of the current record, as far as it has arrived.
    header: [u8; 5],
    seen: usize,
    /// Bytes until the end of the current record.
    left: usize,
    size: usize,
    /// Units of this turn.
    work: usize,
    /// Units that data has not given back, times [`EARN`].
    spent: usize,
}

impl Meter {
    /// The input up to the end of the current record.
    pub(super) fn record<'a>(&self, input: &'a [u8]) -> &'a [u8] {
        let mut header = self.header;
        let missing = header.len() - self.seen;
        let count = if missing == 0 {
            self.left
        } else if let Some(rest) = input.get(..missing) {
            header[self.seen..].copy_from_slice(rest);
            missing + body(&header)
        } else {
            missing
        };
        &input[..count.min(input.len())]
    }

    /// Note input that ends no later than the current record, and return the size of
    /// the record if this completes it.
    pub(super) fn advance(&mut self, mut input: &[u8]) -> Option<usize> {
        let missing = self.header.len() - self.seen;
        if missing > 0 {
            let count = missing.min(input.len());
            self.header[self.seen..][..count].copy_from_slice(&input[..count]);
            self.seen += count;
            input = &input[count..];
            if count < missing {
                return None;
            }
            self.left = body(&self.header);
            self.size = self.header.len() + self.left;
        }
        self.left -= input.len();
        if self.left > 0 {
            return None;
        }
        self.seen = 0;
        self.work += RECORD;
        Some(self.size)
    }

    pub(super) fn data(&mut self, count: usize) {
        self.spent = self.spent.saturating_sub(count);
    }

    /// Count a record without data. False if there were too many.
    pub(super) fn quiet(&mut self, size: usize) -> bool {
        self.work += size;
        self.spent += EARN * (RECORD + size);
        self.spent <= EARN * ALLOWED
    }

    pub(super) fn is_tired(&self) -> bool {
        self.work >= TURN
    }

    /// Whether other tasks should run first. This begins the next turn.
    pub(super) fn rest(&mut self) -> bool {
        let tired = self.is_tired();
        if tired {
            self.work = 0;
        }
        tired
    }
}

fn body(header: &[u8; 5]) -> usize {
    usize::from(u16::from_be_bytes([header[3], header[4]]))
}

#[test]
fn records_are_found_in_any_pieces() {
    let input = [23, 3, 3, 0, 2, 7, 7, 22, 3, 3, 0, 0, 23, 3, 3, 0, 1, 7];
    for most in 1..=input.len() {
        let (mut meter, mut rest, mut sizes) = (Meter::default(), &input[..], Vec::new());
        while !rest.is_empty() {
            let part = meter.record(&rest[..most.min(rest.len())]);
            sizes.extend(meter.advance(part));
            rest = &rest[part.len()..];
        }
        assert_eq!(sizes, [7, 5, 6]);
    }
}

#[test]
fn data_makes_up_for_records_without_any() {
    let size = 960;
    let most = ALLOWED / (RECORD + size);
    let mut meter = Meter::default();
    for _ in 0..most {
        assert!(meter.quiet(size));
    }
    assert!(!meter.quiet(size));
    // Enough for that record and the next one, but not for a third.
    meter.data(2 * EARN * (RECORD + size));
    assert!(meter.quiet(size));
    assert!(!meter.quiet(size));
}
