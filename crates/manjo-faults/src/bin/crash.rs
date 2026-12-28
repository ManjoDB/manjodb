//! The `crash` program. See the library.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use manjo_faults::Candidate;
use manjo_faults::kill::{Settings, run};
use manjo_faults::workload::{Mode, Work, child};
use manjo_faults::{disk, flip, power};

const USAGE: &str = "usage: crash <redb|lmdb> [--kills n] [--jobs n] [--seed n] \
                     [--mode honest|early|split|unflushed] [--work plain|graph] \
                     [--lazyfs program] [--folder empty-folder]\n       \
                     crash power [--cuts n] [--jobs n] [--seed n]\n       \
                     crash disk <redb|lmdb> [--jobs n] [--seed n] [--folder empty-folder]\n       \
                     crash flip <redb|lmdb> [--flips n] [--jobs n] [--seed n] [--killed yes] \
                     [--verify yes] [--folder empty-folder]";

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
    if let ["attempt", candidate, folder, seed, until, end] = words[..] {
        let seed = seed.parse().map_err(|_| USAGE)?;
        let until = until.parse().map_err(|_| USAGE)?;
        let folder = Path::new(folder);
        return disk::child(candidate.parse()?, folder, seed, until, end == "die").map(|()| true);
    }
    if let ["flipped", candidate, folder, seed, what] = words[..] {
        let seed = seed.parse().map_err(|_| USAGE)?;
        return flip::child(candidate.parse()?, Path::new(folder), seed, what).map(|()| true);
    }
    if let ["flip", candidate, options @ ..] = &words[..] {
        return flip_bits(candidate.parse()?, options);
    }
    if let ["disk", candidate, options @ ..] = &words[..] {
        return fail_disk(candidate.parse()?, options);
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

fn fail_disk(candidate: Candidate, options: &[&str]) -> Result<bool, String> {
    let mut settings = disk::Settings {
        program: std::env::current_exe().map_err(|error| error.to_string())?,
        candidate,
        jobs: 4,
        every: 1,
        seed: 1,
        folder: PathBuf::from(format!("target/crash/disk-{candidate}")),
    };
    for option in options.chunks(2) {
        let [name, value] = option else {
            return Err(USAGE.to_owned());
        };
        let number = || value.parse::<u32>().map_err(|_| USAGE);
        match *name {
            "--jobs" => settings.jobs = number()?.max(1) as usize,
            "--seed" => settings.seed = number()?.into(),
            "--folder" => settings.folder = value.into(),
            _ => return Err(USAGE.to_owned()),
        }
    }
    let began = Instant::now();
    let report = disk::run(&settings)?;
    println!("{candidate}: {report}\n{} s", began.elapsed().as_secs());
    Ok(report.failures.is_empty())
}

fn flip_bits(candidate: Candidate, options: &[&str]) -> Result<bool, String> {
    let mut settings = flip::Settings {
        program: std::env::current_exe().map_err(|error| error.to_string())?,
        candidate,
        flips: 2000,
        jobs: 4,
        seed: 1,
        killed: false,
        verify: false,
        folder: PathBuf::from(format!("target/crash/flip-{candidate}")),
    };
    for option in options.chunks(2) {
        let [name, value] = option else {
            return Err(USAGE.to_owned());
        };
        let number = || value.parse::<u32>().map_err(|_| USAGE);
        match *name {
            "--flips" => settings.flips = number()?,
            "--jobs" => settings.jobs = number()?.max(1),
            "--seed" => settings.seed = number()?.into(),
            "--killed" => settings.killed = *value == "yes",
            "--verify" => settings.verify = *value == "yes",
            "--folder" => settings.folder = value.into(),
            _ => return Err(USAGE.to_owned()),
        }
    }
    let report = flip::run(&settings)?;
    println!(
        "{candidate}, killed: {}, verified: {}{report}",
        settings.killed, settings.verify
    );
    let _ = std::fs::remove_dir_all(&settings.folder);
    Ok(true)
}
