// Loop invariants in src/ are attributes on statements, which need this feature.
// It must stand at the start of the root, so clients include the support file.
#![feature(proc_macro_hygiene)]
include!("support/drain_batch.rs");
