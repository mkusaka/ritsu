# TLS transport obligations

The subject is the adapter, not the TLS protocol. A successful write accepts a
prefix; it does not promise delivery after an error or destruction of the stream.
The cancellation claim concerns one `write`, not a whole `write_all`.

| Property | Production path | Evidence today | If wrong, a peer could |
| --- | --- | --- | --- |
| Only authenticated end is clean for nonempty reads | `Session::feed`, `take`, `poll_read`, `read_plaintext` | Tested; rustls EOF assumed | Truncate a message without detection |
| No application writes during handshake or in clear | `handshake`, `poll_parts`, `poll_records`, `perform` | Tested; record protection assumed | Obtain confidential bytes |
| Ciphertext consumed once, in order, within 18 KiB | `Receiver::{fill,poll_fill,input,consume}` | Tested | Desynchronize records or cause panic |
| Plaintext returned once across short reads and cancellation | `take`, `poll_more`, `poll_read`, `read_plaintext` | Tested | Repeat or suppress application data |
| Pending write accepts nothing; accepted records resume in order across halves, one batch at a time | `poll_parts`, `poll_records`, `Sender::{start,poll_idle}`, `perform` | Tested | Duplicate a request or exhaust memory |
| One shutdown alert after earlier data | `poll_shutdown`, `poll_close`, `writable` | Tested; rustls FIFO assumed | Discard the tail of a response |
| Terminal failures persist for both halves | `Session::failure`, `Sender::check`, `poll_input` | Tested in part | Continue a failed exchange |
| No lost notification on handoff | `Wakers`, `poll_idle`, `Turn`, `Loan`, `next_read` | Tested | Stall both directions |
