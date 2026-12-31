//! The `crash` program. See the library.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use manjo_faults::kill::{Settings, run};
use manjo_faults::workload::{Mode, Work, child};
use manjo_faults::{compare, copies, disk, flip, full, power};

const USAGE: &str = "usage: crash kill [--kills n] [--jobs n] [--seed n] \
                     [--mode honest|early|split|unflushed] \
                     [--work plain|graph|migrations|mql|pruning] \
                     [--lazyfs program] [--folder empty-folder]\n       \
                     crash power [--work plain|graph|migrations|mql|pruning] [--cuts n] [--jobs n] [--seed n]\n       \
                     crash disk [--jobs n] [--seed n] [--folder empty-folder]\n       \
                     crash flip [--flips n] [--jobs n] [--seed n] [--killed yes] \
                     [--verify yes] [--folder empty-folder]\n       \
                     crash full --folder folder-on-a-small-disk [--rounds n] [--seed n]\n       \
                     crash copies --what backup|restore|import [--kills n] [--jobs n] [--seed n] \
                     [--lazyfs program] [--folder empty-folder]\n       \
                     crash full-copies folder-on-a-small-disk\n       \
                     crash compare [--histories n] [--seconds n] [--steps n] [--jobs n] \
                     [--seed n] [--folder folder-for-a-failure]\n       \
                     crash replay history.json";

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
    if let ["copy", what, from, to] = words[..] {
        return copies::child(what.parse()?, Path::new(from), Path::new(to)).map(|()| true);
    }
    if let ["full-copies", folder] = words[..] {
        copies::fill(Path::new(folder), 20)?;
        println!("20 copies had no room, and nothing was left of them");
        return Ok(true);
    }
    if let ["copies", options @ ..] = &words[..] {
        return interrupt_copies(options);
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
    if let ["compare", options @ ..] = &words[..] {
        return compare_histories(options);
    }
    if let ["replay", file] = words[..] {
        return replay(Path::new(file));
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

fn interrupt_copies(options: &[&str]) -> Result<bool, String> {
    let mut settings = copies::Settings {
        program: std::env::current_exe().map_err(|error| error.to_string())?,
        what: copies::What::Backup,
        kills: 300,
        jobs: 4,
        seed: 1,
        lazyfs: None,
        folder: PathBuf::from("target/crash/copies"),
    };
    for option in options.chunks(2) {
        let [name, value] = option else {
            return Err(USAGE.to_owned());
        };
        let number = || value.parse::<u32>().map_err(|_| USAGE);
        match *name {
            "--what" => settings.what = value.parse()?,
            "--kills" => settings.kills = number()?,
            "--jobs" => settings.jobs = number()?.max(1),
            "--seed" => settings.seed = number()?.into(),
            "--lazyfs" => settings.lazyfs = Some(value.into()),
            "--folder" => settings.folder = value.into(),
            _ => return Err(USAGE.to_owned()),
        }
    }
    if settings.folder.exists() {
        let folder = settings.folder.display();
        return Err(format!(
            "{folder} is there; it may hold evidence of a failure"
        ));
    }
    let began = Instant::now();
    let report = copies::run(&settings)?;
    let seconds = began.elapsed().as_secs();
    println!(
        "{} interrupted, {seconds} s; what was there:{report}",
        settings.what
    );
    let _ = std::fs::remove_dir_all(&settings.folder);
    Ok(true)
}

fn compare_histories(options: &[&str]) -> Result<bool, String> {
    let mut settings = compare::Settings {
        seed: 1,
        histories: None,
        time: Duration::from_secs(60),
        steps: 60,
        jobs: 4,
    };
    let mut folder = PathBuf::from("target/crash/compare");
    for option in options.chunks(2) {
        let [name, value] = option else {
            return Err(USAGE.to_owned());
        };
        let number = || value.parse::<u64>().map_err(|_| USAGE);
        match *name {
            "--histories" => settings.histories = Some(number()?),
            "--seconds" => settings.time = Duration::from_secs(number()?),
            "--steps" => settings.steps = number()?.max(1) as usize,
            "--jobs" => settings.jobs = number()?.clamp(1, 64) as u32,
            "--seed" => settings.seed = number()?,
            "--folder" => folder = value.into(),
            _ => return Err(USAGE.to_owned()),
        }
    }
    // A panic is a finding here, and is shown with the history.
    std::panic::set_hook(Box::new(|_| {}));
    let report = compare::run(settings);
    let steps: u64 = report.tally.values().sum();
    println!(
        "{} histories from seed {}, {steps} steps",
        report.histories, settings.seed
    );
    for (name, times) in &report.tally {
        println!("{times:8} {name}");
    }
    let Some((history, difference)) = report.failure else {
        return Ok(true);
    };
    println!("\n{difference}\n\nmaking it smaller");
    let (history, difference) =
        compare::shrink(&history, Duration::from_secs(120)).unwrap_or_else(|| {
            println!("it does not fail when it is run again");
            (history, difference)
        });
    compare::keep(&folder, &history, &difference).map_err(|error| error.to_string())?;
    println!(
        "{}\nkept in {}",
        compare::show(&history, &difference),
        folder.display()
    );
    Ok(false)
}

fn replay(file: &Path) -> Result<bool, String> {
    let history = std::fs::read_to_string(file).map_err(|error| error.to_string())?;
    let history = serde_json::from_str(&history).map_err(|error| error.to_string())?;
    match compare::replay(&history) {
        Ok(_) => println!("both sides agree"),
        Err(difference) => {
            println!("{}", compare::show(&history, &difference));
            return Ok(false);
        }
    }
    Ok(true)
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
