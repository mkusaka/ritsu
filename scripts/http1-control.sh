#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
verus=${VERUS:-.tools/verus-x86-linux/verus}
mkdir -p .tools
tmp=$(mktemp -d .tools/http1.XXXXXXXX)
trap 'rm -rf "$tmp"' EXIT

python3 scripts/http-fields.py

# HTTP controls check shared protocol functions, without client or server I/O.
mkdir -p "$tmp/http/proofs" "$tmp/http/src"
if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
    rustc +stable -Vv
    lscpu | grep -E '^Model name:|^Architecture:' || true
    rustc +stable --edition 2021 -O perf/src/bin/chunk_prefix.rs -o "$tmp/chunk-prefix"
    "$tmp/chunk-prefix"
fi
mkdir -p "$tmp/http/proofs/support"
cp crates/ritsu-http-proto/proofs/support/http_roundtrip.rs "$tmp/http/proofs/support/"
cp crates/ritsu-http-proto/proofs/framing.rs "$tmp/http/proofs/"
mkdir -p "$tmp/ritsu-http/src"
cp crates/ritsu-http/src/{server_steps,server_input,transport_steps}.rs "$tmp/ritsu-http/src/"
mkdir -p "$tmp/verus-memory/proofs/support"
cp crates/verus-memory/proofs/support/std_specs.rs "$tmp/verus-memory/proofs/support/"
cp crates/ritsu-http-proto/src/{plain,packed,compact,collect,declared,headers,selection,incoming,field_line,message,parse,scan,body,extensions,outgoing}.rs "$tmp/http/src/"
http_control() {
    local name=$1 change=$2 expected=$3
    sed "$change" crates/ritsu-http-proto/src/framing.rs >"$tmp/http/src/framing.rs"
    if "$verus" "$tmp/http/proofs/framing.rs" --verify-only-module checked --verify-function "$name" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
        ! grep -Fq "$expected" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected a broken HTTP $name transition."
}
http_control coding_step 's/Coding::Other if chunked => Coding::Unsupported/Coding::Other if chunked => Coding::Chunked/' \
    '(out==Coding::Chunked)'
http_control line_byte 's/return LineStep::Complete;/return LineStep::More;/' \
    'advance(Line{bytes:old($v)'
http_control body_window 's/\*left -= used as u64;/\*left -= 0;/' \
    '*final($left)+used==*old($left)'
http_control boundary 's/Boundary::Ambiguous/Boundary::CheckCoding/' \
    '(out==Boundary::Ambiguous)'
http_control extension_total 's/total <= limit/total < limit/' \
    'out.is_some()==($old+$inc<=$max)'
http_control scan_line 's/(i, step)/(0, step)/' \
    '(0, step)'
http_control accumulate 's/total.checked_mul(radix)/total.checked_add(radix)/' \
    'out.is_some()==($total*$base+$digit<=u64::MAX)'
http_control head_part 's/if empty { HeadPart::End }/if empty { HeadPart::Field }/' \
    '(out==HeadPart::End)==($started && $empty)'
http_control chunk_delimiter 's/Some(Chunk::DataEnd(true))/Some(Chunk::Size)/' \
    'else if !$first && $delim==13'
http_control write_length 's/write_number(out, n, 10)/write_number(out, n, 16)/' \
    'length_line($length_arg)'
http_control write_chunk 's/out.extend_from_slice(data);/();/' \
    'render($payload_arg.len() as u64,16)'

if "$verus" crates/ritsu-http-proto/proofs/framing.rs --cfg ignore_transfer_control \
    --verify-only-module checked --verify-function declared >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(transfer==present)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected ignoring the presence of a transfer coding field.'

if "$verus" crates/ritsu-http-proto/proofs/framing.rs --cfg overread_chunk_control \
    --verify-only-module checked --verify-function chunk_roundtrip >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(limit==end)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected consuming the first byte after an encoded HTTP chunk.'

if "$verus" crates/ritsu-http-proto/proofs/framing.rs --cfg early_chunk_end_control \
    --verify-only-module checked --verify-function terminal_suffix >"$tmp/log" 2>&1 ||
   ! grep -Fq 'assertion failed' "$tmp/log" ||
   ! grep -Fq 'assert(used==5)' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected reporting end of body before consuming the final blank line.'

sed "s/input\[i\] != b';'/input[i] != b':'/" crates/ritsu-http-proto/src/framing.rs >"$tmp/http/src/framing.rs"
if "$verus" "$tmp/http/proofs/framing.rs" --verify-only-module checked --verify-function chunk_prefix >"$tmp/log" 2>&1 ||
    ! grep -Fq 'assertion failed' "$tmp/log" ||
    ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
    ! grep -Fq '==> $hexbytes@[out.1 as int]==59' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
echo 'Rejected a chunk size scan crossing an extension delimiter.'

