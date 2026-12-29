//! Connect the byte reader to concatenation of complete tree paths.
use super::bits::{scan, Error, Tree};
use vstd::prelude::*;

verus! {
spec fn stream(s: Seq<u8>, i: nat, k: nat) -> Seq<u8>
    decreases s.len() - i, k,
{
    if i >= s.len() { Seq::empty() }
    else if k == 0 { stream(s, i + 1, 8) }
    else {
        let bit = (s[i as int] >> ((k - 1) as u32)) & 1u8;
        seq![bit] + stream(s, i, (k - 1) as nat)
    }
}

spec fn run(t: Tree, b: Seq<u8>, node: u16, pending: nat, ones: bool,
    out: Seq<u8>, room: nat) -> Result<Seq<u8>, Error>
    decreases b.len(),
{
    if b.len() == 0 {
        if pending <= 7 && ones { Ok(out) } else { Err(Error::Compression) }
    } else {
        let n = t[node as int][b[0] as int];
        if n < 256 { run(t, b.drop_first(), n, pending + 1, ones && b[0] == 1, out, room) }
        else if n >= 512 { Err(Error::Compression) }
        else if out.len() >= room { Err(Error::Limit) }
        else { run(t, b.drop_first(), 0, 0, true, out.push((n - 256) as u8), room) }
    }
}

proof fn flatten(t: Tree, s: Seq<u8>, i: nat, k: nat, node: u16, pending: nat,
    ones: bool, out: Seq<u8>, room: nat)
    requires k <= 8, node < 256,
    ensures scan(t, s, i, k, node, pending, ones, out, room) ==
        run(t, stream(s, i, k), node, pending, ones, out, room),
    decreases s.len() - i, k,
{
    if i < s.len() {
        if k == 0 {
            flatten(t, s, i + 1, 8, node, pending, ones, out, room);
        } else {
            let bit = (s[i as int] >> ((k - 1) as u32)) & 1u8;
            let tail = stream(s, i, (k - 1) as nat);
            assert(stream(s, i, k).drop_first() =~= tail);
            let n = t[node as int][bit as int];
            if n < 256 {
                flatten(t, s, i, (k - 1) as nat, n, pending + 1, ones && bit == 1, out, room);
            } else if n < 512 && out.len() < room {
                flatten(t, s, i, (k - 1) as nat, 0, 0, true, out.push((n - 256) as u8), room);
            }
        }
    }
}

// A code ends on its first leaf. Include 512 (EOS) in prefix freedom.
spec fn path(t: Tree, node: u16, b: Seq<u8>, leaf: u16) -> bool
    decreases b.len(),
{
    if b.len() == 0 { node == leaf && leaf >= 256 }
    else { node < 256 && b[0] < 2 && path(t, t[node as int][b[0] as int], b.drop_first(), leaf) }
}

proof fn prefix_free(t: Tree, node: u16, word: Seq<u8>, extra: Seq<u8>, a: u16, b: u16)
    requires path(t, node, word, a), path(t, node, word + extra, b),
    ensures extra.len() == 0, a == b,
    decreases word.len(),
{
    if word.len() > 0 {
        assert((word + extra).drop_first() =~= word.drop_first() + extra);
        prefix_free(t, t[node as int][word[0] as int], word.drop_first(), extra, a, b);
    }
}

proof fn symbol(t: Tree, node: u16, word: Seq<u8>, tail: Seq<u8>, x: u8,
    pending: nat, ones: bool, out: Seq<u8>, room: nat)
    requires node < 256, path(t, node, word, (256 + x) as u16), out.len() < room,
    ensures run(t, word + tail, node, pending, ones, out, room) ==
        run(t, tail, 0, 0, true, out.push(x), room),
    decreases word.len(),
{
    let n = t[node as int][word[0] as int];
    assert((word + tail).drop_first() =~= word.drop_first() + tail);
    reveal_with_fuel(path, 2);
    if n < 256 {
        symbol(t, n, word.drop_first(), tail, x, pending + 1, ones && word[0] == 1, out, room);
    } else {
        assert((word + tail).drop_first() =~= tail);
    }
}

proof fn padding(t: Tree, node: u16, pad: Seq<u8>, suffix: Seq<u8>, pending: nat,
    out: Seq<u8>, room: nat)
    requires path(t, node, pad + suffix, 512), suffix.len() > 0,
        forall|j: int| 0 <= j < pad.len() ==> pad[j] == 1,
        pending + pad.len() <= 7,
    ensures run(t, pad, node, pending, true, out, room) == Ok(out),
    decreases pad.len(),
{
    if pad.len() > 0 {
        assert((pad + suffix).drop_first() =~= pad.drop_first() + suffix);
        assert forall|j: int| 0 <= j < pad.drop_first().len() implies pad.drop_first()[j] == 1 by {
            assert(pad.drop_first()[j] == pad[j + 1]);
        }
        reveal_with_fuel(path, 2);
        padding(t, t[node as int][1], pad.drop_first(), suffix, pending + 1, out, room);
    }
}

spec fn encode(words: Seq<Seq<u8>>, xs: Seq<u8>, pad: Seq<u8>) -> Seq<u8>
    decreases xs.len(),
{
    if xs.len() == 0 { pad }
    else { words[xs[0] as int] + encode(words, xs.drop_first(), pad) }
}

proof fn concat(t: Tree, words: Seq<Seq<u8>>, xs: Seq<u8>, pad: Seq<u8>,
    suffix: Seq<u8>, out: Seq<u8>, room: nat)
    requires words.len() == 256,
        forall|x: u8| path(t, 0, #[trigger] words[x as int], (256 + x) as u16),
        path(t, 0, pad + suffix, 512), suffix.len() > 0, pad.len() <= 7,
        forall|j: int| 0 <= j < pad.len() ==> pad[j] == 1,
        out.len() + xs.len() <= room,
    ensures run(t, encode(words, xs, pad), 0, 0, true, out, room) == Ok(out + xs),
    decreases xs.len(),
{
    if xs.len() == 0 {
        padding(t, 0, pad, suffix, 0, out, room);
        assert(out + xs =~= out);
    } else {
        symbol(t, 0, words[xs[0] as int], encode(words, xs.drop_first(), pad), xs[0], 0, true, out, room);
        concat(t, words, xs.drop_first(), pad, suffix, out.push(xs[0]), room);
        assert(out.push(xs[0]) + xs.drop_first() =~= out + xs);
    }
}

proof fn inverse(t: Tree, words: Seq<Seq<u8>>, xs: Seq<u8>, pad: Seq<u8>,
    suffix: Seq<u8>, wire: Seq<u8>, room: nat)
    requires words.len() == 256,
        forall|x: u8| path(t, 0, #[trigger] words[x as int], (256 + x) as u16),
        path(t, 0, pad + suffix, 512), suffix.len() > 0, pad.len() <= 7,
        forall|j: int| 0 <= j < pad.len() ==> pad[j] == 1,
        xs.len() <= room, stream(wire, 0, 8) == encode(words, xs, pad),
    ensures scan(t, wire, 0, 8, 0, 0, true, Seq::empty(), room) == Ok(xs),
{
    flatten(t, wire, 0, 8, 0, 0, true, Seq::empty(), room);
    concat(t, words, xs, pad, suffix, Seq::empty(), room);
    assert(Seq::empty() + xs =~= xs);
}
}
