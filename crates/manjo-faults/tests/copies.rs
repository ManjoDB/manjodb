//! A few interrupted backups, restores, and imports. `crash copies` does more.

use std::path::{Path, PathBuf};

use manjo_faults::copies::{CONTINUED, DONE, NOTHING, PART, Settings, What, run};

fn survives(what: What) {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(env!("CARGO_PKG_NAME"))
        .join(format!("copies-{what}"));
    let _ = std::fs::remove_dir_all(&folder);
    let settings = Settings {
        program: PathBuf::from(env!("CARGO_BIN_EXE_crash")),
        what,
        kills: 24,
        jobs: 2,
        seed: 1,
        lazyfs: None,
        folder,
    };
    let report = run(&settings).unwrap();
    // Otherwise the kills came too early or too late to mean anything.
    let times = |far| report.0.get(far).copied().unwrap_or(0);
    assert!(times(PART) + times(CONTINUED) >= 4, "{report}");
    assert!(times(DONE) + times(NOTHING) < 24, "{report}");
}

#[test]
fn an_interrupted_backup_never_passes_for_one() {
    survives(What::Backup);
}
#[test]
fn an_interrupted_import_goes_on_where_it_was() {
    survives(What::Import);
}
#[test]
fn an_interrupted_restore_never_passes_for_a_database() {
    survives(What::Restore);
}
