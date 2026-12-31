//! A few kills of each store, and proof that the harness sees a broken one.

use std::path::{Path, PathBuf};

use manjo_faults::kill;
use manjo_faults::kill::{Report, Settings, run};
use manjo_faults::workload::{Mode, Work};

fn settings(mode: Mode, work: Work, kills: u32) -> Settings {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(env!("CARGO_PKG_NAME"))
        .join(format!("{mode}-{work}-{kills}"));
    let _ = std::fs::remove_dir_all(&folder);
    Settings {
        program: PathBuf::from(env!("CARGO_BIN_EXE_crash")),
        mode,
        work,
        lazyfs: None,
        kills,
        jobs: 2,
        seed: 1,
        folder,
    }
}
fn survives(work: Work) {
    let report: Report = run(&settings(Mode::Honest, work, 40)).unwrap();
    assert_eq!(report.failures, [], "{report}");
    assert_eq!(report.kills, 40);
    // Otherwise the kills came too early to mean anything.
    assert!(report.commits > 100, "{report}");
}
/// A broken way of writing must be found, and its evidence kept.
fn is_caught(mode: Mode, work: Work, sign: &str) {
    let report = run(&settings(mode, work, 200)).unwrap();
    let failure = report.failures.first().expect("the fault was not noticed");
    assert!(failure.problem.contains(sign), "{}", failure.problem);
    let kept = std::fs::read_dir(&failure.evidence).unwrap();
    assert!(kept.count() > 0, "the store is kept as the kill left it");
    assert!(report.kills < 200, "and it stops at the first failure");
}

#[test]
fn plain_data_survives() {
    survives(Work::Plain);
}
#[test]
fn a_graph_survives() {
    survives(Work::Graph);
}
#[test]
fn migrations_survive() {
    survives(Work::Migrations);
}
#[test]
fn write_documents_and_their_receipts_survive() {
    survives(Work::Mql);
}
#[test]
fn receipts_survive_while_older_ones_go() {
    survives(Work::Pruning);
}
#[test]
fn reporting_before_the_commit_is_caught() {
    is_caught(Mode::Early, Work::Plain, "lost");
}
#[test]
fn answering_a_request_before_the_commit_is_caught() {
    is_caught(Mode::Early, Work::Mql, "lost");
}
#[test]
fn splitting_a_commit_is_caught() {
    is_caught(Mode::Split, Work::Plain, "half-done");
}
#[test]
fn a_child_that_fails_by_itself_is_a_failure() {
    let settings = settings(Mode::Honest, Work::Plain, 5);
    let store = kill::store_path(&settings.folder, 0, 0);
    std::fs::create_dir_all(&store).unwrap();
    std::fs::write(store.join("data.redb"), [7; 9000]).unwrap();
    let report = run(&settings).unwrap();
    assert!(!report.failures.is_empty(), "{report}");
}
