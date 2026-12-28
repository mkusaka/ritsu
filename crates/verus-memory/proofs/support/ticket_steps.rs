// The first seven bytes are FIFO entries. Byte 7 stores length plus 8 if closed.
macro_rules! ticket_steps {
    ($wrapper:ident) => {
        $wrapper! {
            fn append(mut b: [u8; 8], value: u8) -> [u8; 8] {
                let n = b[7];
                if n < 7 {
                    b[n as usize] = value;
                    b[7] = n + 1;
                }
                b
            }

            fn remove(b: [u8; 8]) -> [u8; 8] {
                if b[7] == 0 || b[7] == 8 {
                    b
                } else {
                    [b[1], b[2], b[3], b[4], b[5], b[6], 0, b[7] - 1]
                }
            }

            fn seal(mut b: [u8; 8]) -> [u8; 8] {
                if b[7] < 8 {
                    b[7] += 8;
                }
                b
            }
        }
    };
}
