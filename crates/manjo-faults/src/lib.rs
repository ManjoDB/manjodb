//! Fault tests for the storage candidates (M3 task T4, RFC-0004 §9).
//!
//! ```text
//! cargo run --release -p manjo-faults --bin crash -- <redb|lmdb> [--kills n] [--jobs n] [--seed n] [--mode honest|early|split]
//! cargo run --release -p manjo-faults --bin crash -- power [--cuts n] [--jobs n] [--seed n]
//! ```
//!
//! A kill ends a process between any two instructions. The operating system
//! still writes out what the process gave it, so this does **not** show whether
//! a store flushes. `power` does, for redb, by cutting the power of a simulated
//! disk (T6).

use std::fmt;
use std::path::Path;
use std::str::FromStr;

use manjo_graph::store::{Error, Result};
use manjo_store_lmdb::Lmdb;
use manjo_store_redb::Redb;

pub mod kill;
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
