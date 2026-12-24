//! What a child process writes, and what the store must hold afterwards.
//!
//! Commit `n` of a run is worked out from the seed alone. So whoever knows the
//! seed knows every byte the store holds after any number of commits.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, Write as _};
use std::path::Path;
use std::str::FromStr;

use manjo_graph::store::{Error, Read, Result, Store, Write};

use crate::{Candidate, Dice, open_lmdb, open_redb};

/// The key that holds the number of the last commit.
const LAST: &[u8] = b"last";
/// Few enough that commits overwrite each other's work.
const KEYS: u64 = 300;

/// How a child writes. All but the first are broken on purpose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// One transaction, reported once it has committed.
    Honest,
    /// Reported just before it commits.
    Early,
    /// Half of the changes in a transaction of their own.
    Split,
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Honest => "honest",
            Self::Early => "early",
            Self::Split => "split",
        })
    }
}

impl FromStr for Mode {
    type Err = String;

    fn from_str(text: &str) -> std::result::Result<Self, String> {
        match text {
            "honest" => Ok(Self::Honest),
            "early" => Ok(Self::Early),
            "split" => Ok(Self::Split),
            _ => Err(format!("no mode `{text}`: it is honest, early, or split")),
        }
    }
}

/// A key, and its new value or `None` to remove it.
type Change = ([u8; 2], Option<Vec<u8>>);

/// The changes of commit `n`. Mostly a few; now and then hundreds, so that some
/// commits take long enough to be interrupted in the middle.
fn changes(seed: u64, n: u64) -> Vec<Change> {
    let mut dice = Dice::new(seed, n);
    let count = match dice.roll(10) {
        0 => 300,
        _ => 1 + dice.roll(20),
    };
    let change = |_| {
        let key = (dice.roll(KEYS) as u16).to_be_bytes();
        let size = match dice.roll(12) {
            0..3 => return (key, None),
            3 => 20_000,
            _ => dice.roll(1500) as usize,
        };
        // Different for every commit, so that an old value shows.
        let start = dice.roll(1 << 32).to_be_bytes();
        let value = start.iter().copied().cycle().take(size).collect();
        (key, Some(value))
    };
    (0..count).map(change).collect()
}

fn apply(write: &mut impl Write, changes: &[Change]) -> Result {
    for (key, value) in changes {
        match value {
            Some(value) => write.put(key, value)?,
            None => write.delete(key)?,
        }
    }
    Ok(())
}

fn last(read: &impl Read) -> Result<u64, String> {
    let bytes = read.get(LAST).map_err(|error| error.to_string())?;
    let Some(bytes) = bytes else {
        return Ok(0);
    };
    let number = bytes.as_ref().try_into().map(u64::from_be_bytes);
    number.map_err(|_| "half-done: the number of the last commit is damaged".to_owned())
}

/// Opens the store and writes commits until something kills the process. Prints
/// `ready`, and then the number of each commit.
///
/// # Errors
///
/// Anything that goes wrong. A child never ends well.
pub fn child(candidate: Candidate, folder: &Path, seed: u64, mode: Mode) -> Result<(), String> {
    let text = |error: Error| error.to_string();
    let mut out = io::stdout().lock();
    let mut line = |line: &str| {
        let said = out.write_all(line.as_bytes()).and_then(|()| out.flush());
        said.map_err(|error| error.to_string())
    };
    match candidate {
        Candidate::Redb => {
            let store = open_redb(folder).map_err(text)?;
            line("ready\n")?;
            commits(&store, seed, mode, None, &mut |n| line(&format!("{n}\n")))
        }
        Candidate::Lmdb => {
            let store = open_lmdb(folder).map_err(text)?;
            line("ready\n")?;
            commits(&store, seed, mode, None, &mut |n| line(&format!("{n}\n")))
        }
    }
}

