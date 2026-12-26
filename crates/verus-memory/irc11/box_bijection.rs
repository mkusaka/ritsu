// No FIFO duplicate can refer to a single destructor input twice,
// even when payloads are equal or have identical ZST addresses.
include!("box_final.rs");
include!("../proofs/support/terminal_slots.rs");
