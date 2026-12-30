//! The `manjo` binary.

mod cli;
mod data;
mod paths;

use std::io::Write as _;
use std::process::ExitCode;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match cli::run(&arguments) {
        Ok(output) => match std::io::stdout().write_all(output.as_bytes()) {
            Ok(()) => ExitCode::SUCCESS,
            // A closed pipe, as with `| head`, is not worth a message.
            Err(_) => ExitCode::FAILURE,
        },
        Err(cli::Failure::Failed(message)) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
        Err(cli::Failure::Usage(message)) => {
            eprintln!("manjo: {message}\n\n{}", cli::USAGE);
            ExitCode::from(2)
        }
    }
}