/// Goes on from the last commit in the store, up to a number or for ever, and
/// reports each one.
pub(crate) fn commits<S: Store>(
    store: &S,
    seed: u64,
    mode: Mode,
    until: Option<u64>,
    report: &mut dyn FnMut(u64) -> Result<(), String>,
) -> Result<(), String> {
    let text = |error: Error| error.to_string();
    let mut n = last(&store.read().map_err(text)?)?;
    // Old snapshots make a store keep old pages, as readers of a server do.
    let mut held = Vec::new();
    while until.is_none_or(|until| n < until) {
        n += 1;
        if n.is_multiple_of(7) {
            held.push(store.read().map_err(text)?);
            if held.len() > 3 {
                held.remove(0);
            }
        }
        let changes = changes(seed, n);
        let (first, second) = match mode {
            Mode::Split => changes.split_at(changes.len() / 2),
            _ => changes.split_at(0),
        };
        if mode == Mode::Early {
            report(n)?;
        }
        if mode == Mode::Split {
            store.write(|write| apply(write, first)).map_err(text)?;
        }
        let done = store.write(|write| {
            apply(write, second)?;
            write.put(LAST, &n.to_be_bytes())
        });
        done.map_err(text)?;
        if mode != Mode::Early {
            report(n)?;
        }
    }
    Ok(())
}

/// What the store must hold after some number of commits.
#[derive(Clone, Debug, Default)]
pub struct State {
    /// How many commits.
    pub commits: u64,
    entries: BTreeMap<Vec<u8>, Vec<u8>>,
}

impl State {
    fn advance(&mut self, seed: u64) {
        self.commits += 1;
        for (key, value) in changes(seed, self.commits) {
            match value {
                Some(value) => drop(self.entries.insert(key.to_vec(), value)),
                None => drop(self.entries.remove(key.as_slice())),
            }
        }
        let number = self.commits.to_be_bytes().to_vec();
        self.entries.insert(LAST.to_vec(), number);
    }
}

/// Opens the store after a kill, and compares all of it with what it must hold.
/// `before` is its state at the start of that child, and `reported` the last
/// commit the child reported. Returns the state it is in.
///
/// # Errors
///
/// What is wrong with it.
pub fn check(
    candidate: Candidate,
    folder: &Path,
    seed: u64,
    before: State,
    reported: u64,
) -> Result<State, String> {
    let text = |error: Error| format!("it does not open: {error}");
    match candidate {
        Candidate::Redb => compare(&open_redb(folder).map_err(text)?, seed, before, reported),
        Candidate::Lmdb => compare(&open_lmdb(folder).map_err(text)?, seed, before, reported),
    }
}

/// Compares all of a store with what it must hold. See [`check`].
pub(crate) fn compare<S: Store>(
    store: &S,
    seed: u64,
    mut state: State,
    reported: u64,
) -> Result<State, String> {
    let text = |error: Error| error.to_string();
    let read = store.read().map_err(text)?;
    let last = last(&read)?;
    if last < reported {
        return Err(format!(
            "lost: commit {reported} was reported, and the store is at {last}"
        ));
    }
    // One commit may have been saved and not yet reported.
    if last > reported + 1 {
        return Err(format!(
            "the store is at commit {last}, after a report of {reported}"
        ));
    }
    while state.commits < last {
        state.advance(seed);
    }
    let mut expected = state.entries.iter();
    for entry in read.range(&[], None).map_err(text)? {
        let (key, value) = entry.map_err(text)?;
        let found = (key.as_ref(), value.as_ref());
        let wanted = expected.next().map(|(k, v)| (k.as_slice(), v.as_slice()));
        if wanted != Some(found) {
            return Err(format!(
                "half-done: at commit {last}, key {:?} with {} bytes is not what was written; expected {:?}",
                found.0,
                found.1.len(),
                wanted.map(|(k, v)| (k, v.len())),
            ));
        }
    }
    match expected.next() {
        Some((key, _)) => Err(format!("half-done: at commit {last}, key {key:?} is gone")),
        None => Ok(state),
    }
}
