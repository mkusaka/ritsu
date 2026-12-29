use super::{bounds::charge, Block, Error, Field, STATIC};

/// Encode a complete block with static references and raw strings only.
/// Never index marked fields, authorization, proxy-authorization, cookie or
/// set-cookie. No connection state changes, even if the result is discarded.
pub fn encode(block: Block, fields: &[Field]) -> Result<Vec<u8>, Error> {
    // Preflight the entire list. Each representation adds at most seven
    // bytes (one two-byte name index and a three-byte value length, or a
    // tag and two three-byte lengths), less than the 32 bytes charged.
    let mut used = 0;
    for (i, field) in fields.iter().enumerate() {
        used = charge(used, i, field.name.len(), field.value.len(), block.limit())
            .ok_or(Error::Limit)?;
    }
    let mut out = Vec::new();
    'fields: for field in fields {
        let never = field.sensitive
            || [
                "authorization",
                "proxy-authorization",
                "cookie",
                "set-cookie",
            ]
            .iter()
            .any(|name| field.name.eq_ignore_ascii_case(name.as_bytes()));
        let mut index = 0;
        for (i, &(name, value)) in STATIC.iter().enumerate() {
            if name == field.name {
                if index == 0 {
                    index = i + 1;
                }
                if !never && value == field.value {
                    out.push(0x80 | (i + 1) as u8);
                    continue 'fields;
                }
            }
        }
        prefix(&mut out, if never { 0x10 } else { 0 }, 15, index);
        if index == 0 {
            raw(&mut out, &field.name);
        }
        raw(&mut out, &field.value);
    }
    Ok(out)
}

fn raw(out: &mut Vec<u8>, data: &[u8]) {
    prefix(out, 0, 127, data.len());
    out.extend_from_slice(data);
}

pub(super) fn prefix(out: &mut Vec<u8>, tag: u8, mask: u8, mut n: usize) {
    if n < mask as usize {
        out.push(tag | n as u8);
        return;
    }
    out.push(tag | mask);
    n -= mask as usize;
    while n >= 128 {
        out.push(128 | n as u8);
        n >>= 7;
    }
    out.push(n as u8);
}
