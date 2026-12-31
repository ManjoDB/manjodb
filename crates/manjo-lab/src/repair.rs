//! What redb's quick repair costs a small write, and what it saves after a crash (T21).

use std::path::Path;
use std::process::Command;
use std::time::Instant;

use manjo_engine::{Database, Options};
use manjo_store_redb::Redb;

use crate::measure::percentile;
use crate::mql::{some_keys, writes};
use crate::place::{Dice, Result};

fn store(folder: &Path, quick: bool) -> Result<Redb> {
    let store = Redb::open(folder.join("data.redb"))?;
    Ok(if quick {
        store.with_quick_repair()
    } else {
        store
    })
}

/// Makes some commits and ends without closing the store.
pub fn leave(folder: &Path, quick: bool) -> Result<String> {
    let db = Database::on(store(folder, quick)?, Options::default())?;
    let keys = some_keys(&db, &mut Dice(7))?;
    writes(&db, &keys, folder, 5)?;
    std::process::exit(0);
}

/// Times small writes, and then opening after a program was killed.
pub fn run(folder: &Path, quick: bool, commits: usize) -> Result<String> {
    let mut lines = vec![format!(
        "quick repair: {}",
        if quick { "on" } else { "off" }
    )];
    {
        let db = Database::on(store(folder, quick)?, Options::default())?;
        let keys = some_keys(&db, &mut Dice(3))?;
        // The first ones warm the cache.
        writes(&db, &keys, folder, 300)?;
        let [mut times, mut flushes] = writes(&db, &keys, folder, commits)?;
        times.sort_unstable();
        flushes.sort_unstable();
        for (name, times) in [("write", times), ("flush", flushes)] {
            let at = |share| percentile(&times, share) as f64 / 1e6;
            let mean = times.iter().sum::<u64>() as f64 / times.len() as f64 / 1e6;
            let (p50, p99) = (at(0.5), at(0.99));
            lines.push(format!(
                "{name}: mean {mean:.3} ms, p50 {p50:.3}, p99 {p99:.3}"
            ));
        }
        let began = Instant::now();
        drop(db);
        lines.push(format!("closing: {:.3} s", began.elapsed().as_secs_f64()));
    }
    for _ in 0..3 {
        let mut child = Command::new(std::env::current_exe()?);
        child.arg("repair").arg(folder).args(["--leave", "yes"]);
        if quick {
            child.args(["--quick", "yes"]);
        }
        if !child.status()?.success() {
            return Err("the store could not be left open".into());
        }
        let time = || -> Result<f64> {
            let began = Instant::now();
            drop(store(folder, quick)?);
            Ok(began.elapsed().as_secs_f64())
        };
        lines.push(format!(
            "opening after a kill {:.3} s, after closing {:.3} s",
            time()?,
            time()?
        ));
    }
    Ok(lines.join("\n"))
}
