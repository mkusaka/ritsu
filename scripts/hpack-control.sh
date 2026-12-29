#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
mkdir -p .tools
tmp=$(mktemp -d .tools/hpack.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT

# HPACK: apply each wrong rule to the production body, not the contract.
hpack=crates/ritsu-http-proto
mkdir -p "$tmp/http/src/h2/hpack"
mkdir -p "$tmp/http/proofs/specs"
cp "$hpack/proofs/specs/"{hpack_bits,hpack_round_trip}.rs "$tmp/http/proofs/specs/"
cp "$hpack/src/packed.rs" "$tmp/http/src/"
cp "$hpack/proofs/hpack.rs" "$tmp/http/proofs/"
cp "$hpack/src/h2/hpack/"{bounds,bits,decode,encode}.rs "$tmp/http/src/h2/hpack/"
hpack_control() {
    local routine=$1
    shift
    local file=${3:-bounds}.rs
    local source=$hpack/src/h2/hpack/$file copy=$tmp/http/src/h2/hpack/$file
    sed "$1" "$source" >"$copy"
    if cmp -s "$source" "$copy" ||
        "$verus" "$tmp/http/proofs/hpack.rs" --verify-only-module "${file%.rs}" --verify-function "$routine" >"$tmp/log" 2>&1 ||
        ! grep -Fq "$2" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$source" "$copy"
}
hpack_control slot 's/index - 62 < count/index - 62 <= count/' 'postcondition not satisfied'
hpack_control evict 's/while \*used > room/while *used > room \&\& room != 0/' 'postcondition not satisfied'
hpack_control insert 's/evict(entries, used, limit - bytes)/evict(entries, used, limit)/' 'postcondition not satisfied'
hpack_control charge 's/let bytes = name + value + 32;/let bytes = name + value;/' 'postcondition not satisfied'
hpack_control accumulate 's/n.checked_add(part as usize)/Some(n.wrapping_add(part as usize))/' 'postcondition not satisfied'
hpack_control append 's/field.value.extend_from_slice(value);/field.value.extend_from_slice(value); field.sensitive = false;/' 'postcondition not satisfied'
hpack_control insert 's/evict(entries, used, limit - bytes)/evict(entries, used, 0)/' 'postcondition not satisfied'
hpack_control integer 's/if byte < 128 {/if byte <= 128 {/' 'postcondition not satisfied'
hpack_control updates 's/count == 1 \&\& n < \*limit/count == 1 \&\& n <= *limit/' 'postcondition not satisfied'
hpack_control lookup 's/Some(fixed\[i\])/Some(fixed[0])/' 'postcondition not satisfied'
hpack_control decode 's/let side = (byte >> bit) \& 1;/let side = (byte >> bit) \& 0;/' 'postcondition not satisfied' bits
hpack_control decode 's/pending > 7/pending > 8/' 'postcondition not satisfied' bits
hpack_control decode 's/node >= 512/node > 512/' 'invariant not satisfied' bits
hpack_control block 's/self.failure = Some(e)/self.failure = None/' 'postcondition not satisfied' decode
hpack_control fields 's/input.len() > 65536/input.len() > 65537/' 'invariant not satisfied' decode
hpack_control number 's/\*input = \&input\[len\.\.\];/*input = \&input[0..];/' 'postcondition not satisfied' decode
hpack_control fields 's/if add {$/if !add {/' 'assertion failed' decode
hpack_control fields 's/let never = tag \& 0xf0 == 0x10;/let never = false;/' 'assertion failed' decode
hpack_control encode 's/field.sensitive || protect/protect/' 'precondition not satisfied' encode
hpack_control emit 's/if !never \&\& value/if value/' 'assertion failed' encode
hpack_control prefix 's/rest >>= 7/rest >>= 6/' 'invariant not satisfied' encode
# A successful history alone would still allow these spurious failures.
hpack_control block 's/let result = self.fields(block, input, fixed, tree);/let result = if self.used != 0 { Err(Error::Limit) } else { self.fields(block, input, fixed, tree) };/' 'postcondition not satisfied' decode
hpack_control fields 's/if fields.len() >= 100 || left < 32/if fields.len() >= 99 || left < 32/' 'postcondition not satisfied' decode
hpack_control string 's/let len = number(input, 127)?;/let len = number(input, 127)?; if len == 127 { return Err(Error::Limit); }/' 'postcondition not satisfied' decode
hpack_control encode 's/let mut out = Vec::new();/if used == 8192 { return Err(Error::Limit); } let mut out = Vec::new();/' 'postcondition not satisfied' encode
hpack_control protect 's/matches_name(name, b"cookie")/false/' 'postcondition not satisfied' encode
hpack_control encode 's/field.sensitive || protect(\&field.name)/field.sensitive/' 'precondition not satisfied' encode
hpack_control prefix 's/out.push(tag | mask);/out.push(mask);/' 'invariant not satisfied' encode
echo 'Rejected HPACK index, lookup, accounting, sensitivity, eviction, integer, resize, padding, EOS, failure, block limit, progress, instruction, encoding and round-trip errors.'
