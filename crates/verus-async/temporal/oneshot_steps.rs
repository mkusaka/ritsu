// A path attribute inside an inline module starts at a directory named after
// that module. In an included file it starts beside the file, so clients
// include this one.
#[path = "../../ritsu/src/channel/oneshot_steps.rs"]
mod steps;
use steps::{complete,poll_once,retire};
