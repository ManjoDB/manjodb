//! The storage experiments (M3). So far it loads a dataset into a store and
//! checks the result.
//!
//! ```text
//! cargo run --release -p manjo-lab -- load <dataset-folder> <redb|lmdb|memory> [--compare]
//! ```
//!
//! `--compare` also loads the data into the reference evaluator, and compares
//! every node, edge, and list of neighbors with it. It takes much more memory.

mod load;

use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    let outcome = match words[..] {
        ["load", folder, store] => load::run(Path::new(folder), store, false),
        ["load", folder, store, "--compare"] => load::run(Path::new(folder), store, true),
        _ => Err("usage: manjo-lab load <dataset-folder> <redb|lmdb|memory> [--compare]".into()),
    };
    match outcome {
        Ok(report) => {
            println!("{report}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
