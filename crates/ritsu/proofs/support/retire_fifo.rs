// Included inside a module. A path attribute there would start at a directory
// named after the module, but in an included file it starts beside the file.
#[path = "../../src/retire_fifo.rs"]
mod retire_fifo;
pub(crate) use retire_fifo::close_fifo;
