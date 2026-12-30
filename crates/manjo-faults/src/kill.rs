//! Kills child processes at random moments, and checks the store after each.

use std::fmt;
use std::io::{BufRead, BufReader, Read as _};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use crate::Dice;
use crate::lazyfs::Disk;
use crate::workload::{Mode, State, Work, check};

/// The most kills before a job starts over with an empty store. Many stores live
/// for only a few, so that making a new one is interrupted often enough.
const KILLS_PER_STORE: u64 = 25;

/// A run of kills.
#[derive(Clone, Debug)]
pub struct Settings {
    /// The `crash` program, which is run again as each child.
    pub program: PathBuf,
    /// How the children write.
    pub mode: Mode,
    /// What they write.
    pub work: Work,
    /// The LazyFS program, to cut the power of a disk instead of killing only the
    /// child. It works on Linux.
    pub lazyfs: Option<PathBuf>,
    /// How many kills.
    pub kills: u32,
    /// How many children at once, each with a store of its own.
    pub jobs: u32,
    /// Decides what is written and roughly when each kill comes. The exact
    /// moment depends on the machine, so a failure keeps its store.
    pub seed: u64,
    /// Where the stores go.
    pub folder: PathBuf,
}

/// A store that was not as it should be after a kill.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// What was wrong.
    pub problem: String,
    /// The seed of the commits in this store.
    pub seed: u64,
    /// A copy of the store as the kill left it, before anything opened it.
    pub evidence: PathBuf,
}

/// What a run found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// How many children were killed and checked.
    pub kills: u32,
    /// How many commits those children made.
    pub commits: u64,
    /// Kills that came before the store had opened.
    pub while_opening: u32,
    /// Kills after a commit was saved and before it was reported.
    pub unreported: u32,
    /// What went wrong. The run stops at the first, but jobs running beside it
    /// may add their own.
    pub failures: Vec<Failure>,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} kills, {} commits, {} kills while opening, {} just after a commit, {} failures",
            self.kills,
            self.commits,
            self.while_opening,
            self.unreported,
            self.failures.len()
        )?;
        for failure in &self.failures {
            write!(
                f,
                "\n{} (seed {}, kept in {})",
                failure.problem,
                failure.seed,
                failure.evidence.display()
            )?;
        }
        Ok(())
    }
}

/// The folder of one store of one job.
pub fn store_path(folder: &Path, job: u32, store: u32) -> PathBuf {
    folder.join(format!("job-{job}-store-{store}"))
}

/// Runs until there have been enough kills, or a failure.
///
/// # Errors
///
/// When the harness itself cannot work, such as when no child can be started.
pub fn run(settings: &Settings) -> Result<Report, String> {
    let report = Mutex::new(Report::default());
    let started = AtomicU32::new(0);
    let stop = AtomicBool::new(false);
    let broken = Mutex::new(None);
    std::thread::scope(|scope| {
        for job in 0..settings.jobs {
            let (report, started, stop, broken) = (&report, &started, &stop, &broken);
            scope.spawn(move || {
                let more = || {
                    !stop.load(Ordering::SeqCst)
                        && started.fetch_add(1, Ordering::SeqCst) < settings.kills
                };
                if let Err(error) = work(settings, job, more, report, stop) {
                    stop.store(true, Ordering::SeqCst);
                    *broken.lock().unwrap() = Some(error);
                }
            });
        }
    });
    match broken.into_inner().unwrap() {
        Some(error) => Err(error),
        None => Ok(report.into_inner().unwrap()),
    }
}

fn work(
    settings: &Settings,
    job: u32,
    more: impl Fn() -> bool,
    report: &Mutex<Report>,
    stop: &AtomicBool,
) -> Result<(), String> {
    let text = |error: std::io::Error| error.to_string();
    let mut dice = Dice::new(settings.seed, u64::from(job));
    let disk = settings.lazyfs.as_ref().map(|program| {
        let folder = settings.folder.join(format!("job-{job}-disk"));
        Disk::new(program, &folder)
    });
    let disk = disk.transpose().map_err(text)?;
    // Checks read what survived, without the disk in between.
    let home = disk.as_ref().map_or(&settings.folder, |disk| &disk.under);
    for number in 0.. {
        let seed = dice.roll(u64::from(u32::MAX));
        let store = store_path(home, job, number);
        let seen = disk.as_ref().map_or(home, |disk| &disk.seen);
        let seen = store_path(seen, job, number);
        let mut state = State::default();
        let kills = match dice.roll(2) {
            0 => 1,
            _ => 1 + dice.roll(KILLS_PER_STORE),
        };
        for life in 0..kills {
            if !more() {
                return Ok(());
            }
            let life = live(
                settings,
                disk.as_ref(),
                &seen,
                seed,
                state.commits,
                life == 0,
                &mut dice,
            )
            .map_err(text)?;
            // Opening repairs the store, so the evidence is taken first.
            let copy = store.with_extension("killed");
            copy_folder(&store, &copy).map_err(text)?;
            let before = state.commits;
            // A client of the engine first repeats requests.
            let reported = life.reported.map_or(before, |last| last.max(before));
            let mut heard = life.seen.into_iter();
            let heard = heard.try_for_each(|(n, seen)| state.hear(n, seen));
            let checked = match (life.died, heard) {
                (Some(problem), _) | (None, Err(problem)) => Err(problem),
                (None, Ok(())) => {
                    let work = settings.work;
                    let state = || state.clone();
                    patiently(|| check(&store, seed, work, state(), reported))
                }
            };
            let mut report = report.lock().unwrap();
            report.kills += 1;
            match checked {
                Ok(now) => {
                    report.commits += now.commits - before;
                    report.while_opening += u32::from(!life.ready);
                    report.unreported += u32::from(now.commits > reported);
                    state = now;
                }
                Err(problem) => {
                    stop.store(true, Ordering::SeqCst);
                    report.failures.push(Failure {
                        problem,
                        seed,
                        evidence: copy,
                    });
                    return Ok(());
                }
            }
            drop(report);
            std::fs::remove_dir_all(&copy).map_err(text)?;
        }
        if store.exists() {
            std::fs::remove_dir_all(&store).map_err(text)?;
        }
    }
    Ok(())
}

