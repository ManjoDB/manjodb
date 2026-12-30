//! Power cuts on LazyFS. These need Linux and the LazyFS program:
//!
//! ```text
//! MANJO_LAZYFS=<program> cargo test -p manjo-faults --test lazyfs -- --ignored
//! ```

use std::path::{Path, PathBuf};

use manjo_faults::kill::{Report, Settings, run};
use manjo_faults::workload::{Mode, Work};

fn cuts(mode: Mode, work: Work, kills: u32) -> Report {
    let program = std::env::var_os("MANJO_LAZYFS").expect("MANJO_LAZYFS names the program");
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(env!("CARGO_PKG_NAME"))
        .join(format!("lazyfs-{mode}-{work}"));
    let _ = std::fs::remove_dir_all(&folder);
    let settings = Settings {
        program: PathBuf::from(env!("CARGO_BIN_EXE_crash")),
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
fn every_kind_of_work_survives() {
    for work in [Work::Plain, Work::Graph, Work::Mql] {
        let report = cuts(Mode::Honest, work, 25);
        assert_eq!(report.failures, [], "{work}: {report}");
        assert!(report.commits > 25, "{work}: {report}");
    }
}

#[test]
#[ignore = "needs LazyFS"]
fn every_broken_way_of_writing_is_noticed() {
    // Only a power cut shows the last one.
    for (mode, work) in [
        (Mode::Early, Work::Plain),
        (Mode::Split, Work::Plain),
        (Mode::Unflushed, Work::Plain),
        (Mode::Early, Work::Mql),
        (Mode::Unflushed, Work::Mql),
    ] {
        let report = cuts(mode, work, 200);
        assert!(!report.failures.is_empty(), "{mode} {work}: {report}");
    }
}