cp crates/ritsu-http-proto/src/framing.rs "$tmp/http/src/"
python3 scripts/mutate.py crates/ritsu-http/src/server_input.rs "$tmp/ritsu-http/src/server_input.rs" \
    'BodyEvent::NeedInput => None' 'BodyEvent::NeedInput => Some(0)'
if "$verus" "$tmp/http/proofs/framing.rs" --verify-only-module server_input --verify-function take >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
cp crates/ritsu-http/src/server_input.rs "$tmp/ritsu-http/src/"
echo 'Rejected taking the refill cut for a completed body.'

python3 scripts/mutate.py crates/ritsu-http/src/server_input.rs "$tmp/ritsu-http/src/server_input.rs" \
    'left.min(budget)' 'left.saturating_add(1).min(budget)'
if "$verus" "$tmp/http/proofs/framing.rs" --verify-only-module server_input --verify-function direct_window >"$tmp/log" 2>&1 ||
   ! grep -Fq 'postcondition not satisfied' "$tmp/log" ||
   ! grep -Fq 'n <= body.payload_left()' "$tmp/log"; then
    cat "$tmp/log" >&2
    exit 1
fi
cp crates/ritsu-http/src/server_input.rs "$tmp/ritsu-http/src/"
echo 'Rejected a direct read reaching one byte past the payload boundary.'

# The bulk copy must stop at both ends of a line and at the limit.
plain_control() {
    local change=$1 expected=$2
    sed "$change" crates/ritsu-http-proto/src/plain.rs >"$tmp/http/src/plain.rs"
    if cmp -s crates/ritsu-http-proto/src/plain.rs "$tmp/http/src/plain.rs" ||
        "$verus" "$tmp/http/proofs/framing.rs" --verify-only-module plain >"$tmp/log" 2>&1 ||
        ! grep -Fq "$expected" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
}
plain_control "s/ | (block\[k\] == b'\\\\n')//" 'invariant not satisfied'
plain_control "s/ && input\[n\] != b'\\\\r'//" 'invariant not satisfied'
plain_control 's/if input.len() < room {/if true {/' 'final(bytes).len() <= limit'
plain_control 's/extend_from_slice(&input\[..n\])/extend_from_slice(\&input[..n \/ 2])/' 'postcondition not satisfied'
plain_control '/found = found/s/==/!=/1' 'invariant not satisfied'
plain_control '/found = found/s/==/!=/2' 'invariant not satisfied'
plain_control 's/while n < len/while n > len/' 'postcondition not satisfied'
plain_control 's/let room = limit - bytes.len();/return 0; let room = limit - bytes.len();/' 'postcondition not satisfied'
echo 'Rejected eight bulk copies that skip a line end, give up early, pass the limit or lose bytes.'

# Packed HTTP/1 headers.
proto=crates/ritsu-http-proto
cp "$proto/proofs/packed.rs" "$tmp/http/proofs/"
packed_control() {
    local routine=$1
    shift
    python3 scripts/mutate.py "$proto/src/packed.rs" "$tmp/http/src/packed.rs" "$1" "$2"
    if "$verus" "$tmp/http/proofs/packed.rs" --verify-only-module packed --verify-function "$routine" >"$tmp/log" 2>&1 ||
        ! grep -Fq "$3" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    echo "Rejected HTTP/1 packed mutation: $1 -> $2 ($3)"
}
packed_control head_size 'let budget = cap - used;' 'let budget = cap;' 'postcondition not satisfied'
packed_control head_size 'estimate > isize::MAX' 'estimate == isize::MAX' 'postcondition not satisfied'
packed_control split 'number(input, 8)' 'number(input, 4)' 'postcondition not satisfied'
packed_control split 'number(input, 8)' 'number(input, 9)' 'precondition not satisfied'
packed_control split 'self.0 = &input[n..]' 'self.0 = input' 'postcondition not satisfied'
packed_control is_token "b'~'" "b':'" 'postcondition not satisfied'
packed_control matches_name 'fold(a[i]) != fold(b[i])' 'a[i] != b[i]' 'postcondition not satisfied'
packed_control bytes '(n / 256 % 256)' '(n / 512 % 256)' 'postcondition not satisfied'

