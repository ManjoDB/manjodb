//! Power cuts on a simulated disk, and proof that they find a missing flush.

use manjo_faults::power::{Flushes, Settings, run};
use manjo_faults::workload::{Mode, Work};

fn settings(mode: Mode, flushes: Flushes) -> Settings {
    Settings {
        mode,
        work: Work::Plain,
        flushes,
        cuts: 300,
        jobs: 2,
        seed: 1,
    }
}

#[test]
fn redb_survives_power_cuts() {
    let report = run(&settings(Mode::Honest, Flushes::Kept));
    assert_eq!(report.failures, Vec::<String>::new(), "{report}");
    assert_eq!(report.cuts, 300);
    // Otherwise the cuts would test nothing.
    assert!(report.with_unflushed > 100, "{report}");
    assert!(report.while_opening > 5, "{report}");
}

#[test]
fn migrations_survive_power_cuts() {
    let report = run(&Settings {
        work: Work::Migrations,
        cuts: 100,
        ..settings(Mode::Honest, Flushes::Kept)
    });
    assert_eq!(report.failures, Vec::<String>::new(), "{report}");
    assert!(report.with_unflushed > 30, "{report}");
}

#[test]
fn write_documents_and_their_receipts_survive_power_cuts() {
    let report = run(&Settings {
        work: Work::Mql,
        cuts: 100,
        ..settings(Mode::Honest, Flushes::Kept)
    });
    assert_eq!(report.failures, Vec::<String>::new(), "{report}");
    assert!(report.with_unflushed > 30, "{report}");
}

#[test]
fn receipts_survive_power_cuts_while_older_ones_go() {
    let report = run(&Settings {
        work: Work::Pruning,
        cuts: 100,
        ..settings(Mode::Honest, Flushes::Kept)
    });
    assert_eq!(report.failures, Vec::<String>::new(), "{report}");
    assert!(report.with_unflushed > 30, "{report}");
}

#[test]
fn a_receipt_that_was_not_flushed_is_noticed() {
    let report = run(&Settings {
        work: Work::Mql,
        ..settings(Mode::Honest, Flushes::Ignored)
    });
    assert!(!report.failures.is_empty(), "{report}");
}

/// The first sign of trouble must be this one.
fn is_caught(mode: Mode, flushes: Flushes, sign: &str) {
    let report = run(&settings(mode, flushes));
    let first = report.failures.first().expect("the fault was not noticed");
    assert!(first.contains(sign), "{first}");
}

#[test]
fn a_disk_that_ignores_every_flush_is_noticed() {
    is_caught(Mode::Honest, Flushes::Ignored, "");
}
#[test]
fn a_disk_that_ignores_every_second_flush_is_noticed() {
    is_caught(Mode::Honest, Flushes::EverySecond, "");
}
#[test]
fn reporting_before_the_commit_is_noticed() {
    is_caught(Mode::Early, Flushes::Kept, "lost");
}
#[test]
fn splitting_a_commit_is_noticed() {
    is_caught(Mode::Split, Flushes::Kept, "half-done");
}