/// What a child did before it was killed.
struct Life {
    ready: bool,
    /// The last commit it reported.
    reported: Option<u64>,
    /// What it was answered, if it is a client of the engine.
    seen: Vec<(u64, String)>,
    /// Why it ended, if that was before the kill.
    died: Option<String>,
}

fn live(
    settings: &Settings,
    disk: Option<&Disk>,
    store: &Path,
    seed: u64,
    from: u64,
    new: bool,
    dice: &mut Dice,
) -> std::io::Result<Life> {
    let mut mounted = disk.map(Disk::mount).transpose()?;
    let mut command = Command::new(&settings.program);
    command
        .arg("child")
        .arg(store)
        .arg(seed.to_string())
        .arg(settings.mode.to_string())
        .arg(settings.work.to_string())
        .arg(from.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn()?;
    let mut lines = BufReader::new(child.stdout.take().expect("it is piped"));
    let mut life = Life {
        ready: false,
        reported: None,
        seen: Vec::new(),
        died: None,
    };
    // Reads one line. A line without its end was cut off, and says nothing.
    let mut hear = |life: &mut Life| -> std::io::Result<bool> {
        let mut line = String::new();
        lines.read_line(&mut line)?;
        match line.strip_suffix('\n') {
            Some("ready") => life.ready = true,
            Some(line) => {
                let (number, seen) = line.split_once(' ').unwrap_or((line, ""));
                life.reported = number.parse().ok();
                if let Some(n) = life.reported.filter(|_| !seen.is_empty()) {
                    life.seen.push((n, seen.to_owned()));
                }
            }
            None => return Ok(false),
        }
        Ok(true)
    };

    // One kill in four comes at any time from the start, so that some fall into
    // opening and repair, and three in four for a new store. The
    // rest follow a report closely, and so fall into the next commit.
    let mut alive = true;
    if dice.roll(4) < if new { 3 } else { 1 } {
        std::thread::sleep(Duration::from_micros(dice.roll(80_000)));
    } else {
        for _ in 0..=dice.roll(30) {
            alive = alive && hear(&mut life)?;
        }
        let until = Instant::now() + Duration::from_micros(dice.roll(6_000));
        while Instant::now() < until {
            std::hint::spin_loop();
        }
    }
    let ended = child.try_wait()?;
    if let Some(mounted) = &mut mounted {
        mounted.cut()?;
    }
    child.kill()?;
    let status = child.wait()?;
    while hear(&mut life)? {}
    if ended.is_some() || !alive {
        let mut said = String::new();
        let mut errors = child.stderr.take().expect("it is piped");
        errors.read_to_string(&mut said)?;
        life.died = Some(format!("the child ended by itself, {status}: {said}"));
    }
    Ok(life)
}

fn is_taken(problem: &str) -> bool {
    problem.contains("already open") || problem.contains("another program has")
}

/// Checks, and turns a panic into a problem. An operating system may take a
/// moment to release the locks of a process that is gone.
pub(crate) fn patiently(check: impl Fn() -> Result<State, String>) -> Result<State, String> {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let checked = catch_unwind(AssertUnwindSafe(&check));
        let checked = checked.unwrap_or_else(|_| Err("checking it panicked".to_owned()));
        match checked {
            Err(problem) if is_taken(&problem) && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20));
            }
            other => return other,
        }
    }
}

pub(crate) fn copy_folder(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.exists() {
        std::fs::remove_dir_all(to)?;
    }
    std::fs::create_dir_all(to)?;
    // A child killed early may not have made it.
    if from.exists() {
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            let to = to.join(entry.file_name());
            match entry.file_type()?.is_dir() {
                true => copy_folder(&entry.path(), &to)?,
                false => drop(std::fs::copy(entry.path(), to)?),
            }
        }
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// On Linux a new process has a copy of every open file for a moment, and so of
    /// some kinds of lock. The checks here rely on redb's not being such a kind.
    #[test]
    fn a_closed_store_does_not_look_open_while_programs_start() {
        let folder = std::env::temp_dir().join(format!("manjo-closed-{}", std::process::id()));
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    while !stop.load(Ordering::SeqCst) {
                        Command::new("/bin/true").status().unwrap();
                    }
                });
            }
            // For 2 seconds, and at least 20 times, because a machine may be slow.
            let until = Instant::now() + Duration::from_secs(2);
            let mut openings = 0;
            let mut opened = Ok(());
            while opened.is_ok() && (openings < 20 || Instant::now() < until) {
                openings += 1;
                opened = crate::open(&folder).map(drop);
            }
            stop.store(true, Ordering::SeqCst);
            opened.unwrap();
        });
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
