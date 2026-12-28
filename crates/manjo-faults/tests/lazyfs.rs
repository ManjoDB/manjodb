//! Power cuts on LazyFS. These need Linux and the LazyFS program:
//!
//! ```text
//! MANJO_LAZYFS=<program> cargo test -p manjo-faults --test lazyfs -- --ignored
//! ```

use std::path::{Path, PathBuf};

use manjo_faults::Candidate::{self, Lmdb, Redb};
use manjo_faults::kill::{Report, Settings, run};
use manjo_faults::workload::{Mode, Work};

fn cuts(candidate: Candidate, mode: Mode, work: Work, kills: u32) -> Report {
    let program = std::env::var_os("MANJO_LAZYFS").expect("MANJO_LAZYFS names the program");
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(env!("CARGO_PKG_NAME"))
        .join(format!("lazyfs-{candidate}-{mode}-{work}"));
    let _ = std::fs::remove_dir_all(&folder);
    let settings = Settings {
        program: PathBuf::from(env!("CARGO_BIN_EXE_crash")),
        candidate,
        mode,
        work,
        lazyfs: Some(program.into()),
        kills,
        jobs: 2,
        seed: 1,
        folder,
    };
    run(&settings).unwrap()
}

#[test]
#[ignore = "needs LazyFS"]
fn both_survive() {
    for (candidate, work) in [
        (Redb, Work::Plain),
        (Redb, Work::Graph),
        (Lmdb, Work::Plain),
        (Lmdb, Work::Graph),
    ] {
        let report = cuts(candidate, Mode::Honest, work, 25);
        assert_eq!(report.failures, [], "{candidate} {work}: {report}");
        assert!(report.commits > 25, "{candidate} {work}: {report}");
    }
}

#[test]
#[ignore = "needs LazyFS"]
fn every_broken_way_of_writing_is_noticed() {
    for (candidate, mode) in [
        (Redb, Mode::Early),
        (Redb, Mode::Split),
        // Only a power cut shows this one.
        (Redb, Mode::Unflushed),
        (Lmdb, Mode::Early),
        (Lmdb, Mode::Split),
    ] {
        let report = cuts(candidate, mode, Work::Plain, 200);
        assert!(!report.failures.is_empty(), "{candidate} {mode}: {report}");
    }
}
