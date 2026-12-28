//! What a child process writes, and what the store must hold afterwards.
//!
//! Commit `n` of a run is worked out from the seed alone. So whoever knows the
//! seed knows every byte the store holds after any number of commits.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, Write as _};
use std::path::Path;
use std::str::FromStr;

use manjo_graph::store::{Error, Memory, Read, Result, Store, Write};

use crate::{Candidate, Dice, graph, open_lmdb, open_redb, open_unflushed};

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
    /// Never flushed. Only for redb. A kill alone does not show this.
    Unflushed,
}

/// What a child writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    /// Keys and values that mean nothing.
    Plain,
    /// Nodes and edges, through `manjo-graph`.
    Graph,
}

impl fmt::Display for Work {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Plain => "plain",
            Self::Graph => "graph",
        })
    }
}

impl FromStr for Work {
    type Err = String;

    fn from_str(text: &str) -> std::result::Result<Self, String> {
        match text {
            "plain" => Ok(Self::Plain),
            "graph" => Ok(Self::Graph),
            _ => Err(format!("no work `{text}`: it is plain or graph")),
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Honest => "honest",
            Self::Early => "early",
            Self::Split => "split",
            Self::Unflushed => "unflushed",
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
            "unflushed" => Ok(Self::Unflushed),
            _ => Err(format!(
                "no mode `{text}`: it is honest, early, split, or unflushed"
            )),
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
pub fn child(
    candidate: Candidate,
    folder: &Path,
    seed: u64,
    mode: Mode,
    work: Work,
) -> Result<(), String> {
    let text = |error: Error| error.to_string();
    match (candidate, mode) {
        (Candidate::Redb, Mode::Unflushed) => {
            live(open_unflushed(folder).map_err(text)?, seed, mode, work)
        }
        (Candidate::Redb, _) => live(open_redb(folder).map_err(text)?, seed, mode, work),
        (Candidate::Lmdb, Mode::Unflushed) => Err("LMDB always flushes here".to_owned()),
        (Candidate::Lmdb, _) => live(open_lmdb(folder).map_err(text)?, seed, mode, work),
    }
}

fn live<S: Store>(store: S, seed: u64, mode: Mode, work: Work) -> Result<(), String> {
    let mut out = io::stdout().lock();
    let mut line = |line: &str| {
        let said = out.write_all(line.as_bytes()).and_then(|()| out.flush());
        said.map_err(|error| error.to_string())
    };
    match work {
        Work::Plain => {
            line("ready\n")?;
            commits(&store, seed, mode, None, &mut |n| line(&format!("{n}\n")))?;
            Ok(())
        }
        Work::Graph => {
            let graph = graph::open(store)?;
            line("ready\n")?;
            let mut n = graph::last(&graph.store().read().map_err(|error| error.to_string())?)?;
            loop {
                n += 1;
                match mode {
                    Mode::Early => {
                        line(&format!("{n}\n"))?;
                        graph::commit(&graph, seed, n)?;
                    }
                    Mode::Split => return Err("the graph makes no split commits".to_owned()),
                    Mode::Honest | Mode::Unflushed => {
                        graph::commit(&graph, seed, n)?;
                        line(&format!("{n}\n"))?;
                    }
                }
            }
        }
    }
}

/// The commit that failed, and why.
#[derive(Debug)]
pub(crate) struct Failed {
    pub at: u64,
    pub error: Error,
}

impl From<Failed> for String {
    fn from(failed: Failed) -> Self {
        failed.error.to_string()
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
) -> Result<(), Failed> {
    let mut n = 0;
    let done = (|| {
        let io = Error::Io;
        n = last(&store.read()?).map_err(io)?;
        // Old snapshots make a store keep old pages, as readers of a server do.
        let mut held = Vec::new();
        while until.is_none_or(|until| n < until) {
            n += 1;
            if n.is_multiple_of(7) {
                held.push(store.read()?);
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
                report(n).map_err(io)?;
            }
            if mode == Mode::Split {
                store.write(|write| apply(write, first))?;
            }
            store.write(|write| {
                apply(write, second)?;
                write.put(LAST, &n.to_be_bytes())
            })?;
            if mode != Mode::Early {
                report(n).map_err(io)?;
            }
        }
        Ok(())
    })();
    done.map_err(|error| Failed { at: n, error })
}

/// What the store must hold after some number of commits.
#[derive(Clone, Debug, Default)]
pub struct State {
    /// How many commits.
    pub commits: u64,
    pub(crate) entries: BTreeMap<Vec<u8>, Vec<u8>>,
}

impl State {
    /// The state after some plain commits.
    pub(crate) fn after(seed: u64, commits: u64) -> Self {
        let mut state = Self::default();
        state.advance(seed, commits);
        state
    }

    /// Makes the plain commits up to `last`.
    fn advance(&mut self, seed: u64, last: u64) {
        while self.commits < last {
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

    /// Makes the graph's commits up to `last`, in memory.
    pub(crate) fn advance_graph(&mut self, seed: u64, last: u64) -> Result<(), String> {
        let text = |error: Error| error.to_string();
        let memory = Memory::default();
        let copied = memory.write(|write| {
            let mut entries = self.entries.iter();
            entries.try_for_each(|(key, value)| write.put(key, value))
        });
        copied.map_err(text)?;
        let graph = graph::open(memory)?;
        while self.commits < last {
            self.commits += 1;
            graph::commit(&graph, seed, self.commits)?;
        }
        let read = graph.store().read().map_err(text)?;
        let entries = read.range(&[], None).map_err(text)?;
        let entries = entries.map(|entry| entry.map(|(k, v)| (k.to_vec(), v.to_vec())));
        self.entries = entries.collect::<Result<_>>().map_err(text)?;
        Ok(())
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
    work: Work,
    before: State,
    reported: u64,
) -> Result<State, String> {
    let text = |error: Error| format!("it does not open: {error}");
    match candidate {
        Candidate::Redb => {
            let store = open_redb(folder).map_err(text)?;
            check_store(store, seed, work, before, reported)
        }
        Candidate::Lmdb => {
            let store = open_lmdb(folder).map_err(text)?;
            check_store(store, seed, work, before, reported)
        }
    }
}

fn check_store<S: Store>(
    store: S,
    seed: u64,
    work: Work,
    mut state: State,
    reported: u64,
) -> Result<State, String> {
    if work == Work::Plain {
        return compare(&store, seed, state, reported);
    }
    let graph = graph::open(store).map_err(|error| format!("it does not open: {error}"))?;
    let read = graph.store().read().map_err(|error| error.to_string())?;
    let last = graph::last(&read)?;
    in_range(last, reported)?;
    graph::sound(&graph)?;
    state.advance_graph(seed, last)?;
    same(&read, &state)?;
    Ok(state)
}

fn in_range(last: u64, reported: u64) -> Result<(), String> {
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
    Ok(())
}

/// Compares all of a store with what it must hold. See [`check`].
pub(crate) fn compare<S: Store>(
    store: &S,
    seed: u64,
    mut state: State,
    reported: u64,
) -> Result<State, String> {
    let read = store.read().map_err(|error| error.to_string())?;
    let last = last(&read)?;
    in_range(last, reported)?;
    state.advance(seed, last);
    same(&read, &state)?;
    Ok(state)
}

/// Compares every byte.
pub(crate) fn same(read: &impl Read, state: &State) -> Result<(), String> {
    let text = |error: Error| error.to_string();
    let last = state.commits;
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
        None => Ok(()),
    }
}
