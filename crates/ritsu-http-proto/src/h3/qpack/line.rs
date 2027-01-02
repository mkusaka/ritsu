use super::bounds::Field;
use super::number::number;
#[cfg(verus_only)]
use super::number::read;
use super::Error::{self, DecompressionFailed as Invalid, Limit};
#[cfg(feature = "alloc")]
use alloc::vec::Vec;
#[cfg(verus_only)]
use vstd::prelude::*;

pub(super) type Entry = (&'static [u8], &'static [u8]);

#[cfg(verus_only)]
verus! {
pub type Bytes = Seq<u8>;
pub type Item = (Bytes, Bytes, bool);
pub open spec fn item(f: Field) -> Item { (f.name@, f.value@, f.sensitive) }
pub open spec fn len(f: Item) -> nat { f.0.len() + f.1.len() }

// Applied to every decoded occurrence, including compressed values.
pub open spec fn resolves(t: Seq<Entry>, w: Bytes, f: Item) -> bool {
    w.len() > 0 && f.2 == (48 <= w[0] < 64 || 112 <= w[0] < 128) &&
    if 32 <= w[0] < 64 { true } else {
        let pair = w[0] >= 192;
        let index = if pair { read(w,192,63) } else { read(w,if f.2 { 112 } else { 80 },15) };
        let i = index.unwrap().0 as int;
        index.is_some() && 0 <= i < t.len() && f.0 == t[i].0@ && (!pair || f.1 == t[i].1@)
    }
}

// This relation only needs the raw strings the encoder emits. The Huffman
// branch is subject to the same bounds, but never needed for the inverse.
pub open spec fn plain(w: Bytes, tag: u8, mask: u8) -> Option<(Bytes, Bytes)> {
    match read(w, tag, mask) {
        Some((n,k)) if k+n <= w.len() => Some((w.subrange(k as int, (k+n) as int), w.skip((k+n) as int))),
        _ => None,
    }
}

pub open spec fn raw(t: Seq<Entry>, w: Bytes) -> Option<(Item, Bytes)> {
    if w.len() == 0 { None }
    else if w[0] >= 192 {
        match read(w, 192, 63) {
            Some((i,k)) if i < t.len() && k <= w.len() =>
                Some(((t[i as int].0@, t[i as int].1@, false), w.skip(k as int))),
            _ => None,
        }
    } else {
        let never = w[0] >= 48;
        match plain(w, if never { 48 } else { 32 }, 7) {
            Some((name, rest)) => match plain(rest, 0, 127) {
                Some((value, tail)) => Some(((name, value, never), tail)),
                _ => None,
            },
            _ => None,
        }
    }
}
}

#[cfg_attr(verus_only, verus_spec(v => ensures v@ == data@))]
fn copy(data: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(data);
    v
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires tag + 2*mask + 1 <= 255, room <= 8192,
        forall|d: &[u8], buf: &mut [u8]| buf.len() <= 8192 ==> #[trigger] expand.requires((d, buf)),
    ensures
        r.is_ok() ==> r.unwrap().0.len() <= room && r.unwrap().1.len() < w.len()
            && tag <= w[0] <= tag + 2*mask + 1
            && r.unwrap().1@ == w@.skip(w.len()-r.unwrap().1.len()),
        plain(w@, tag, mask).is_some() && plain(w@, tag, mask).unwrap().0.len() <= room ==>
            r.is_ok() && (r.unwrap().0@, r.unwrap().1@) == plain(w@, tag, mask).unwrap(),
))]
fn string<'a, F: Fn(&[u8], &mut [u8]) -> Result<usize, Error>>(
    w: &'a [u8],
    tag: u8,
    mask: u8,
    room: usize,
    expand: &F,
) -> Result<(Vec<u8>, &'a [u8]), Error> {
    let compressed = !w.is_empty() && w[0] > tag + mask;
    let base = if compressed { tag + mask + 1 } else { tag };
    let (n, k) = number(w, base, mask).ok_or(Invalid)?;
    if n > w.len() - k {
        return Err(Invalid);
    }
    let bytes = &w[k..k + n];
    let data = if compressed {
        let mut scratch = [0; 8192];
        let written = expand(bytes, &mut scratch[..room])?;
        if written > room {
            return Err(Limit);
        }
        copy(&scratch[..written])
    } else {
        if n > room {
            return Err(Limit);
        }
        copy(bytes)
    };
    #[cfg(verus_only)]
    proof! { assert(w@.skip((k+n) as int) =~= w@.subrange((k+n) as int, w.len() as int)); }
    Ok((data, &w[k + n..]))
}