cp "$proto/src/"{plain,packed}.rs "$tmp/http/src/"
http_parser_control() {
    local scope=(--verify-only-module "$2")
    # read_head needs the scan context. The blank-line case also exhausts the
    # default budget searching for further errors after the suffix invariant.
    if [[ $1 != read_head ]]; then
        scope+=(--verify-function "$1")
    elif [[ $3 == 'line.is_empty(),' ]]; then
        scope+=(--rlimit 100)
    fi
    shift
    local src=${1##*::} diagnostic=$4
    python3 scripts/mutate.py "$proto/src/$src.rs" "$tmp/http/src/$src.rs" "$2" "$3"
    if "$verus" "$tmp/http/proofs/framing.rs" "${scope[@]}" >"$tmp/log" 2>&1 ||
        ! grep -Fq "$diagnostic" "$tmp/log" || ! grep -Fq "$src.rs:" "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
    cp "$proto/src/$src.rs" "$tmp/http/src/"
    echo "Rejected HTTP/1 $src mutation: $2"
}
http_parser_control Headers::keep headers::selection 'self.end = self.text.len();' 'self.end = 0;' 'assertion failed'
http_parser_control Headers::keep headers::selection 'compact(&mut self.text, self.end, keep)' 'compact(&mut self.text, 0, keep)' 'postcondition not satisfied'
http_parser_control content_length declared 'number(item, 10)' 'number(item, 16)' 'postcondition not satisfied'
http_parser_control content_length declared '!consistent(length, value)' 'false' 'assertion failed'
http_parser_control coding declared 'chunked || is_token(item)' 'true' 'postcondition not satisfied'
http_parser_control declared declared 'boundary(length, next.is_some(), legacy)' 'boundary(length, false, legacy)' 'postcondition not satisfied'
http_parser_control next declared "s[i] != b','" "s[i] != b';'" 'assertion failed'
http_parser_control inspect collect '!is_token(key)' 'false' 'assertion failed'
http_parser_control count_field collect '*count += 1' '*count += 0' 'postcondition not satisfied'

# Missing the blank line breaks the suffix invariant before the final postcondition.
http_parser_control read_head scan 'line.is_empty(),' 'false,' 'invariant not satisfied at end of loop body'
grep -Fq 'answer == walk(Ok(self.cursor(false)),input@.skip(used as int)' "$tmp/log" || { cat "$tmp/log" >&2; exit 1; }
http_parser_control read_head scan 'used += n;' 'used += 0;' 'assertion failed'
http_parser_control feed scan 'self.failure = Some(error)' 'self.failure = None' 'postcondition not satisfied'
http_parser_control chunk_size body '!extension.is_empty()' 'extension.is_empty()' 'postcondition not satisfied'
http_parser_control step body 'if is_forbidden_trailer(name)' 'if false' 'postcondition not satisfied'
http_parser_control step body 'self.trailer_bytes += 1' 'self.trailer_bytes += 0' 'postcondition not satisfied'
http_parser_control ChunkedDecoder::decode body 'self.failure = Some(error)' 'self.failure = None' 'postcondition not satisfied'
http_parser_control BodyDecoder::decode body 'take(input, left, max)' 'take(input, left, 0)' 'postcondition not satisfied'
http_parser_control ChunkedDecoder::decode body 'used + data.len()' 'used' 'postcondition not satisfied'
http_parser_control quoted extensions 'rest[i + 1..]' 'rest[1..]' 'invariant not satisfied'
http_parser_control one extensions 'quoted(&rest[2..])' 'quoted(&rest[1..])' 'postcondition not satisfied'
http_parser_control Headers::append_bytes headers::incoming 'if !crate::collect::valid_value(value)' 'if false' 'assertion failed'
http_parser_control Headers::append_bytes headers::incoming 'self.text.extend_from_slice(value);' 'self.text.extend_from_slice(name);' 'assertion failed'
http_parser_control write_request outgoing '[method, b" ", target,' '[target, b" ", method,' 'assertion failed'
http_parser_control write_request outgoing 'target, b" HTTP/1.1"' 'target, b" HTTP/1.0"' 'assertion failed'
http_parser_control write_head outgoing 'extend_from_slice(start[4])' 'extend_from_slice(start[3])' 'assertion failed'
http_parser_control write_head outgoing '!valid_value(v)' 'false' 'postcondition not satisfied'
http_parser_control is_managed outgoing 'matches_name(name, "content-length".as_bytes())' 'false' 'postcondition not satisfied'
http_parser_control write_head outgoing 'write_length(out, length);' 'write_length(out, BodyLength::None);' 'postcondition not satisfied'

# HTTP/1 field structure and serialization.
cp crates/ritsu-http-proto/proofs/field_line.rs "$tmp/http/proofs/"
field_control() {
    local routine=$1
    shift
    python3 scripts/mutate.py crates/ritsu-http-proto/src/field_line.rs \
        "$tmp/http/src/field_line.rs" "$1" "$2"
    if "$verus" "$tmp/http/proofs/field_line.rs" --verify-only-module field_line --verify-function "$routine" >"$tmp/log" 2>&1 ||
        ! grep -Fq 'postcondition not satisfied' "$tmp/log"; then
        cat "$tmp/log" >&2
        exit 1
    fi
}
field_control field_colon '!line.is_empty()' 'line.len() > 1'
field_control field_colon 'i > 0 && matches!' 'i > 2 && matches!'
field_control field_colon 'fields >= limit' 'fields > limit'
field_control write_field '[13u8, 10]' '[10u8, 10]'
field_control write_field 'extend_from_slice(value)' 'extend_from_slice(name)'
echo 'Rejected five HTTP/1 field mutations.'
