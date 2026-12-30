#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
mkdir -p .tools
tmp=$(mktemp -d .tools/http2.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT

mkdir -p "$tmp/codec/proofs/support" "$tmp/codec/src/h2"
cp crates/ritsu-http-proto/proofs/h2_frame.rs "$tmp/codec/proofs/"
cp crates/ritsu-http-proto/proofs/support/h2_frame.rs "$tmp/codec/proofs/support/"
cp crates/ritsu-http-proto/src/h2/{frame,frame_bytes,settings}.rs "$tmp/codec/src/h2/"
codec_control() {
    local routine=$1
    shift
    local file=${3:-frame_bytes}.rs expected=${4:-postcondition not satisfied}
    python3 scripts/mutate.py "crates/ritsu-http-proto/src/h2/$file" \
        "$tmp/codec/src/h2/$file" "$1" "$2"
    if "$verus" "$tmp/codec/proofs/h2_frame.rs" --verify-only-module "${file%.rs}" --verify-function "$routine" >"$tmp/log" 2>&1 ||
       ! grep -Fq "$expected" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "crates/ritsu-http-proto/src/h2/$file" "$tmp/codec/src/h2/"
    echo "Rejected HTTP/2 production change: $1 -> $2"
}
codec_control check 'block != (ty == 9)' 'block == (ty == 9)'
codec_control check 'len / 6 > settings::ENTRIES' 'len / 6 >= settings::ENTRIES'
codec_control next_block 'self.flags & END_HEADERS == 0' 'self.flags & END_HEADERS != 0'
codec_control discards_payload 'self.ty == 2 && self.len != 5' 'self.ty == 2 && self.len == 5'
codec_control content 'data[0] as usize } else' '0usize } else'
codec_control Input::payload 'self.skipped += n;' 'self.skipped = n;'
codec_control Input::payload 'self.block = header.next_block();' 'self.block = None;'

codec_control apply 'fixed = true;' 'fixed = false;' settings 'invariant not satisfied at end of loop body'
codec_control apply 'value > 0x7fff_ffff' 'value >= 0x7fff_ffff' settings
codec_control apply 'next.header_table_size = value' 'next.header_table_size = 0' settings 'invariant not satisfied at end of loop body'

codec_control read_header 'stream: word(&bytes[5..]) & MASK' 'stream: word(&bytes[5..])' frame
codec_control decode '0 if h.stream == 0' '0 if h.stream != 0' frame
codec_control Codec::receive 'return (0, Err(e));' 'return (0, Err(Error::Protocol));' frame
codec_control Codec::receive 'if let Err(e) = result {
            self.failed = Some(e);' 'if let Err(_) = result { self.failed = None;' frame
codec_control enqueue 'self.owed -= 1;' 'self.owed -= 0;' frame
codec_control Codec::advance 'self.local_limit.max(limit)' 'limit' frame
codec_control decode '*limit = awaiting.take()' '*limit = (*awaiting)' frame
codec_control encode_frame 'self.output.extend_from_slice(&[ty, flags]);' 'self.output.extend_from_slice(&[flags, ty]);' frame 'assertion failed'
codec_control zero_tail 'if data[i] != 0' 'if data[i] == 0' frame
codec_control encode_frame 'self.out_block = h.next_block();' 'self.out_block = None;' frame
codec_control Codec::advance 'if !advance(&mut self.written, count,' 'if !advance(&mut self.written, 0,' frame 'assertion failed'

codec_control data_header 'h.ty != 0 || h.padded() ||' 'h.ty != 0 ||' frame
codec_control data_prefix 'self.output[2] = c;' 'self.output[2] = b;' frame 'assertion failed'
codec_control Codec::append 'self.output.len() > settings::INITIAL - data.len()' 'self.output.len() >= settings::INITIAL - data.len()' frame
codec_control collect 'if !valid {' 'if valid {' frame
codec_control checked_header 'if self.first && (h.ty != 4' 'if self.first && (h.ty == 4' frame
codec_control Codec::receive 'flags: header.flags,' 'flags: 0,' frame
codec_control valid_output '0 => 1 | PADDED,' '0 => 1 & PADDED,' frame
codec_control valid_output '1 => 1 | END_HEADERS' '1 => 1 & END_HEADERS' frame
codec_control valid_output 'END_HEADERS | PADDED' 'END_HEADERS & PADDED' frame
codec_control valid_output 'PADDED | PRIORITY,' 'PADDED & PRIORITY,' frame
codec_control valid_output '2 => self.len == 5,' '' frame
codec_control valid_output '2 => self.len == 5,' '2 => self.len != 5,' frame

for rule in overread oversize padding replay; do
    if "$verus" crates/ritsu-http-proto/proofs/h2_frame.rs --cfg "h2_$rule" \
        --verify-root --verify-function "$rule" >"$tmp/log" 2>&1 ||
       ! grep -Fq 'assertion failed' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected HTTP/2 frame control: $rule"
done
