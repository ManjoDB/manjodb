//! The storage experiments (M3).
//!
//! ```text
//! manjo-lab load <dataset-folder> <redb|lmdb|memory> [--compare] [--keep folder]
//! manjo-lab shapes <redb|lmdb> <new-folder> [--nodes n] [--highest n]
//! manjo-lab measure <redb|lmdb> <folder> [--rounds n] [--seed n] [--out file.json]
//! manjo-lab compare <file.json> <file.json>
//! manjo-lab layouts <redb|lmdb> [--nodes n] [--highest n] [--only name]
//! manjo-lab overhead <redb|lmdb> [--commits n]
//! manjo-lab day <redb|lmdb> [--writes n]
//! manjo-lab steady <redb|lmdb> <folder> [--seconds n] [--rate n] [--reader yes]
//! ```
//!
//! `load` fills a store from a dataset and checks it. `--compare` also loads the
//! data into the reference evaluator, and compares every node, edge, and list of
//! neighbors with it. It takes much more memory. `shapes` makes the graph for
//! gates S6 and S7. `measure` times a store that either of them kept. It adds a
//! few thousand nodes to it. `compare` sets two results side by side.
//! `layouts` compares ways to store the ends of edges. `overhead` and `day` are for
//! gate S11: what receipts and the log add to a commit, and to the disk in a day.
//! `steady` is for gates S9 and S12, on a store that `shapes` made.
//!
//! Run it with `cargo run --release -p manjo-lab --`.

mod layouts;
mod load;
mod measure;
mod place;
mod shapes;
mod steady;

use std::path::Path;
use std::process::ExitCode;

use place::Result;

const USAGE: &str =
    "usage: manjo-lab load <dataset-folder> <redb|lmdb|memory> [--compare] [--keep folder]
       manjo-lab shapes <redb|lmdb> <new-folder> [--nodes n] [--highest n]
       manjo-lab measure <redb|lmdb> <folder> [--rounds n] [--seed n] [--out file.json]
       manjo-lab compare <file.json> <file.json>
       manjo-lab layouts <redb|lmdb> [--nodes n] [--highest n] [--only name]
       manjo-lab overhead <redb|lmdb> [--commits n]
       manjo-lab day <redb|lmdb> [--writes n]
       manjo-lab steady <redb|lmdb> <folder> [--seconds n] [--rate n] [--reader yes]";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match start(&words) {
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

fn start(words: &[&str]) -> Result<String> {
    match words {
        ["load", folder, store, options @ ..] => {
            let compare = options.contains(&"--compare");
            let options: Vec<&str> = options
                .iter()
                .copied()
                .filter(|o| *o != "--compare")
                .collect();
            let [keep] = values(&options, ["--keep"])?;
            load::run(
                Path::new(folder),
                store.parse()?,
                compare,
                keep.map(Path::new),
            )
        }
        ["shapes", store, folder, options @ ..] => {
            let [nodes, highest] = values(options, ["--nodes", "--highest"])?;
            let nodes = nodes.unwrap_or("100000").parse()?;
            let highest = highest.unwrap_or("100000").parse()?;
            shapes::run(store.parse()?, Path::new(folder), nodes, highest)
        }
        ["measure", store, folder, options @ ..] => {
            let [rounds, seed, out] = values(options, ["--rounds", "--seed", "--out"])?;
            let settings = measure::Settings {
                rounds: rounds.unwrap_or("5").parse::<usize>()?.max(1),
                seed: seed.unwrap_or("1").parse()?,
                fewer: 1,
            };
            let (table, results) = measure::run(store.parse()?, Path::new(folder), settings)?;
            if let Some(out) = out {
                std::fs::write(out, serde_json::to_string_pretty(&results)? + "\n")?;
            }
            Ok(table)
        }
        ["layouts", store, options @ ..] => {
            let [nodes, highest, only] = values(options, ["--nodes", "--highest", "--only"])?;
            let nodes = nodes.unwrap_or("50000").parse()?;
            let highest = highest.unwrap_or("100000").parse()?;
            layouts::run(store.parse()?, nodes, highest, only)
        }
        ["overhead", store, options @ ..] => {
            let [commits] = values(options, ["--commits"])?;
            steady::overhead(store.parse()?, commits.unwrap_or("3000").parse()?)
        }
        ["day", store, options @ ..] => {
            let [writes] = values(options, ["--writes"])?;
            steady::day(store.parse()?, writes.unwrap_or("8640000").parse()?)
        }
        ["steady", store, folder, options @ ..] => {
            let [seconds, rate, reader] = values(options, ["--seconds", "--rate", "--reader"])?;
            let pace = steady::Pace {
                seconds: seconds.unwrap_or("3600").parse()?,
                rate: rate.unwrap_or("100").parse()?,
                reader: reader == Some("yes"),
            };
            steady::run(store.parse()?, Path::new(folder), pace)
        }
        ["compare", first, second] => {
            let read = |file: &str| -> Result<serde_json::Value> {
                Ok(serde_json::from_str(&std::fs::read_to_string(file)?)?)
            };
            measure::compare(&read(first)?, &read(second)?)
        }
        _ => Err(USAGE.into()),
    }
}

/// The values of options, each of which may be left out.
fn values<'a, const N: usize>(words: &[&'a str], names: [&str; N]) -> Result<[Option<&'a str>; N]> {
    let mut found = [None; N];
    for option in words.chunks(2) {
        let place = names.iter().position(|name| *name == option[0]);
        match (place, option) {
            (Some(place), [_, value]) => found[place] = Some(*value),
            _ => return Err(USAGE.into()),
        }
    }
    Ok(found)
}
