"""Run bounded Kani harnesses on live source and check their planted defects in a disposable tree."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from mutate import mutate
from proof_inputs import reached

ROOT = Path(__file__).resolve().parents[1]
TOOL = ".tools/kani/bundle/bin/kani"
HTTP = "crates/ritsu-http-proto/src/"
WS = "crates/ritsu-ws/src/"
CELL = "crates/ritsu/src/core/task/cell.rs"
# Harness, production file, original, mutation, required failed check.
CASES = {
    HTTP + "lib.rs": [
        ("hpack_integer", HTTP + "h2/hpack/encode.rs", "out.push(tag | n as u8);", "out.push(tag | (n as u8 ^ 1));", "HPACK integer round trip"),
        ("hpack_huffman", HTTP + "h2/hpack/bits.rs", "output[written] = octet;", "output[written] = octet ^ 1;", "HPACK Huffman symbol"),
        ("http1_head", HTTP + "outgoing.rs", 'let start: [&[u8]; 5] = [method, b" ", target, b" HTTP/1.1", b"\\r\\n"];', 'let start: [&[u8]; 5] = [method, b" ", b"/", b" HTTP/1.1", b"\\r\\n"];', "HTTP/1 request round trip"),
        ("http1_request_split", HTTP + "framing.rs", "*cr = true;", "*cr = false;", "HTTP/1 split preserves pending CR"),
        ("http1_request_version", HTTP + "parse.rs", "b'0'..=b'9'] => Some(Ok(Version::Http11)),", "b'0'..=b'9'] => Some(Ok(Version::Http10)),", "HTTP/1 request version from wire"),
        ("http1_response_head", HTTP + "encode.rs", "for part in status_line(status, &status.digits()) {", 'for part in status_line(status, b"100") {', "HTTP/1 response status round trip"),
        ("http1_chunk_short_size", HTTP + "framing.rs", "append_digit(value.unwrap(), input[i], 16)", "append_digit(value.unwrap(), input[i], 10)", "HTTP/1 short hexadecimal size"),
        ("http1_chunk_magnitude", HTTP + "framing.rs", "match total.checked_mul(radix) {", "match Some(total.saturating_mul(radix)) {", "HTTP/1 chunk magnitude"),
        ("http1_chunks", HTTP + "encode.rs", "write_chunk(out, data);", "write_chunk(out, &data[..data.len().saturating_sub(1)]);", "HTTP/1 chunk split round trip"),
        ("quic_varint", HTTP + "h3/varint.rs", "write(out, n, 1, 0);", "write(out, n ^ 1, 1, 0);", "QUIC integer round trip"),
        ("h3_header", HTTP + "h3/frame.rs", "varint::encode(&mut bytes, kind);", "varint::encode(&mut bytes, kind ^ 1);", "HTTP/3 frame round trip"),
        ("h3_header_limit", HTTP + "h3/frame.rs", "_ if len > 1_048_576 =>", "_ if len >= 1_048_576 =>", "HTTP/3 payload limit"),
        ("h2_header", HTTP + "h2/frame.rs", "word(&bytes[5..]) & MASK,", "word(&bytes[5..]) & (MASK & !1),", "HTTP/2 reserved stream bit"),
        ("qpack_integer_and_prefix", HTTP + "h3/qpack/number.rs", "out.push(tag + n as u8);", "out.push(tag + (n as u8 ^ 1));", "QPACK integer round trip"),
        ("qpack_static_section", HTTP + "h3/qpack/encode.rs", "emit(out, 192, 63, i);", "emit(out, 192, 63, i ^ 1);", "QPACK indexed round trip"),
        ("qpack_instructions", HTTP + "h3/qpack/stream.rs", "State::Decoder if b == 0x7f => State::More(63, 0),", "State::Decoder if b == 0x7f => State::Decoder,", "QPACK cancellation continuation"),
    ],
    "scripts/checkers/ws_wire.rs": [
        ("websocket_head", WS + "frame/rules.rs", "let short = second & 0x7f;", "let short = (second & 0x7f) ^ 1;", "WebSocket extended header length"),
        ("websocket_frame", WS + "frame.rs", "out.push(first);", "out.push(first ^ 8);", "WebSocket binary round trip"),
        ("websocket_mask_blocks", WS + "frame/mask.rs", "chunks.iter().copied()", "chunks.iter().rev().copied()", "WebSocket mask block order"),
        ("websocket_mask", WS + "frame/mask.rs", "let k = offset % 4;", "let k = offset.wrapping_add(1) % 4;", "WebSocket mask phase"),
    ],
    "scripts/checkers/task_cell.rs": [
        ("replace_one_waker_slot", CELL, "&mut *value", "&mut *value.add(1)", "pointer outside object bounds"),
    ],
    "scripts/checkers/task_pin.rs": [
        ("child_ready_boundary", "crates/ritsu/src/runtime/ready.rs", "self.registered = key.is_none();", "self.registered = false;", "live child waiter is notified once"),
        ("native_wake_requests", "crates/ritsu/src/core/task/requests.rs", "    waker.wake()", "    drop(waker)", "one call per wake request"),
        ("projected_future_drops_in_place", "crates/ritsu/src/core/task.rs", "self.with(|stage| *stage = Stage::Empty)", "self.with(|stage| drop(mem::replace(stage, Stage::Empty)))", "task destroyed at its pinned address"),
    ],
    "scripts/checkers/runtime_words.rs": [
        ("packed_tickets", "crates/verus-memory/src/word_steps.rs", "ticket >= 128", "false", "ticket byte and metadata"),
        ("ticket_revision_and_stamp", "crates/ritsu/src/primitives/version_steps.rs", "(next, next == u64::MAX, true)", "(next, false, true)", "last revision seals"),
        ("seats_and_credits", "crates/ritsu/src/core/room/line.rs", "*free += units;\n    serve(waiting, served, free)", "*free += 0;\n    serve(waiting, served, free)", "seat refund conserves capacity"),
        ("credit_contract", "crates/ritsu/src/permit_steps.rs", "(free + 1, false)", "(free, false)", "has_waiter"),
        ("many_refunds", "scripts/checkers/runtime_words.rs", "let (after, handoff) = credit::release_credit(balance, false);", "let (after, handoff) = credit::release_credit(balance, true);", "refund step preserves the balance"),
        ("arena_layout", "crates/verus-memory/src/arena_lookup.rs", "matches_generation(generation, cell.generation) && ", "", "stale generation cannot edit reused slot"),
    ],
    # For std contracts the defect is an incorrect call at the adapter boundary,
    # not a patch to the pinned compiler's standard library.
    "scripts/checkers/std_boundaries.rs": [
        ("checked_utf8", "scripts/checkers/std_boundaries.rs", "e.valid_up_to(),", "e.valid_up_to() + 1,", "UTF-8 error starts at the lead octet"),
        ("reserve_drain_extend_rotate", "scripts/checkers/std_boundaries.rs", "deque.rotate_left(cut);", "deque.rotate_left(0);", "deque rotation preserves order"),
        ("minimum_binding", "scripts/checkers/std_boundaries.rs", "map.first_entry()", "map.last_entry()", "first entry is the minimum binding"),
        ("exclusive_guard", "scripts/checkers/std_boundaries.rs", "*guard = after;", "*guard = before;", "guard writes its own object"),
        ("string_and_socket", "scripts/checkers/std_boundaries.rs", "text.to_ascii_lowercase()", "text.to_string()", "only ASCII is folded"),
    ],
}
DRIVERS = {"scripts/kani_checks.py", "scripts/bootstrap.sh", "scripts/checkers/install-kani.sh", "scripts/proof_inputs.py", "scripts/mutate.py"}


def check(root, cases, *, controls=True):
    if sys.platform == "darwin":
        native_mutex = {"child_ready_boundary", "exclusive_guard"}
        for harness, *_ in cases:
            if harness in native_mutex:
                print(f"Skip {harness} on macOS: Kani cannot enter pthread_mutexattr_init; the harness runs on Linux CI.", flush=True)
        cases = [case for case in cases if case[0] not in native_mutex]
        if not cases:
            raise SystemExit("No selected Kani harness can run on this platform")
        # The chunk round trip passes its unchanged timeout in isolation.
        if root == HTTP + "lib.rs" and len(cases) > 1:
            chunk = [case for case in cases if case[0] == "http1_chunks"]
            if chunk:
                check(root, chunk, controls=controls)
                cases = [case for case in cases if case[0] != "http1_chunks"]
    tool = ROOT / TOOL
    if not tool.is_file():
        raise SystemExit("Run bash scripts/bootstrap.sh --kani first")
    env = dict(os.environ, PATH=f"{tool.parent}{os.pathsep}{os.environ['PATH']}",
               RUSTFLAGS="--edition=2021 --check-cfg=cfg(verus_only,ritsu_model,test) --check-cfg=cfg(feature,values(any()))")
    if root not in ("scripts/checkers/task_cell.rs", "scripts/checkers/runtime_words.rs"):
        # Expose constant shapes without dropping assertion or overflow checks.
        env["RUSTFLAGS"] += " -C opt-level=1 -C debug-assertions=yes -C overflow-checks=yes"
    if root == HTTP + "lib.rs":
        env["RUSTFLAGS"] += (' --check-cfg=cfg(ritsu_http_core_only)'
                             ' --cfg=feature="alloc" --cfg=feature="std"'
                             ' --cfg=feature="unstable-h2" --cfg=feature="unstable-h3"')
    with tempfile.TemporaryDirectory(prefix="ritsu-kani-") as temp:
        work = Path(temp)
        http = root == HTTP + "lib.rs"
        # Local wall time can be much longer under contention; keep solver bounds unchanged.
        mac = sys.platform == "darwin"
        args = [tool, "--output-format", "terse", "--target-dir", work / "out",
                "-Z", "unstable-options", "--harness-timeout", "600s" if mac else "90s"]
        jobs = ["-j", "2"] if http and not mac and len(cases) > 1 else []
        if root == "scripts/checkers/runtime_words.rs":
            args.extend(["-Z", "function-contracts"])
        if root == "scripts/checkers/task_pin.rs":
            args.extend(["-Z", "stubbing"])
        args.append(root)
        # Run the original in the checkout, not a captured version of the production text.
        result = subprocess.run([*args, *jobs, *(arg for harness, *_ in cases for arg in ("--harness", harness))],
                                cwd=ROOT, env=env)
        if result.returncode:
            raise SystemExit(f"Kani failed on {root} (exit {result.returncode})")
        if not controls:
            return
        for source in reached([ROOT / root], {}):
            target = work / source.relative_to(ROOT)
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
        for harness, path, old, new, expected in cases:
            source = (ROOT / path).read_text()
            (work / path).write_text(mutate(source, old, new))
            try:
                result = subprocess.run([*args, "--harness", harness], cwd=work, env=env,
                                        text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
                # A compiler error, timeout or unrelated assertion is not a rejected defect.
                failure = next((line for line in result.stdout.splitlines()
                                if line.startswith("Failed Checks:") and expected.casefold() in line.casefold()), None)
                if not result.returncode or failure is None:
                    raise SystemExit(f"{harness}: expected failed check {expected!r}\n{result.stdout}")
                print(f"Rejected {harness}: {failure}", flush=True)
            finally:
                (work / path).write_text(source)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("roots", metavar="ROOT", nargs="*", help="check only the specified source roots")
    parser.add_argument("--harness", action="append", help="run a named harness (repeatable)")
    parser.add_argument("--positive-only", action="store_true", help="local iteration without the control")
    args = parser.parse_args()
    if unknown := set(args.roots) - CASES.keys():
        parser.error(f"unknown Kani roots: {', '.join(sorted(unknown))}")
    found = False
    for root in args.roots or CASES:
        cases = [case for case in CASES[root] if args.harness is None or case[0] in args.harness]
        if cases:
            check(root, cases, controls=not args.positive_only)
            found = True
    if not found:
        parser.error("no matching harness")


if __name__ == "__main__":
    main()