// Both indexed representations resolve from the zero-based table, or fail.
#[cfg_attr(verus_only, verus_spec(r =>
    requires tag + mask <= 255, t.len() == 99,
    ensures match r {
        Ok((entry, rest)) => tag <= w[0] <= tag + mask && read(w@, tag, mask).is_some() && ({
            let (i,k) = read(w@, tag, mask).unwrap();
            i < 99 && entry == t@[i as int] && 1 <= k <= w.len() && rest@ == w@.skip(k as int)
        }),
        Err(e) => e == Invalid && (read(w@, tag, mask).is_none() || read(w@, tag, mask).unwrap().0 >= 99),
    },
))]
fn lookup<'a>(t: &[Entry], w: &'a [u8], tag: u8, mask: u8) -> Result<(Entry, &'a [u8]), Error> {
    let (i, k) = number(w, tag, mask).ok_or(Invalid)?;
    if i >= t.len() {
        return Err(Invalid);
    }
    Ok((t[i], &w[k..]))
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires t.len() == 99, room <= 8192, w.len() > 0,
        forall|d: &[u8], buf: &mut [u8]| buf.len() <= 8192 ==> #[trigger] expand.requires((d, buf)),
    ensures
        r.is_ok() ==> r.unwrap().1.len() < w.len() && len(item(r.unwrap().0)) <= room,
        r.is_ok() ==> resolves(t@,w@,item(r.unwrap().0))
            && r.unwrap().1@ == w@.skip(w.len()-r.unwrap().1.len()),
        raw(t@, w@).is_some() && len(raw(t@, w@).unwrap().0) <= room ==>
            r.is_ok() && (item(r.unwrap().0), r.unwrap().1@) == raw(t@, w@).unwrap(),
))]
pub(super) fn line<'a, F: Fn(&[u8], &mut [u8]) -> Result<usize, Error>>(
    t: &[Entry],
    w: &'a [u8],
    room: usize,
    expand: &F,
) -> Result<(Field, &'a [u8]), Error> {
    let b = w[0];
    if b >= 192 {
        let ((name, value), tail) = lookup(t, w, 192, 63)?;
        if name.len() > room || value.len() > room - name.len() {
            return Err(Limit);
        }
        return Ok((
            Field {
                name: copy(name),
                value: copy(value),
                sensitive: false,
            },
            tail,
        ));
    }
    let (name, rest, sensitive) = if b >= 64 {
        let never = b >= 96;
        let ((name, _), rest) = lookup(t, w, if never { 112 } else { 80 }, 15)?;
        if name.len() > room {
            return Err(Limit);
        }
        (copy(name), rest, never)
    } else {
        let never = b >= 48;
        let (name, rest) = string(w, if never { 48 } else { 32 }, 7, room, expand)?;
        (name, rest, never)
    };
    let (value, tail) = string(rest, 0, 127, room - name.len(), expand)?;
    #[cfg(verus_only)]
    proof! {
        assert(rest@ =~= w@.skip(w.len()-rest.len()));
        assert(tail@ =~= w@.skip(w.len()-tail.len()));
    }
    Ok((
        Field {
            name,
            value,
            sensitive,
        },
        tail,
    ))
}
