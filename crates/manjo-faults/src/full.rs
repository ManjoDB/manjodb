//! Fills a real, small disk, and goes on using the store in the same process:
//! reads while the disk is full, and writes once there is space again.
//!
//! It needs a disk of its own, of 50 MB to 1 GB. On Linux, as root:
//!
//! ```text
//! truncate -s 100M small && mkfs.ext4 -q small && mount small /mnt/small
//! ```

use std::fmt;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use manjo_graph::store::{Error, Store, Write as _};

use crate::open;
use crate::workload::{Mode, State, commits, compare, same};

/// How much is written at once to fill the disk.
const PIECE: usize = 1 << 20;
/// A disk that takes more is not small.
const PIECES: usize = 1 << 10;
/// The store has to grow before this many commits.
const MOST: u64 = 3000;
/// Commits after there is space again.
const AFTER: u64 = 40;

/// What a run is about.
#[derive(Clone, Debug)]
pub struct Settings {
    /// How often the disk is filled, each time with a new store.
    pub rounds: u64,
    /// Decides what is written.
    pub seed: u64,
    /// Where the store goes: a folder on the small disk.
    pub folder: PathBuf,
}

/// What came of it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Report {
    /// How often the disk was filled.
    pub rounds: u64,
    /// Commits before it was full.
    pub commits: u64,
    /// How often an older snapshot held up the next write.
    pub busy: u64,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the disk was full {} times, after {} commits in all; an old snapshot held up {} writes",
            self.rounds, self.commits, self.busy
        )
    }
}

/// Fills the disk again and again.
///
/// # Errors
///
/// What the store did wrong.
pub fn run(settings: &Settings) -> Result<Report, String> {
    let mut report = Report::default();
    for round in 0..settings.rounds {
        let seed = settings.seed + round;
        let folder = settings.folder.join(format!("round-{round}"));
        let done = fill(&folder, seed, &mut report);
        done.map_err(|problem| format!("{problem} (seed {seed})"))?;
        std::fs::remove_dir_all(&folder).map_err(|error| error.to_string())?;
    }
    Ok(report)
}

/// Takes all the space there is.
fn fill_up(path: &Path) -> Result<(), String> {
    let mut file = std::fs::File::create(path).map_err(|error| error.to_string())?;
    // Not zeros, which a file system could leave out.
    let piece = vec![0xa5; PIECE];
    for _ in 0..PIECES {
        let done = file.write_all(&piece).and_then(|()| file.sync_all());
        match done {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::StorageFull => return Ok(()),
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("the disk is not small".to_owned())
}

fn fill(folder: &Path, seed: u64, report: &mut Report) -> Result<(), String> {
    let text = |error: Error| error.to_string();
    std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    let filler = folder.join("filler");
    let store = open(folder).map_err(text)?;
    let mut nothing = |_| Ok(());
    let mut go_on = |until| commits(&store, seed, Mode::Honest, Some(until), &mut nothing);
    go_on(10).map_err(|failed| failed.error.to_string())?;
    let old = store.read().map_err(text)?;
    fill_up(&filler)?;
    let last = match go_on(MOST) {
        Ok(()) => return Err("the store never needed more space".to_owned()),
        Err(failed) if failed.error == Error::Full => failed.at - 1,
        Err(failed) => return Err(format!("commit {}: {}", failed.at, failed.error)),
    };
    report.rounds += 1;
    report.commits += last;

    let (before, full) = (State::after(seed, 10), State::after(seed, last));
    for _ in 0..3 {
        same(&old, &before)?;
        same(&store.read().map_err(text)?, &full)?;
        let large = store.write(|write| write.put(b"large", &vec![1; 50 * PIECE]));
        if !matches!(large, Err(Error::Full | Error::Busy)) {
            return Err(format!("a write to a full disk: {large:?}"));
        }
    }

    std::fs::remove_file(&filler).map_err(|error| error.to_string())?;
    // It may take a snapshot fewer, and nothing else.
    match go_on(last + 1) {
        Ok(()) => same(&old, &before)?,
        Err(failed) if failed.error == Error::Busy => report.busy += 1,
        Err(failed) => return Err(format!("after there was space: {}", failed.error)),
    }
    drop(old);
    go_on(last + AFTER).map_err(|failed| format!("after there was space: {}", failed.error))?;
    drop(store);
    let store = open(folder).map_err(text)?;
    compare(&store, seed, State::default(), last + AFTER).map(drop)
}
