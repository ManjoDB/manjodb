//! Cuts the power of a simulated disk, and checks redb after each cut.
//!
//! The disk records everything redb does to it. A cut can then come between any
//! two operations. What was written before the last flush is safe. Of what was
//! written after it, any part may have reached the disk, in units of a sector,
//! whatever order it was written in. This is harsher than most real disks.

use std::collections::BTreeMap;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use manjo_engine::{Database, Options};
use manjo_store_redb::Redb;
use redb::{BackendError, StorageBackend};

use crate::mql::{self, Timed};
use crate::workload::{Mode, State, Work, check_store, commits, graph_commits};
use crate::{Dice, graph};

/// What a disk writes whole or not at all.
const SECTOR: usize = 512;
/// Cuts before a job starts over with an empty store.
const CUTS_PER_STORE: u64 = 40;

/// Which flushes the disk carries out. All but the first are broken on purpose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flushes {
    /// All.
    Kept,
    /// None, as if the store never asked.
    Ignored,
    /// One in two.
    EverySecond,
}

/// A run of cuts.
#[derive(Clone, Debug)]
pub struct Settings {
    /// How the commits are made.
    pub mode: Mode,
    /// What is written.
    pub work: Work,
    /// Which flushes the disk carries out.
    pub flushes: Flushes,
    /// How many cuts.
    pub cuts: u32,
    /// How many threads.
    pub jobs: u32,
    /// Decides everything: one job with one seed always does the same.
    pub seed: u64,
}

