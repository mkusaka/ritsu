#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
mkdir -p .tools
tmp=$(mktemp -d .tools/websocket.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT

# WebSocket: change production rules only, retaining the full parser contract.
mkdir -p "$tmp/ws/src/frame" "$tmp/ws/proofs/support"
cp crates/ritsu-ws/proofs/support/ws_header.rs "$tmp/ws/proofs/support/"
cp crates/ritsu-ws/proofs/websocket.rs "$tmp/ws/proofs/"
cp crates/ritsu-ws/src/frame/mask.rs "$tmp/ws/src/frame/"
ws_control() {
    local routine=$1
    shift
    python3 scripts/mutate.py crates/ritsu-ws/src/frame/rules.rs "$tmp/ws/src/frame/rules.rs" "$1" "$2"
    if "$verus" "$tmp/ws/proofs/websocket.rs" --verify-only-module rules --verify-function "$routine" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
}
ws_control close_code 'Self::FrameTooBig | Self::MessageTooBig => CloseCode(1009)' 'Self::FrameTooBig => CloseCode(1009)'
ws_control close_code 'Self::InvalidUtf8 => CloseCode(1007)' 'Self::InvalidUtf8 => CloseCode(1002)'
ws_control close_code '_ => CloseCode(1002)' '_ => CloseCode(1009)'
ws_control bits 'Self::Ping => 0x9' 'Self::Ping => 0xa'
ws_control is_control 'Self::Close | Self::Ping | Self::Pong' 'Self::Close | Self::Ping'
ws_control start 'first & 0x70' 'first & 0x60'
ws_control start '0x2 => Opcode::Binary' '0x3 => Opcode::Binary'
ws_control start 'Opcode::Continuation, false' 'Opcode::Continuation, true'
ws_control start 'opcode.is_control() && !fin' 'opcode.is_control() && fin'
ws_control layout 'Role::Server, false' 'Role::Server, true'
ws_control layout 'short as usize > MAX_CONTROL_PAYLOAD' 'short as usize > 126'
ws_control admit 'length <= 0xffff' 'length < 0xffff'
ws_control admit 'length >= 0x8000_0000_0000_0000' 'length > 0x8000_0000_0000_0000'
ws_control admit 'length > max_frame' 'length >= max_frame'
ws_control admit 'max_message.saturating_sub(used)' 'max_message'
ws_control header 'h[key_at + 3]' 'h[key_at + 2]'
ws_control header '*size += length' '*size = length'
ws_control consume '*received += count' '*received += count / 2'
ws_control read_header 'while n < input.len()' 'while n < input.len() && n < 1'
ws_control read_header 'header(h, *filled, role, open,' 'header(h, *filled, role, !open,'
ws_control start 'Err(ProtocolError::UnknownOpcode(bits))' 'Err(ProtocolError::ReservedBits)'
ws_control layout 'return Err(ProtocolError::Masked)' 'return Err(ProtocolError::ControlTooLong)'
ws_control admit 'return Err(ProtocolError::MessageTooBig)' 'return Err(ProtocolError::FrameTooBig)'
ws_control read_header $'Ok(None) => {}\n            Err(error) => return Err(error)' $'Ok(None) => {}\n            Err(_) => return Err(ProtocolError::ReservedBits)'
ws_control CloseCode::new '1000..=1003' '1000..=1005'
ws_control close_prefix 'payload[0] as u16 * 256' 'payload[0] as u16 * 255'
ws_control close_prefix 'payload.split_at(2)' 'payload.split_at(1)'
ws_control Encoder::new 'closed: false' 'closed: true'
ws_control begin 'if self.closed {' 'if false {'
ws_control begin 'masked != matches!' 'masked == matches!'
ws_control begin 'length > MAX_CONTROL_PAYLOAD' 'length > 126'
ws_control begin 'self.closed = matches!(opcode, Opcode::Close)' 'self.closed = false'
ws_control begin 'self.open = !fin' 'self.open = fin'
ws_control begin '0x80 } else { 0 } | opcode.bits()' '0x40 } else { 0 } | opcode.bits()'
cp crates/ritsu-ws/src/frame/rules.rs "$tmp/ws/src/frame/"
ws_mask_control() {
    local routine=$1
    shift
    python3 scripts/mutate.py crates/ritsu-ws/src/frame/mask.rs "$tmp/ws/src/frame/mask.rs" "$1" "$2"
    if "$verus" "$tmp/ws/proofs/websocket.rs" --verify-only-module mask --verify-function "$routine" >"$tmp/log" 2>&1 ||
        ! grep -Eq 'invariant not satisfied|assertion failed|postcondition not satisfied' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
}
ws_mask_control turned 'offset % 4' 'offset % 3'
ws_mask_control xor 'bytes[i] ^= key[i % 4]' 'bytes[i] ^= key[i % 3]'
ws_mask_control blocks 'xor(&mut bytes[i..], phase)' 'xor(&mut bytes[i..], [0; 4])'
ws_mask_control blocks 'xor_wide(&mut bytes[i..i + 64], phase)' 'xor_wide(&mut bytes[i..i + 64], [0; 4])'
ws_mask_control xor_wide 'xor(d, key)' 'xor(d, [0; 4])'
ws_mask_control whole_blocks 'append_blocks::<16>(out, key,' 'append_blocks::<16>(out, [0; 4],'
ws_mask_control whole_blocks 'append_blocks::<64>(out, key,' 'append_blocks::<64>(out, [0; 4],'
ws_mask_control xor_word '(z >> 8) as u8' '(z >> 16) as u8'
ws_mask_control extend_masked 'tail[start_tail + j] = rest[start_tail + j] ^ key[j]' 'tail[start_tail + j] = rest[start_tail + j]'
# The codec root also needs the ordinary message types and checked UTF-8 contracts.
mkdir -p "$tmp/ws/proofs/support" "$tmp/verus-memory/proofs/support"
cp crates/verus-memory/proofs/support/std_specs.rs "$tmp/verus-memory/proofs/support/"
cp crates/ritsu-ws/proofs/codec.rs "$tmp/ws/proofs/"
cp crates/ritsu-ws/proofs/support/{text,trace,ws_stream,ws_fragments}.rs "$tmp/ws/proofs/support/"
cp crates/ritsu-ws/src/frame/mask.rs "$tmp/ws/src/frame/"
cp crates/ritsu-ws/src/{frame,message,utf8}.rs "$tmp/ws/src/"
ws_codec_control() {
    local routine=$1
    shift
    local source=crates/ritsu-ws/src/$1.rs dest=$tmp/ws/src/$1.rs
    python3 scripts/mutate.py "$source" "$dest" "$2" "$3"
    if "$verus" "$tmp/ws/proofs/codec.rs" --verify-only-module "$1" --verify-function "$routine" >"$tmp/log" 2>&1 ||
        ! grep -Eq 'invariant not satisfied|assertion failed|postcondition not satisfied' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$source" "$dest"
}
ws_codec_control is_complete utf8 'self.len == 0' 'self.len == 1'
ws_codec_control push utf8 'self.len = tail.len()' 'self.len = 0'
ws_codec_control advance frame 'return Ok((used, event));' 'return Ok((input.len(), event));'
ws_codec_control advance frame $'Ok(n) => used += n,\n                    Err(error) => {\n                        self.failure = Some(error);' $'Ok(n) => used += n,\n                    Err(error) => {\n                        self.failure = None;'
ws_codec_control advance frame $'Ok(event) => event,\n                Err(error) => {\n                    self.failure = Some(error);' $'Ok(event) => event,\n                Err(error) => {\n                    self.failure = None;'
ws_codec_control finish frame 'self.closed = true' 'self.closed = false'
ws_codec_control finish frame 'Some(Event::Message(Message::Binary(data)))' 'Some(Event::Message(Message::Binary(Vec::new())))'
ws_codec_control payload frame 'turned(frame.key.unwrap_or([0; 4]), frame.received)' 'turned(frame.key.unwrap_or([0; 4]), 0)'
ws_codec_control payload frame 'extend_masked(&mut self.control, key, bytes)' 'extend_masked(&mut self.control, [0; 4], bytes)'
ws_codec_control finish frame 'Some(Event::Pong(data))' 'Some(Event::Ping(data))'
ws_codec_control finish frame 'Some(Event::Close(status))' 'Some(Event::Close(None))'
ws_codec_control short_binary frame 'extend_masked(&mut payload, key, &input[6..n]);' 'extend_masked(&mut payload, [0; 4], &input[6..n]);'
ws_codec_control advance frame 'let result = self.payload(input, &mut used);' 'if used == input.len() { return Ok((used, None)); } let result = self.payload(input, &mut used);'
ws_codec_control prepare frame 'Opcode::Continuation => {}' 'Opcode::Continuation => self.partial = Some(Partial::Binary(Vec::new())),'
ws_codec_control encode frame 'self.begin(fin, opcode, payload.len(), key.is_some())?' 'self.begin(true, opcode, payload.len(), key.is_some())?'
ws_codec_control encode frame 'out.push(mask | 126)' 'out.push(mask | 127)'
ws_codec_control encode frame '                (n >> 56) as u8' '                (n >> 48) as u8'
echo 'Rejected incorrect WebSocket headers, budgets, consumption, masks, text, terminal states and output.'
