//! The `crash` program. See the library.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use manjo_faults::kill::{Settings, run};
use manjo_faults::power;
use manjo_faults::workload::{Mode, Work, child};

const USAGE: &str = "usage: crash <redb|lmdb> [--kills n] [--jobs n] [--seed n] \
                     [--mode honest|early|split|unflushed] [--work plain|graph] \
                     [--lazyfs program] [--folder empty-folder]\n       \
                     crash power [--cuts n] [--jobs n] [--seed n]";

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match start(&arguments) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::from(2)
        }
    }
}

fn start(arguments: &[String]) -> Result<bool, String> {
    let words: Vec<&str> = arguments.iter().map(String::as_str).collect();
    if let ["child", candidate, folder, seed, mode, work] = words[..] {
        let seed = seed.parse().map_err(|_| USAGE)?;
        let folder = Path::new(folder);
        let ended = child(
            candidate.parse()?,
            folder,
            seed,
            mode.parse()?,
            work.parse()?,
        );
        return ended.map(|()| true);
    }
    let (candidate, options) = words.split_first().ok_or(USAGE)?;
    if *candidate == "power" {
        return cut_power(options);
    }
    let mut settings = Settings {
        program: std::env::current_exe().map_err(|error| error.to_string())?,
        candidate: candidate.parse()?,
        mode: Mode::Honest,
        work: Work::Plain,
        lazyfs: None,
        kills: 500,
        jobs: 4,
        seed: 1,
        folder: PathBuf::from("target/crash").join(candidate),
    };
    for option in options.chunks(2) {
        let [name, value] = option else {
            return Err(USAGE.to_owned());
        };
        let number = || value.parse::<u32>().map_err(|_| USAGE);
        match *name {
            "--kills" => settings.kills = number()?,
            "--jobs" => settings.jobs = number()?.max(1),
            "--seed" => settings.seed = number()?.into(),
            "--mode" => settings.mode = value.parse()?,
            "--work" => settings.work = value.parse()?,
            "--lazyfs" => settings.lazyfs = Some(value.into()),
            "--folder" => settings.folder = value.into(),
            _ => return Err(USAGE.to_owned()),
        }
    }
    let used =
        std::fs::read_dir(&settings.folder).is_ok_and(|mut entries| entries.next().is_some());
    if used {
        let folder = settings.folder.display();
        return Err(format!(
            "{folder} is not empty; it may hold the evidence of a failure"
        ));
    }
    let began = Instant::now();
    let report = run(&settings)?;
    let seconds = began.elapsed().as_secs();
    println!(
        "{} {} {}{}: {report}, {seconds} s",
        settings.candidate,
        settings.mode,
        settings.work,
        settings.lazyfs.as_ref().map_or("", |_| " on LazyFS")
    );
    if report.failures.is_empty() {
        let _ = std::fs::remove_dir_all(&settings.folder);
    }
    Ok(report.failures.is_empty())
}

fn cut_power(options: &[&str]) -> Result<bool, String> {
    let mut settings = power::Settings {
        mode: Mode::Honest,
        flushes: power::Flushes::Kept,
        cuts: 1000,
        jobs: 4,
        seed: 1,
    };
    for option in options.chunks(2) {
        let [name, value] = option else {
            return Err(USAGE.to_owned());
        };
        let number = value.parse::<u32>().map_err(|_| USAGE)?;
        match *name {
            "--cuts" => settings.cuts = number,
            "--jobs" => settings.jobs = number.max(1),
            "--seed" => settings.seed = number.into(),
            _ => return Err(USAGE.to_owned()),
        }
    }
    let began = Instant::now();
    let report = power::run(&settings);
    println!("redb: {report}, {} s", began.elapsed().as_secs());
    Ok(report.failures.is_empty())
}