/// What a run found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// How many cuts were checked.
    pub cuts: u32,
    /// How many commits were made.
    pub commits: u64,
    /// Cuts that came while something was written and not flushed.
    pub with_unflushed: u32,
    /// Cuts while the store was opening, repair after an earlier cut included.
    pub while_opening: u32,
    /// What went wrong. The run stops at the first, but other threads may add
    /// their own.
    pub failures: Vec<String>,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} cuts, {} commits, {} cuts with unflushed writes, {} while opening, {} failures",
            self.cuts,
            self.commits,
            self.with_unflushed,
            self.while_opening,
            self.failures.len()
        )?;
        for failure in &self.failures {
            write!(f, "\n{failure}")?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
enum Event {
    Write(usize, Vec<u8>),
    Length(usize),
    Flush,
    /// The store has opened.
    Open,
    /// This commit was reported.
    Report(u64, String),
}

/// A disk with one file on it, and all that has happened to it.
#[derive(Debug, Default)]
struct Disk {
    /// The file as a reader sees it.
    now: Vec<u8>,
    events: Vec<Event>,
}

#[derive(Clone, Debug)]
struct Recorder(Arc<Mutex<Disk>>);

impl Recorder {
    fn new(file: Vec<u8>) -> Self {
        let events = Vec::new();
        Self(Arc::new(Mutex::new(Disk { now: file, events })))
    }

    fn note(&self, event: Event) {
        let mut disk = self.0.lock().unwrap();
        apply(&mut disk.now, &event);
        disk.events.push(event);
    }
}

fn apply(file: &mut Vec<u8>, event: &Event) {
    match event {
        Event::Write(at, data) => {
            let end = at + data.len();
            if file.len() < end {
                file.resize(end, 0);
            }
            file[*at..end].copy_from_slice(data);
        }
        Event::Length(length) => file.resize(*length, 0),
        Event::Flush | Event::Open | Event::Report(..) => {}
    }
}

fn position(number: u64) -> Result<usize, BackendError> {
    usize::try_from(number).map_err(|error| BackendError::Other(error.into()))
}

impl StorageBackend for Recorder {
    fn len(&self) -> Result<u64, BackendError> {
        Ok(self.0.lock().unwrap().now.len() as u64)
    }

    fn read(&self, offset: u64, out: &mut [u8]) -> Result<(), BackendError> {
        let at = position(offset)?;
        let disk = self.0.lock().unwrap();
        let found = disk.now.get(at..at + out.len());
        let end = || std::io::Error::from(std::io::ErrorKind::UnexpectedEof);
        out.copy_from_slice(found.ok_or_else(end)?);
        Ok(())
    }

    fn set_len(&self, len: u64) -> Result<(), BackendError> {
        self.note(Event::Length(position(len)?));
        Ok(())
    }

    fn sync_data(&self) -> Result<(), BackendError> {
        self.note(Event::Flush);
        Ok(())
    }

    fn write(&self, offset: u64, data: &[u8]) -> Result<(), BackendError> {
        self.note(Event::Write(position(offset)?, data.to_vec()));
        Ok(())
    }
}

/// What is left of the file after a cut.
struct Cut {
    file: Vec<u8>,
    /// Each report, and what a client of the engine was answered.
    reported: Vec<(u64, String)>,
    opened: bool,
    unflushed: bool,
}

/// Cuts the power after the first `at` events.
fn cut(before: &[u8], events: &[Event], at: usize, flushes: Flushes, dice: &mut Dice) -> Cut {
    let mut cut = Cut {
        file: before.to_vec(),
        reported: Vec::new(),
        opened: false,
        unflushed: false,
    };
    let mut waiting: Vec<&Event> = Vec::new();
    let mut flush = 0;
    for event in &events[..at] {
        match event {
            Event::Flush => {
                flush += 1;
                let kept = match flushes {
                    Flushes::Kept => true,
                    Flushes::Ignored => false,
                    Flushes::EverySecond => flush % 2 == 0,
                };
                if kept {
                    waiting
                        .drain(..)
                        .for_each(|event| apply(&mut cut.file, event));
                }
            }
            Event::Open => cut.opened = true,
            Event::Report(number, seen) => cut.reported.push((*number, seen.clone())),
            Event::Write(..) | Event::Length(_) => waiting.push(event),
        }
    }
    cut.unflushed = !waiting.is_empty();
    lose(&mut cut.file, &waiting, dice);
    cut
}

/// Applies some of the writes that were not flushed.
fn lose(file: &mut Vec<u8>, waiting: &[&Event], dice: &mut Dice) {
    // In a third of the cuts most of it is lost, in a third a little, and in the
    // rest about half. Whole writes go in some cuts, and single sectors in others.
    let kept = [1, 5, 9][dice.roll(3) as usize];
    let whole = dice.roll(2) == 0;
    // The file has its old length, or any it was given since.
    let lengths = waiting.iter().filter_map(|event| match event {
        Event::Length(length) => Some(*length),
        _ => None,
    });
    let lengths: Vec<usize> = std::iter::once(file.len()).chain(lengths).collect();
    let length = lengths[dice.roll(lengths.len() as u64) as usize];

    // The latest version of each sector that reached the disk.
    let mut sectors: BTreeMap<usize, Vec<u8>> = BTreeMap::new();
    let mut seen = file.clone();
    for event in waiting {
        apply(&mut seen, event);
        let Event::Write(at, data) = event else {
            continue;
        };
        let all = dice.roll(10) < kept;
        for sector in at / SECTOR..(at + data.len()).div_ceil(SECTOR) {
            let reached = if whole { all } else { dice.roll(10) < kept };
            if reached {
                let start = sector * SECTOR;
                let end = (start + SECTOR).min(seen.len());
                sectors.insert(sector, seen[start..end].to_vec());
            }
        }
    }
    file.resize(length, 0);
    for (sector, data) in sectors {
        apply(file, &Event::Write(sector * SECTOR, data));
    }
}

/// A disk that a test closes, cuts, and opens again whenever it likes.
#[derive(Debug)]
pub(crate) struct Life {
    /// The file when it was last opened.
    before: Vec<u8>,
    disk: Recorder,
}

impl Life {
    pub fn new() -> Self {
        Self::of(Vec::new())
    }

    fn of(file: Vec<u8>) -> Self {
        Self {
            before: file.clone(),
            disk: Recorder::new(file),
        }
    }

    /// Opens the database on it. Only one can be open at a time.
    pub fn open(&self, options: Options) -> manjo_engine::Result<Database> {
        Database::on(on(&self.disk)?, options)
    }

    /// To be called when the database is closed.
    pub fn close(&mut self) {
        let file = std::mem::take(&mut self.disk.0.lock().unwrap().now);
        *self = Self::of(file);
    }

    /// Puts another file on the disk. To be called when the database is closed.
    pub fn replace(&mut self, file: Vec<u8>) {
        *self = Self::of(file);
    }

    /// How much has happened since it was opened.
    pub fn events(&self) -> usize {
        self.disk.0.lock().unwrap().events.len()
    }

    /// What is left if the power failed after so many events.
    pub fn cut(&mut self, at: usize, seed: u64) {
        let events = std::mem::take(&mut self.disk.0.lock().unwrap().events);
        let mut dice = Dice::new(seed, 0);
        *self = Self::of(cut(&self.before, &events, at, Flushes::Kept, &mut dice).file);
    }
}

/// Runs until there have been enough cuts, or a failure.
pub fn run(settings: &Settings) -> Report {
    let report = Mutex::new(Report::default());
    let started = AtomicU32::new(0);
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for job in 0..settings.jobs {
            let (report, started, stop) = (&report, &started, &stop);
            scope.spawn(move || {
                let mut dice = Dice::new(settings.seed, u64::from(job));
                let more = || {
                    !stop.load(Ordering::SeqCst)
                        && started.fetch_add(1, Ordering::SeqCst) < settings.cuts
                };
                while one_store(settings, &mut dice, &more, report) {}
                // Either all cuts are done, or this thread found a failure.
                stop.store(true, Ordering::SeqCst);
            });
        }
    });
    report.into_inner().unwrap()
}

