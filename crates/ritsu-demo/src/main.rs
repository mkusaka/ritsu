//! See docs/demo.md and `ritsu-demo --help`.
use ritsu_demo::{
    config::{Config, USAGE},
    server::{run, Outcome},
};
use std::process::ExitCode;

fn main() -> ExitCode {
    let config = match Config::parse(std::env::args().skip(1)) {
        Ok(Some(config)) => config,
        Ok(None) => {
            print!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprintln!("{error}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(config) {
        Ok(Outcome::Clean) => ExitCode::SUCCESS,
        Ok(Outcome::Forced) => ExitCode::from(3),
        Err(error) => {
            eprintln!("ritsu-demo: {error}");
            ExitCode::FAILURE
        }
    }
}
