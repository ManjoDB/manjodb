//! A few flipped bits. How many are noticed is measured by `crash flip`; here it
//! only has to work, and redb has to notice when it is asked.

use std::path::{Path, PathBuf};

use manjo_faults::flip::{Report, Settings, run};

fn flips(verify: bool) -> Report {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(env!("CARGO_PKG_NAME"))
        .join(format!("flip-{verify}"));
    let _ = std::fs::remove_dir_all(&folder);
    let settings = Settings {
        program: PathBuf::from(env!("CARGO_BIN_EXE_crash")),
        flips: 40,
        jobs: 2,
        seed: 1,
        killed: false,
        verify,
        folder,
    };
    run(&settings).unwrap()
}

#[test]
fn damage_is_sorted_by_who_notices() {
    let report = flips(false);
    assert_eq!(report.0.values().sum::<u32>(), 40, "{report}");
    assert!(report.0.len() > 1, "{report}");
    // redb panics on some damaged pages, and that must not end the program.
    let ended = report.0.keys().any(|a| a.starts_with("the program"));
    assert!(!ended, "{report}");
    // The checksums of the graph layer are for this.
    assert!(!report.0.contains_key("nobody notices"), "{report}");
}

#[test]
fn redb_finds_damage_when_it_is_asked_to() {
    let report = flips(true);
    let answers: Vec<&String> = report.0.keys().collect();
    assert!(answers.iter().any(|a| a.contains("asked")), "{report}");
    assert!(
        answers
            .iter()
            .all(|a| !a.contains("nobody") && !a.contains("only")),
        "{report}"
    );
}
