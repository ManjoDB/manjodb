//! The storage experiments (M3).
//!
//! ```text
//! manjo-lab load <dataset-folder> <redb|memory> [--compare] [--keep folder]
//! manjo-lab shapes redb <new-folder> [--nodes n] [--highest n]
//! manjo-lab measure redb <folder> [--rounds n] [--seed n] [--out file.json]
//! manjo-lab compare <file.json> <file.json>
//! manjo-lab layouts redb [--nodes n] [--highest n] [--only name]
//! manjo-lab overhead redb [--commits n]
//! manjo-lab day redb [--writes n]
//! manjo-lab steady redb <folder> [--seconds n] [--rate n] [--reader yes]
//! manjo-lab entries redb [--objects n] [--text n]
//! manjo-lab steps redb [--objects n]
//! manjo-lab reopen <folder>
//! manjo-lab mql <folder> [--rounds n] [--seed n] [--out file.json] [--plan file] [--cold yes]
//! manjo-lab repair <folder> [--quick yes] [--commits n]
//! ```
//!
//! `load` fills a store from a dataset and checks it. `--compare` also loads the
//! data into the reference evaluator, and compares every node, edge, and list of
//! neighbors with it. It takes much more memory. `shapes` makes the graph for
//! gates S6 and S7. `measure` times a store that either of them kept. It adds a
//! few thousand nodes to it. `compare` sets two results side by side.
//! `layouts` compares ways to store the ends of edges. `overhead` and `day` are for
//! gate S11: what receipts and the log add to a commit, and to the disk in a day.
//! `steady` is for gates S9 and S12, on a store that `shapes` made. `entries`
//! shows what one transaction costs that changes many objects, and `steps` what
//! each kind of migration step does. `reopen` times opening a store that was not
//! closed. `mql` measures gates S2 to S5 and S8 as a program sees them, with documents
//! and path requests, on a database with the D1 data. `repair` times small writes with
//! and without quick repair, and opening after each.
//!
//! Run it with `cargo run --release -p manjo-lab --`.

mod entries;
mod layouts;
mod load;
mod measure;
mod mql;
mod place;
mod reopen;
mod repair;
mod shapes;
mod steady;

use std::path::Path;
use std::process::ExitCode;

use place::Result;

const USAGE: &str =
    "usage: manjo-lab load <dataset-folder> <redb|memory> [--compare] [--keep folder]
       manjo-lab shapes redb <new-folder> [--nodes n] [--highest n]
       manjo-lab measure redb <folder> [--rounds n] [--seed n] [--out file.json]
       manjo-lab compare <file.json> <file.json>
       manjo-lab layouts redb [--nodes n] [--highest n] [--only name]
       manjo-lab overhead redb [--commits n]
       manjo-lab day redb [--writes n]
       manjo-lab steady redb <folder> [--seconds n] [--rate n] [--reader yes]
       manjo-lab entries redb [--objects n] [--text n]
       manjo-lab steps redb [--objects n]
       manjo-lab reopen <folder>
       manjo-lab mql <folder> [--rounds n] [--seed n] [--out file.json] [--plan file] [--cold yes]
       manjo-lab repair <folder> [--quick yes] [--commits n]";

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
        ["entries", store, options @ ..] => {
            let [objects, text] = values(options, ["--objects", "--text"])?;
            let objects = objects.unwrap_or("10000").parse()?;
            entries::run(store.parse()?, objects, text.unwrap_or("100").parse()?)
        }
        ["steps", store, options @ ..] => {
            let [objects] = values(options, ["--objects"])?;
            entries::steps(store.parse()?, objects.unwrap_or("10000").parse()?)
        }
        ["mql", folder, options @ ..] => {
            let names = ["--rounds", "--seed", "--out", "--plan", "--cold"];
            let [rounds, seed, out, plan, cold] = values(options, names)?;
            let plan = plan.map(Path::new);
            let rounds = rounds.unwrap_or("5").parse::<usize>()?.max(1);
            let seed = seed.unwrap_or("1").parse()?;
            let folder = Path::new(folder);
            let (table, results) = match (cold, plan) {
                (Some(_), Some(plan)) => mql::cold(folder, plan)?,
                (Some(_), None) => return Err("`--cold` needs the `--plan` of another run".into()),
                (None, plan) => mql::run(folder, rounds, seed, plan)?,
            };
            if let Some(out) = out {
                std::fs::write(out, serde_json::to_string_pretty(&results)? + "\n")?;
            }
            Ok(table)
        }
        ["repair", folder, options @ ..] => {
            let names = ["--quick", "--commits", "--leave"];
            let [quick, commits, leave] = values(options, names)?;
            let quick = quick == Some("yes");
            match leave {
                Some(_) => repair::leave(Path::new(folder), quick),
                None => {
                    let commits = commits.unwrap_or("2000").parse()?;
                    repair::run(Path::new(folder), quick, commits)
                }
            }
        }
        ["reopen", folder] => reopen::run(Path::new(folder)),
        ["reopen", folder, "--leave", "yes"] => reopen::leave(Path::new(folder)),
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
