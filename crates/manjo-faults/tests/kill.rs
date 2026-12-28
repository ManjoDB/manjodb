//! A few kills of each store, and proof that the harness sees a broken one.

use std::path::{Path, PathBuf};

use manjo_faults::kill::{Report, Settings, run};
use manjo_faults::workload::{Mode, Work};
use manjo_faults::{Candidate, kill};

fn settings(candidate: Candidate, mode: Mode, kills: u32) -> Settings {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(env!("CARGO_PKG_NAME"))
        .join(format!("{candidate}-{mode}-{kills}"));
    let _ = std::fs::remove_dir_all(&folder);
    Settings {
        program: PathBuf::from(env!("CARGO_BIN_EXE_crash")),
        candidate,
        mode,
        work: Work::Plain,
        lazyfs: None,
        kills,
        jobs: 2,
        seed: 1,
        folder,
    }
}
fn survives(candidate: Candidate) {
    let report: Report = run(&settings(candidate, Mode::Honest, 40)).unwrap();
    assert_eq!(report.failures, [], "{report}");
    assert_eq!(report.kills, 40);
    // Otherwise the kills came too early to mean anything.
    assert!(report.commits > 100, "{report}");
}
/// A broken way of writing must be found, and its evidence kept.
fn is_caught(candidate: Candidate, mode: Mode, sign: &str) {
    let report = run(&settings(candidate, mode, 200)).unwrap();
    let failure = report.failures.first().expect("the fault was not noticed");
    assert!(failure.problem.contains(sign), "{}", failure.problem);
    let kept = std::fs::read_dir(&failure.evidence).unwrap();
    assert!(kept.count() > 0, "the store is kept as the kill left it");
    assert!(report.kills < 200, "and it stops at the first failure");
}

#[test]
fn redb_survives() {
    survives(Candidate::Redb);
}
#[test]
fn lmdb_survives() {
    survives(Candidate::Lmdb);
}
#[test]
fn a_graph_survives() {
    for candidate in [Candidate::Redb, Candidate::Lmdb] {
        let mut settings = settings(candidate, Mode::Honest, 30);
        settings.work = Work::Graph;
        let report = run(&settings).unwrap();
        assert_eq!(report.failures, [], "{report}");
        assert!(report.commits > 60, "{report}");
    }
}
#[test]
fn reporting_before_the_commit_is_caught() {
    is_caught(Candidate::Redb, Mode::Early, "lost");
    is_caught(Candidate::Lmdb, Mode::Early, "lost");
}
#[test]
fn splitting_a_commit_is_caught() {
    is_caught(Candidate::Redb, Mode::Split, "half-done");
    is_caught(Candidate::Lmdb, Mode::Split, "half-done");
}
#[test]
fn a_child_that_fails_by_itself_is_a_failure() {
    let settings = settings(Candidate::Redb, Mode::Honest, 5);
    let store = kill::store_path(&settings.folder, 0, 0);
    std::fs::create_dir_all(&store).unwrap();
    std::fs::write(store.join("data.redb"), [7; 9000]).unwrap();
    let report = run(&settings).unwrap();
    assert!(!report.failures.is_empty(), "{report}");
}
