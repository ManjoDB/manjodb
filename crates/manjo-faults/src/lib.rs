//! Fault tests for the storage candidates (M3 task T4, RFC-0004 §9).
//!
//! ```text
//! cargo run --release -p manjo-faults --bin crash -- <redb|lmdb> [--kills n] [--jobs n] [--seed n] [--mode honest|early|split|unflushed] [--work plain|graph] [--lazyfs program]
//! cargo run --release -p manjo-faults --bin crash -- power [--cuts n] [--jobs n] [--seed n]
//! cargo run --release -p manjo-faults --bin crash -- disk <redb|lmdb> [--jobs n] [--seed n] [--folder …]
//! cargo run --release -p manjo-faults --bin crash -- flip <redb|lmdb> [--flips n] [--killed yes] [--verify yes] …
//! ```
//!
//! A kill ends a process between any two instructions. The operating system
//! still writes out what the process gave it, so this does **not** show whether
//! a store flushes. `power` does, for redb, by cutting the power of a simulated
//! disk. `--lazyfs` does for both, on Linux, with a file system that forgets what
//! was not flushed (T6).

use std::fmt;
use std::path::Path;
use std::str::FromStr;

use manjo_graph::store::{Error, Result};
use manjo_store_lmdb::Lmdb;
use manjo_store_redb::Redb;
use redb::backends::FileBackend;
use redb::{BackendError, StorageBackend};

pub mod disk;
pub mod flip;
mod graph;
pub mod kill;
mod lazyfs;
pub mod power;
pub mod workload;

/// The most an LMDB store may grow to here.
const LMDB_LIMIT: usize = 1 << 30;

/// A storage library under test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Candidate {
    /// redb, in a file.
    Redb,
    /// LMDB, in a folder.
    Lmdb,
}

impl fmt::Display for Candidate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Redb => "redb",
            Self::Lmdb => "lmdb",
        })
    }
}

impl FromStr for Candidate {
    type Err = String;

    fn from_str(text: &str) -> std::result::Result<Self, String> {
        match text {
            "redb" => Ok(Self::Redb),
            "lmdb" => Ok(Self::Lmdb),
            _ => Err(format!("no store `{text}`: it is redb or lmdb")),
        }
    }
}

fn open_redb(folder: &Path) -> Result<Redb> {
    std::fs::create_dir_all(folder).map_err(|error| Error::Io(error.to_string()))?;
    Redb::open(folder.join("data.redb"))
}

/// redb, on a file whose flushes do nothing.
fn open_unflushed(folder: &Path) -> Result<Redb> {
    drop(open_redb(folder)?);
    let path = folder.join("data.redb");
    let file = std::fs::File::options().read(true).write(true).open(path);
    let file = file.map_err(|error| Error::Io(error.to_string()))?;
    Redb::on(Unflushed(FileBackend::new(file)))
}

#[derive(Debug)]
struct Unflushed(FileBackend);

impl StorageBackend for Unflushed {
    fn len(&self) -> Result<u64, BackendError> {
        self.0.len()
    }

    fn read(&self, offset: u64, out: &mut [u8]) -> Result<(), BackendError> {
        self.0.read(offset, out)
    }

    fn set_len(&self, len: u64) -> Result<(), BackendError> {
        self.0.set_len(len)
    }

    fn sync_data(&self) -> Result<(), BackendError> {
        Ok(())
    }

    fn write(&self, offset: u64, data: &[u8]) -> Result<(), BackendError> {
        self.0.write(offset, data)
    }
}

fn open_lmdb(folder: &Path) -> Result<Lmdb> {
    Lmdb::open(folder, LMDB_LIMIT)
}

/// A small generator, so that a run can be repeated.
#[derive(Clone, Debug)]
pub(crate) struct Dice(u64);

impl Dice {
    /// The generator for one place, such as a commit of a run.
    pub(crate) fn new(seed: u64, place: u64) -> Self {
        Self(seed.wrapping_mul(0xd134_2543_de82_ef95) ^ place.wrapping_mul(0x2545_f491_4f6c_dd1d))
    }

    /// A number below `sides`.
    pub(crate) fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % sides
    }
}
