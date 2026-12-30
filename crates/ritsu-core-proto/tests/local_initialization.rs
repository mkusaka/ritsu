//! These tests invoke themselves with unqualified names and --exact.
#![cfg(not(miri))]
mod shim;
use shim as ritsu;
include!("../../ritsu/tests/initialization.rs");
