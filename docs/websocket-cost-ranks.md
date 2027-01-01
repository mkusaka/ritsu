# WebSocket function ranks

Exclusive instructions/message, late slope, from the
[server-only matrix](websocket-cost.md#server-only-attribution). Each column
ranks independently. `*` means a function's early and late slopes differ by
more than 5%. Raw libc copy/fill/allocator costs are shown without assuming
which call site produced them. The widest cells include more socket reads;
short-frame readiness and timer-registration noise is not a codec operation.

## Ritsu

`Decode`, `Flush`, `Step` are `Decoder::decode`, the `WebSocket::flush` poll
and the `Whole::step` poll. `MaskCopy` is `Vec::extend_trusted` specialized
for `mask::append_blocks`; `AppendMask` is `mask::extend_masked`, `Mask` is
`mask::apply_mask`, `UTF8` is `core::str::converts::from_utf8`, and `Plan` is
`KeepAlive::plan`. `Write` and `Read` are the `Unconstrained` polls for
`TcpStream::write` and `Input::read<TcpStream>` respectively; `Append` is the
`ritsu::io::transfer::append_some` poll and `TimerDrop` is `Timer::drop`.

| Cell | WebSocket / UTF-8 (first three) | I/O (first two) | libc memory (first three) |
| --- | --- | --- | --- |
| 4/binary/1 | Decode 510; Flush 271; Step 254 | Write 126; TimerDrop 56 | free 102; malloc 55; memcpy 33 |
| 4/binary/4 | Decode 1,782; Flush 271; AppendMask 269 | Write 126; TimerDrop 56 | free 103; memcpy 100; malloc 55 |
| 4/text/1 | Decode 526; Flush 271; Step 254 | Write 126; TimerDrop 56 | free 102; malloc 55; memcpy 33 |
| 4/text/4 | Decode 1,840; Flush 271; Step 254 | Write 126; TimerDrop 56 | free 104; memcpy 100; malloc 56 |
| 64/binary/1 | Decode 511; Flush 271; Step 254 | Write 126; TimerDrop 56 | free 103; malloc 55; memcpy 23 |
| 64/binary/4 | Decode 1,783; MaskCopy 280; Flush 271 | Write 126; TimerDrop 56 | realloc 260; _int_malloc 173; _int_realloc 124 |
| 64/text/1 | Decode 527; Flush 271; Step 254 | Write 126; TimerDrop 56 | free 104; malloc 55; memcpy 37 |
| 64/text/4 | Decode 1,841; UTF8 389; Flush 271 | Write 126; TimerDrop 56 | realloc 260; _int_malloc 173; _int_realloc 124 |
| 4096/binary/1 | MaskCopy 1,616; Decode 700; Flush 270 | Write 126; TimerDrop 60 | memcpy 1,156; _int_malloc 315; memset 292* |
| 4096/binary/4 | Decode 2,452; MaskCopy 1,807; Flush 271 | Write 126; TimerDrop 60 | memcpy 1,301*; _int_malloc 544*; memset 296* |
| 4096/text/1 | UTF8 2,078; Mask 1,577; Decode 720 | Write 126; TimerDrop 60 | memcpy 1,666; _int_malloc 316; memset 264* |
| 4096/text/4 | Decode 2,514; UTF8 2,160; Mask 1,698 | Write 126; TimerDrop 60 | memcpy 1,693*; memset 284*; realloc 254 |
| 65536/binary/1 | MaskCopy 24,887; Decode 1,467; Plan 457 | Append 540*; Read 270 | memcpy 24,641; memset 4,326; _int_malloc 579 |
| 65536/binary/4 | MaskCopy 25,073; Decode 2,940; AppendMask 688 | Append 559; Read 269 | memcpy 24,971; memset 4,460; _int_malloc 631 |
| 65536/text/1 | UTF8 32,971; Mask 24,892; Decode 1,539 | Append 562; Read 270 | memcpy 33,382; memset 4,481; _int_malloc 638* |
| 65536/text/4 | UTF8 33,100; Mask 25,143; Decode 3,054 | Append 574; Read 277 | memcpy 33,516*; memset 4,566; _int_malloc 562* |

## Tokio + Tungstenite

`Frame`, `Head` and `Read` are `FrameCodec::read_frame`,
`FrameHeader::parse_internal`, and `WebSocketContext::read`. `Register`,
`Write` and `Ready` are `Registration::poll_ready`, `TcpStream::poll_write_priv`
and `ScheduledIo::poll_readiness` on Tokio.

| Cell | WebSocket / UTF-8 (first three) | I/O (first two) | libc memory (first three) |
| --- | --- | --- | --- |
| 4/binary/1 | Frame 142; Head 131; Read 123 | Register 58; Write 51 | memcpy 52; free 1*; _int_free_chunk <1* |
| 4/binary/4 | Head 524; Frame 522; Read 369 | Register 58; Write 51 | memcpy 240; free 191; malloc 110 |
| 4/text/1 | Frame 142; Read 132; Head 131 | Register 58; Write 51 | memcpy 52; _int_malloc 2*; _int_free_chunk <1* |
| 4/text/4 | Head 524; Frame 522; Read 369 | Register 58; Write 51 | memcpy 240; free 190; malloc 110 |
| 64/binary/1 | Frame 179; Head 131; Read 123 | Register 58; Write 51 | memcpy 50; _int_malloc 1*; free 1* |
| 64/binary/4 | Frame 640; Head 524; Read 369 | Register 58; Write 51 | realloc 294*; memcpy 203*; free 84* |
| 64/text/1 | Frame 179; Read 132; Head 131 | Register 58; Write 51 | memcpy 50; free <1*; _int_malloc <1* |
| 64/text/4 | Frame 640; Head 524; UTF8 389 | Register 58; Write 51 | realloc 260*; memcpy 214; _int_malloc 173* |
| 4096/binary/1 | Frame 1,035; Head 153; Read 124 | Register 64; Write 51 | memcpy 1,166*; memset 290*; free 1* |
| 4096/binary/4 | Frame 1,436; Head 609; Read 370 | Register 62; Write 51 | memcpy 1,526; memset 509; realloc 260* |
| 4096/text/1 | UTF8 2,072; Frame 1,035; Head 153 | Register 64; Write 51 | memcpy 1,160*; memset 295*; _int_free_maybe_consolidate <1* |
| 4096/text/4 | UTF8 2,144; Frame 1,436; Head 609 | Register 62; Write 51 | memcpy 1,531*; memset 540; realloc 260* |
| 65536/binary/1 | Frame 14,554; Head 178; Read 141 | Register 114; Ready 71 | memcpy 16,450; memset 8,211 |
| 65536/binary/4 | Frame 14,925; Head 631; Read 387 | Register 114; Ready 71 | memcpy 24,834; memset 8,209; _int_malloc 272 |
| 65536/text/1 | UTF8 32,832; Frame 14,553; Head 178 | Register 113; Ready 70 | memcpy 16,450; memset 8,090 |
| 65536/text/4 | UTF8 32,864; Frame 14,925; Head 631 | Register 114; Ready 71 | memcpy 24,834; memset 8,209; _int_malloc 272 |
