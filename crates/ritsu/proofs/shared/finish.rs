// Resolve the shared path from this file even inside a nested client.
#[path = "../../src/primitives/finish_steps.rs"]
mod finish_steps;
use finish_steps::finish_one;
