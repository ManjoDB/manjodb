//! Every disk call of a store fails once in every way. Linux only: it needs
//! `LD_PRELOAD` and a C compiler.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};

use manjo_faults::Candidate;
use manjo_faults::disk::{Settings, run};

fn survives(candidate: Candidate) {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(env!("CARGO_PKG_NAME"))
        .join(format!("disk-{candidate}"));
    let _ = std::fs::remove_dir_all(&folder);
    let settings = Settings {
        program: PathBuf::from(env!("CARGO_BIN_EXE_crash")),
        candidate,
        jobs: 2,
        // `crash disk` fails every call.
        every: 9,
        seed: 1,
        folder,
    };
    let report = run(&settings).unwrap();
    assert_eq!(report.failures, Vec::<String>::new(), "{report}");
    // Otherwise no failure fell into a commit.
    let mut answers = report.answers.keys();
    assert!(answers.any(|a| a.contains("uncertain")), "{report}");
}

#[test]
fn redb_survives_failing_calls() {
    survives(Candidate::Redb);
}
#[test]
fn lmdb_survives_failing_calls() {
    survives(Candidate::Lmdb);
}
