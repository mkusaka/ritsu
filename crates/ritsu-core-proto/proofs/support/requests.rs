use std::task::Waker;
use vstd::prelude::*;

// Normal execution of the catch_unwind block only.
macro_rules! contain { ($body:item) => { $body }; }
#[path = "../../../ritsu/src/core/task/requests.rs"]
pub mod requests;

verus! {
#[verifier::external_type_specification]
#[verifier::external_body]
pub struct ExWaker(Waker);

pub tracked struct Log { pub calls: Seq<Waker> }
}