fn on(disk: &Recorder) -> manjo_graph::store::Result<Redb> {
    let disk = disk.clone();
    Redb::on(move || Ok(disk.clone()))
}

/// Cuts one store again and again. Returns whether to go on with another.
fn one_store(
    settings: &Settings,
    dice: &mut Dice,
    more: &impl Fn() -> bool,
    report: &Mutex<Report>,
) -> bool {
    let seed = dice.roll(u64::from(u32::MAX));
    // The store is made in peace: a new file gets its name only when complete.
    let disk = Recorder::new(Vec::new());
    drop(on(&disk).expect("a new store opens"));
    let mut file = disk.0.lock().unwrap().now.clone();
    let mut state = State::default();

    for _ in 0..CUTS_PER_STORE {
        if !more() {
            return false;
        }
        // One life of the store: it opens, makes some commits, and closes.
        let disk = Recorder::new(file.clone());
        let until = state.commits + dice.roll(12);
        let lived = guarded(|| {
            let store = on(&disk).map_err(|error| error.to_string())?;
            disk.note(Event::Open);
            let mut say = |number| {
                disk.note(Event::Report(number, String::new()));
                Ok(())
            };
            match settings.work {
                Work::Plain => commits(&store, seed, settings.mode, Some(until), &mut say)?,
                work if work.asks_the_engine() => {
                    let timed = Timed::on(store, work)?;
                    let mut say = |number, seen: &str| {
                        disk.note(Event::Report(number, seen.to_owned()));
                        Ok(())
                    };
                    let from = state.commits;
                    mql::requests(&timed, seed, settings.mode, from, Some(until), &mut say)?;
                }
                work => {
                    let graph = graph::open(store)?;
                    graph_commits(&graph, seed, settings.mode, work, Some(until), &mut say)?;
                }
            }
            Ok(())
        });
        let events = std::mem::take(&mut disk.0.lock().unwrap().events);
        let at = dice.roll(events.len() as u64 + 1) as usize;
        let cut = cut(&file, &events, at, settings.flushes, dice);
        let last = cut.reported.last().map_or(0, |(last, _)| *last);
        let reported = last.max(state.commits);
        let heard = cut.reported.into_iter();
        let mut heard = heard.filter(|(_, seen)| !seen.is_empty());
        let heard = heard.try_for_each(|(n, seen)| state.hear(n, seen));
        let checked = lived.and(heard).and_then(|()| {
            guarded(|| {
                let disk = Recorder::new(cut.file.clone());
                let store = on(&disk).map_err(|error| format!("it does not open: {error}"))?;
                check_store(store, seed, settings.work, state.clone(), reported)
            })
        });
        let mut report = report.lock().unwrap();
        report.cuts += 1;
        report.with_unflushed += u32::from(cut.unflushed);
        report.while_opening += u32::from(!cut.opened);
        match checked {
            Ok(now) => {
                report.commits += now.commits - state.commits;
                state = now;
                file = cut.file;
            }
            Err(problem) => {
                let total = events.len();
                report.failures.push(format!(
                    "{problem} (seed {seed}, cut after event {at} of {total})"
                ));
                return false;
            }
        }
    }
    true
}

/// Turns a panic into a problem.
fn guarded<T>(work: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let done = catch_unwind(AssertUnwindSafe(work));
    done.unwrap_or_else(|_| Err("it panicked".to_owned()))
}
