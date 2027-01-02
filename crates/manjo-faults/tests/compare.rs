//! The short comparison of the engine with `manjo-ref`, on every change. A nightly
//! job runs the same for longer, with other seeds.

use std::path::Path;
use std::time::Duration;

use manjo_faults::compare::{Settings, keep, run, show, shrink};

/// The seeds are always the same, so a failure here comes from the change. The
/// script `tools/plant-faults.mjs` measures what this many histories find.
const SHORT: Settings = Settings {
    seed: 1,
    histories: Some(400),
    // Never reached: a slow machine should not test less.
    time: Duration::from_secs(3600),
    steps: 80,
    jobs: 4,
};

#[test]
fn the_engine_and_the_reference_agree() {
    let report = run(SHORT);
    if let Some((history, difference)) = report.failure {
        let smaller = shrink(&history, Duration::from_secs(120));
        let (history, difference) = smaller.unwrap_or((history, difference));
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("compare");
        keep(&folder, &history, &difference).unwrap();
        let text = show(&history, &difference);
        panic!(
            "{text}\nkept in {}: crash replay history.json",
            folder.display()
        );
    }
    assert_eq!(report.histories, 400);

    // Otherwise the histories do not test what they are for.
    let times = |name: &str| report.tally.get(name).copied().unwrap_or(0);
    let of = |kind: &str| -> u64 {
        let all = report.tally.iter();
        all.filter(|(name, _)| name.starts_with(kind))
            .map(|(_, times)| times)
            .sum()
    };
    println!("{:#?}", report.tally);
    assert!(of("write ") > 10_000 && times("write done") > 5_000);
    assert!(of("read ") > 5_000 && of("cut ") > 1_000 && times("next done") > 300);
    // And most of the writes in which the power fails must be good ones.
    assert!(times("cut done") > 400, "{}", times("cut done"));
    for name in [
        "write ambiguous_match",
        "write has_incident_edges",
        "write invalid_request_id",
        "write request_expired",
        "lookup committed",
        "lookup not_committed",
        "lookup unknown",
        "write idempotency_conflict",
        "write not_found",
        "write removed_alias",
        "write removed_object",
        "write required_missing",
        "write requirement_failed",
        "write unique_violation",
        "write value_too_long",
        "write wrong_type",
        "next invalid_cursor",
        "migrate done",
        "migrate data_loss_not_accepted",
        "migrate name_taken",
        "migrate validation_failed",
        "push done",
        "push data_loss_not_accepted",
        "path done",
        "path done_under_conditions",
        "path no_path",
        "path unknown_property",
        "path endpoint_not_allowed",
        "find done",
        "sync done",
        "sync has_incident_edges",
        "sync idempotency_conflict",
        "sync invalid_request",
        "sync not_found",
        "sync parameter_kind",
        "sync required_missing",
        "sync unique_violation",
        "sync value_too_long",
        "sync_cut done",
        "sync_dry done",
        "find nothing_found",
        "find type_mismatch",
        "dry done",
        "reopen done",
        "backup done",
        "restore done",
        "move done",
    ] {
        assert!(times(name) >= 5, "{name}: {}", times(name));
    }
}
