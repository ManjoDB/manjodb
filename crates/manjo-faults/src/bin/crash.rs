//! The `crash` program. See the library.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use manjo_faults::kill::{Settings, run};
use manjo_faults::workload::{Mode, Work, child};
use manjo_faults::{disk, flip, full, power};

const USAGE: &str = "usage: crash kill [--kills n] [--jobs n] [--seed n] \
                     [--mode honest|early|split|unflushed] \
                     [--work plain|graph|migrations|mql] \
                     [--lazyfs program] [--folder empty-folder]\n       \
                     crash power [--work plain|graph|migrations|mql] [--cuts n] [--jobs n] [--seed n]\n       \
                     crash disk [--jobs n] [--seed n] [--folder empty-folder]\n       \
                     crash flip [--flips n] [--jobs n] [--seed n] [--killed yes] \
                     [--verify yes] [--folder empty-folder]\n       \
                     crash full --folder folder-on-a-small-disk [--rounds n] [--seed n]";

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
    if let ["child", folder, seed, mode, work, from] = words[..] {
        let seed = seed.parse().map_err(|_| USAGE)?;
        let from = from.parse().map_err(|_| USAGE)?;
        let folder = Path::new(folder);
        let ended = child(folder, seed, mode.parse()?, work.parse()?, from);
        return ended.map(|()| true);
    }
    if let ["attempt", folder, seed, until, end] = words[..] {
        let seed = seed.parse().map_err(|_| USAGE)?;
        let until = until.parse().map_err(|_| USAGE)?;
        let folder = Path::new(folder);
        return disk::child(folder, seed, until, end == "die").map(|()| true);
    }
    if let ["flipped", folder, seed, what] = words[..] {
        let seed = seed.parse().map_err(|_| USAGE)?;
        return flip::child(Path::new(folder), seed, what).map(|()| true);
    }
    if let ["flip", options @ ..] = &words[..] {
        return flip_bits(options);
    }
    if let ["disk", options @ ..] = &words[..] {
        return fail_disk(options);
    }
    if let ["full", options @ ..] = &words[..] {
        return fill_disk(options);
    }
    if let ["power", options @ ..] = &words[..] {
        return cut_power(options);
    }
    let ["kill", options @ ..] = &words[..] else {
        return Err(USAGE.to_owned());
    };
    let mut settings = Settings {
        program: std::env::current_exe().map_err(|error| error.to_string())?,
        mode: Mode::Honest,
        work: Work::Plain,
        lazyfs: None,
        kills: 500,
        jobs: 4,
        seed: 1,
        folder: PathBuf::from("target/crash/kill"),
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
        "{} {}{}: {report}, {seconds} s",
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
        work: Work::Plain,
        flushes: power::Flushes::Kept,
        cuts: 1000,
        jobs: 4,
        seed: 1,
    };
    for option in options.chunks(2) {
        let [name, value] = option else {
            return Err(USAGE.to_owned());
        };
        let number = || value.parse::<u32>().map_err(|_| USAGE);
        match *name {
            "--work" => settings.work = value.parse()?,
            "--cuts" => settings.cuts = number()?,
            "--jobs" => settings.jobs = number()?.max(1),
            "--seed" => settings.seed = number()?.into(),
            _ => return Err(USAGE.to_owned()),
        }
    }
    let began = Instant::now();
    let report = power::run(&settings);
    println!("redb: {report}, {} s", began.elapsed().as_secs());
    Ok(report.failures.is_empty())
}

fn fail_disk(options: &[&str]) -> Result<bool, String> {
    let mut settings = disk::Settings {
        program: std::env::current_exe().map_err(|error| error.to_string())?,
        jobs: 4,
        every: 1,
        seed: 1,
        folder: PathBuf::from("target/crash/disk"),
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
    println!("{report}\n{} s", began.elapsed().as_secs());
    Ok(report.failures.is_empty())
}

fn fill_disk(options: &[&str]) -> Result<bool, String> {
    let mut settings = full::Settings {
        rounds: 10,
        seed: 1,
        folder: PathBuf::new(),
    };
    for option in options.chunks(2) {
        let [name, value] = option else {
            return Err(USAGE.to_owned());
        };
        let number = || value.parse().map_err(|_| USAGE);
        match *name {
            "--rounds" => settings.rounds = number()?,
            "--seed" => settings.seed = number()?,
            "--folder" => settings.folder = value.into(),
            _ => return Err(USAGE.to_owned()),
        }
    }
    // It fills the disk, so nobody should start it by chance.
    if settings.folder.as_os_str().is_empty() {
        return Err(USAGE.to_owned());
    }
    println!("{}", full::run(&settings)?);
    Ok(true)
}

fn flip_bits(options: &[&str]) -> Result<bool, String> {
    let mut settings = flip::Settings {
        program: std::env::current_exe().map_err(|error| error.to_string())?,
        flips: 2000,
        jobs: 4,
        seed: 1,
        killed: false,
        verify: false,
        folder: PathBuf::from("target/crash/flip"),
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
        "killed: {}, verified: {}{report}",
        settings.killed, settings.verify
    );
    let _ = std::fs::remove_dir_all(&settings.folder);
    Ok(true)
}
