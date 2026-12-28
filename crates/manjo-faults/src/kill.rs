//! Kills child processes at random moments, and checks the store after each.

use std::fmt;
use std::io::{BufRead, BufReader, Read as _};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

use crate::lazyfs::Disk;
use crate::workload::{Mode, State, Work, check};
use crate::{Candidate, Dice};

/// The most kills before a job starts over with an empty store. Many stores live
/// for only a few, so that making a new one is interrupted often enough.
const KILLS_PER_STORE: u64 = 25;

/// Held for writing while a program is started, and for reading while a store is
/// open here. On Linux a new process has a copy of every open file for a moment,
/// and so of the locks on them: a store closed just then still looks open.
static STARTING: RwLock<()> = RwLock::new(());

/// Starts a program while no store is open in this process.
pub(crate) fn start(command: &mut Command) -> std::io::Result<Child> {
    let _alone = STARTING.write().unwrap_or_else(PoisonError::into_inner);
    command.spawn()
}

/// A run of kills.
#[derive(Clone, Debug)]
pub struct Settings {
    /// The `crash` program, which is run again as each child.
    pub program: PathBuf,
    /// The store to test.
    pub candidate: Candidate,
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
            let life =
                live(settings, disk.as_ref(), &seen, seed, life == 0, &mut dice).map_err(text)?;
            // Opening repairs the store, so the evidence is taken first.
            let copy = store.with_extension("killed");
            copy_folder(&store, &copy).map_err(text)?;
            let before = state.commits;
            let reported = life.reported.unwrap_or(before);
            let checked = match life.died {
                Some(died) => Err(died),
                None => {
                    let work = settings.work;
                    let state = || state.clone();
                    patiently(|| check(settings.candidate, &store, seed, work, state(), reported))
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
    /// Why it ended, if that was before the kill.
    died: Option<String>,
}

fn live(
    settings: &Settings,
    disk: Option<&Disk>,
    store: &Path,
    seed: u64,
    new: bool,
    dice: &mut Dice,
) -> std::io::Result<Life> {
    let mut mounted = disk.map(Disk::mount).transpose()?;
    let mut command = Command::new(&settings.program);
    command
        .arg("child")
        .arg(settings.candidate.to_string())
        .arg(store)
        .arg(seed.to_string())
        .arg(settings.mode.to_string())
        .arg(settings.work.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = start(&mut command)?;
    let mut lines = BufReader::new(child.stdout.take().expect("it is piped"));
    let mut life = Life {
        ready: false,
        reported: None,
        died: None,
    };
    // Reads one line. A line without its end was cut off, and says nothing.
    let mut hear = |life: &mut Life| -> std::io::Result<bool> {
        let mut line = String::new();
        lines.read_line(&mut line)?;
        match line.strip_suffix('\n') {
            Some("ready") => life.ready = true,
            Some(number) => life.reported = number.parse().ok(),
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

/// Checks, and turns a panic into a problem. An operating system may take a
/// moment to release the locks of a process that is gone.
pub(crate) fn patiently(check: impl Fn() -> Result<State, String>) -> Result<State, String> {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let open = STARTING.read().unwrap_or_else(PoisonError::into_inner);
        let checked = catch_unwind(AssertUnwindSafe(&check));
        drop(open);
        let checked = checked.unwrap_or_else(|_| Err("checking it panicked".to_owned()));
        match checked {
            Err(problem) if problem.contains("already open") && Instant::now() < until => {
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

    /// How often a store that was just closed still looks open, while other
    /// threads start programs.
    fn refused(name: &str, guarded: bool) -> (u32, u32) {
        let folder = std::env::temp_dir().join(format!("manjo-{name}-{}", std::process::id()));
        let stop = AtomicBool::new(false);
        let (mut tries, mut refused) = (0, 0);
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    while !stop.load(Ordering::SeqCst) {
                        let mut program = Command::new("/bin/true");
                        let started = match guarded {
                            true => start(&mut program),
                            false => program.spawn(),
                        };
                        started.unwrap().wait().unwrap();
                    }
                });
            }
            let until = Instant::now() + Duration::from_secs(2);
            while Instant::now() < until {
                let _open = STARTING.read().unwrap();
                tries += 1;
                refused += u32::from(crate::open_lmdb(&folder).is_err());
            }
            stop.store(true, Ordering::SeqCst);
        });
        std::fs::remove_dir_all(&folder).unwrap();
        println!("{name}: {refused} of {tries} refused");
        (tries, refused)
    }

    #[test]
    fn a_closed_store_does_not_look_open() {
        let (tries, refusals) = refused("guarded", true);
        assert!(tries > 20, "only {tries} tries");
        assert_eq!(refusals, 0);
        // Without the lock it does, or this test shows nothing.
        assert!(refused("unguarded", false).1 > 0);
    }
}
