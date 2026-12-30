#![feature(proc_macro_hygiene, allocator_ext)]
// framing.rs, hpack.rs and h3_frame.rs are roots too. Checking them again here
// exceeded the solver limit on Linux in a lemma that passes in its own root.
// verify-module: length
// verify-module: policy
// verify-module: check
// verify-module: types
// verify-module: contract
// verify-module: join
#[path = "framing.rs"]
mod http;
use http::{checked as framing, collect, compact, packed, parse};
#[path = "../src/h3/fields/length.rs"]
mod length;
#[path = "hpack.rs"]
mod hpack;
use hpack::bounds::Field;
#[path = "specs/h3_fields.rs"]
mod policy;
#[path = "../src/h3/fields/check.rs"]
mod check;
#[path = "h3_frame.rs"]
mod frames;
pub use frames::*;
#[path = "../src/h3/qpack/types.rs"]
mod types;
use types::Error as PackError;
#[path = "specs/h3_join.rs"]
mod contract;
#[path = "../src/h3/fields/join.rs"]
mod join;
fn main() {}
