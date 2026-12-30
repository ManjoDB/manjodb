//! Every disk call of a store fails once in every way. Linux only: it needs
//! `LD_PRELOAD` and a C compiler.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};

use manjo_faults::disk::{Settings, run};

#[test]
fn the_store_survives_failing_calls() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(env!("CARGO_PKG_NAME"))
        .join("disk");
    let _ = std::fs::remove_dir_all(&folder);
    let settings = Settings {
        program: PathBuf::from(env!("CARGO_BIN_EXE_crash")),
        jobs: 2,
        // `crash disk` fails every call.
        every: 9,
        seed: 1,
        folder,
    };
    let report = run(&settings).unwrap();
    assert_eq!(report.failures, Vec::<String>::new(), "{report}");
    // Reserving space failed, and the same process went on.
    let mut answers = report.answers.keys();
    let survived = |a: &&String| a.starts_with("reserve full") && a.ends_with("all went well");
    assert!(answers.any(|a| survived(&a)), "{report}");
    // Otherwise no failure fell into a commit.
    let mut answers = report.answers.keys();
    assert!(answers.any(|a| a.contains("uncertain")), "{report}");
}
