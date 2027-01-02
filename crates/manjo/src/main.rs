//! The `manjo` binary.

mod care;
mod cli;
mod data;
mod failure;
mod output;
mod paths;
mod serve;

use std::io::Write as _;
use std::process::ExitCode;

use failure::{Failure, INTERNAL, USAGE};

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    // A panic has said what happened by then.
    let ended = std::panic::catch_unwind(|| cli::run(&arguments));
    match ended {
        Err(_) => ExitCode::from(INTERNAL),
        Ok(Ok(output)) => match std::io::stdout().write_all(output.as_bytes()) {
            Ok(()) => ExitCode::SUCCESS,
            // A closed pipe, as with `| head`, is not worth a message.
            Err(_) => ExitCode::from(USAGE),
        },
        Ok(Err(Failure::Failed(fault))) => {
            let as_json = arguments
                .windows(2)
                .any(|pair| pair == ["--format", "json"]);
            match fault.body.filter(|_| as_json) {
                Some(body) => eprintln!("{body:#}"),
                None => eprintln!("{}", fault.message),
            }
            ExitCode::from(fault.exit)
        }
        Ok(Err(Failure::Usage(message))) => {
            eprintln!("manjo: {message}\n\n{}", cli::USAGE);
            ExitCode::from(USAGE)
        }
    }
}
